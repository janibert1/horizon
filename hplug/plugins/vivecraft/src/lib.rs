//! Vivecraft Spigot Extension 1.3.15-1 for Horizon: server support for players who use Vivecraft (VR) on the
//! `vivecraft:data` plugin channel. Handshake and per-client feature packets, VR player state (head and hands, full
//! body tracking) forwarded to nearby Vivecraft players, kick rules (`vr_only`, `vive_only`, `minViveVersion`),
//! VR/non-VR permission groups, join/leave/death messages, the PvP matrix between VR modes, teleport movement,
//! haptics for other plugins and the whole `/vivecraft-server-config` (aliases `vive`, `vse`) command with the
//! complete config of the Paper plugin. What the engine cannot do (mob AI changes, hand swapping, climbing
//! physics, projectile aim, recipes) is listed in `docs/lanes/vivecraft.md`; nothing is faked.
mod config;
mod proto;

use config::{Config, SetError, display};
use hplug::json::{self, Value, json};
use hplug::{Args, CmdResult, Ctx, Plugin};
use proto::{C2s, ViveVersion, VrState, id};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

const EN_US: &str = include_str!("../lang/en_us.json");
const SPIGOT_EN_US: &str = include_str!("../lang/spigot_en_us.json");
/// The `VERSION` reply: `Vivecraft-Spigot-Extension 1.3.15-1` (`getDescription().getName() + " " + getVersion()`).
const SERVER_VERSION: &str = "Vivecraft-Spigot-Extension 1.3.15-1";

#[derive(Clone, Debug)]
struct Vp {
    name: String,
    version: ViveVersion,
    mc_minor: i32,
    net: i32,
    vr: bool,
    state: Option<VrState>,
    draw: f32,
    world_scale: f32,
    height_scale: f32,
    active_part: u8,
    use_part_for_aim: bool,
    crawling: bool,
    wants_damage_direction: bool,
    /// head, controller 0, controller 1 of a legacy client, waiting for the third.
    legacy: [Option<(bool, proto::Pose)>; 3],
}

impl Vp {
    fn seated(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s.seated)
    }
}

struct St {
    cfg: Config,
    min_version: ViveVersion,
    lang: HashMap<String, String>,
    players: HashMap<u128, Vp>,
    /// joined and waiting for the Vivecraft info: uuid -> tick the kick/welcome check runs.
    pending: HashMap<u128, u64>,
    /// per player: bit set of the `vivecraft.no-pvp-*` nodes granted (refreshed every second).
    nopvp: HashMap<u128, u8>,
    loaded: bool,
}

static ST: Mutex<Option<St>> = Mutex::new(None);

fn st<T>(f: impl FnOnce(&mut St) -> T) -> T {
    let mut g = ST.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| {
        let mut lang = parse_lang(EN_US);
        lang.extend(parse_lang(SPIGOT_EN_US));
        St {
            cfg: Config::defaults(),
            min_version: ViveVersion::unknown(),
            lang,
            players: HashMap::new(),
            pending: HashMap::new(),
            nopvp: HashMap::new(),
            loaded: false,
        }
    }))
}

fn parse_lang(text: &str) -> HashMap<String, String> {
    json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .map(|o| {
            o.into_iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

/// `ViveMain.translate`: `String.format` with `%s`.
fn tr(key: &str, args: &[String]) -> String {
    let raw = st(|s| s.lang.get(key).cloned()).unwrap_or_else(|| key.to_owned());
    let mut out = String::new();
    let mut it = raw.chars().peekable();
    let mut n = 0;
    while let Some(c) = it.next() {
        if c == '%' {
            match it.peek() {
                Some('s') => {
                    it.next();
                    out.push_str(args.get(n).map(String::as_str).unwrap_or("null"));
                    n += 1;
                }
                Some('%') => {
                    it.next();
                    out.push('%');
                }
                _ => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn green(s: impl std::fmt::Display) -> String {
    format!("§a{s}§r")
}
fn red(s: impl std::fmt::Display) -> String {
    format!("§c{s}§r")
}
fn gold(s: impl std::fmt::Display) -> String {
    format!("§6{s}§r")
}

// ------------------------------------------------------------------------------------------------ pure rules

/// `NetworkUtils.formatMessage`: `&player` and the extra `(token, value)` pairs.
pub fn format_message(message: &str, player: &str, other: &[(&str, &str)]) -> String {
    let mut m = message.replace("&player", player);
    for (k, v) in other {
        m = m.replace(k, v);
    }
    m
}

/// `NetworkUtils.kickIfNotAllowed`: the kick message, or None when the player may stay. `vive` is
/// `(is VR, version)` for a Vivecraft player.
pub fn kick_reason(
    cfg: &Config,
    min: &ViveVersion,
    is_op: bool,
    player: &str,
    vive: Option<(bool, &ViveVersion)>,
) -> Option<String> {
    let op_ok = cfg.b("general.allow_op") && is_op;
    if op_ok {
        return None;
    }
    if cfg.b("general.vr_only") && !vive.is_some_and(|(vr, _)| vr) {
        return Some(format_message(&cfg.s("messages.KickVROnly"), player, &[]));
    }
    if cfg.b("general.vive_only") && vive.is_none() {
        return Some(format_message(&cfg.s("messages.KickViveOnly"), player, &[]));
    }
    if let Some((_, v)) = vive {
        if min.is_valid() && v.older_than(min) {
            return Some(format_message(
                &cfg.s("messages.KickOutdatedViveVersion"),
                player,
                &[
                    ("&minVersion", &min.version_string()),
                    ("&userVersion", &v.version_string()),
                ],
            ));
        }
    }
    None
}

/// `(is VR, is seated)` of a player for the PvP matrix; non-Vivecraft players are plain non-VR.
pub type Mode = (bool, bool);

/// Permission bits: 0 standing-vs-standing, 1 standing-vs-seated, 2 standing-vs-nonvr, 3 seated-vs-seated, 4 seated-vs-nonvr.
pub const NOPVP_NODES: [&str; 5] = [
    "vivecraft.no-pvp-standing-vs-standing",
    "vivecraft.no-pvp-standing-vs-seated",
    "vivecraft.no-pvp-standing-vs-nonvr",
    "vivecraft.no-pvp-seated-vs-seated",
    "vivecraft.no-pvp-seated-vs-nonvr",
];

/// `DamageEvents.onPvP`: the two mode labels when this attack is cancelled, in the order the Java message names them.
pub fn pvp_blocked(
    cfg: &Config,
    attacker: Mode,
    victim: Mode,
    perm_bits: u8,
) -> Option<(&'static str, &'static str)> {
    let (a, v) = (attacker, victim);
    let has = |bit: u8| perm_bits & (1 << bit) != 0;
    let (nonvr, seated, standing) = (
        "vivecraft.mode.nonVR",
        "vivecraft.mode.seatedVR",
        "vivecraft.mode.standingVR",
    );
    if (!a.0 && v.0 && v.1) || (!v.0 && a.0 && a.1) {
        return (!cfg.b("pvp.SEATEDVRvsNONVR") || has(4)).then_some((nonvr, seated));
    }
    if (!a.0 && v.0 && !v.1) || (!v.0 && a.0 && !a.1) {
        return (!cfg.b("pvp.VRvsNONVR") || has(2)).then_some((nonvr, standing));
    }
    if (a.0 && a.1 && v.0 && !v.1) || (v.0 && v.1 && a.0 && !a.1) {
        return (!cfg.b("pvp.VRvsSEATEDVR") || has(1)).then_some((seated, standing));
    }
    if a.0 && !a.1 && v.0 && !v.1 {
        return (!cfg.b("pvp.VRvsVR") || has(0)).then_some((standing, standing));
    }
    if a.0 && a.1 && v.0 && v.1 {
        return (!cfg.b("pvp.SEATEDVRvsSEATEDVR") || has(3)).then_some((seated, seated));
    }
    None
}

/// The join/death/leave message key of the config for a player's mode.
pub fn message_path(kind: &str, vp: Option<(bool, bool)>) -> String {
    let suffix = match vp {
        None => "Vanilla",
        Some((false, _)) => "NonVR",
        Some((true, true)) => "Seated",
        Some((true, false)) => "VR",
    };
    format!("messages.{kind}{suffix}")
}

/// `PermissionManager.setGroup` on a permissions.json document: add or remove `group` for the player. False when
/// the group does not exist in the file ("Group may not exist") or nothing changed.
pub fn edit_group(doc: &mut Value, uuid: u128, name: &str, group: &str, add: bool) -> bool {
    if doc.get("groups").and_then(|g| g.get(group)).is_none() {
        return false;
    }
    let key = hplug::uuid_dashed(uuid);
    let current = hplug::player_groups(doc, uuid, name);
    let has = current.iter().any(|g| g == group);
    if has == add {
        return false;
    }
    if !doc.get("players").is_some_and(Value::is_object) {
        doc["players"] = json!({});
    }
    let players = doc["players"].as_object_mut().unwrap();
    // an existing entry (under the dashed uuid, the lowercase name or the compact uuid) is edited in place
    let k = [key.clone(), name.to_lowercase(), format!("{uuid:032x}")]
        .into_iter()
        .find(|k| players.contains_key(k))
        .unwrap_or(key);
    let entry = players.entry(k).or_insert_with(|| json!({}));
    if entry.is_array() {
        // the old shape: a list of nodes
        *entry = json!({"nodes": entry.clone()});
    }
    let groups = entry
        .as_object_mut()
        .unwrap()
        .entry("groups")
        .or_insert_with(|| json!([]));
    let mut list: Vec<Value> = groups.as_array().cloned().unwrap_or_default();
    if add {
        list.push(json!(group));
    } else {
        list.retain(|g| {
            g.as_str() != Some(group) && g.get("group").and_then(|x| x.as_str()) != Some(group)
        });
    }
    *groups = Value::Array(list);
    true
}

fn mc_minor(version: &str) -> i32 {
    // "Vivecraft MC1.21.5 jrbudda-VR 1.3.4": the minor of MC1.<minor>
    version
        .split_whitespace()
        .find_map(|w| w.strip_prefix("MC1."))
        .and_then(|r| r.split(['.', '-']).next())
        .and_then(|m| m.parse().ok())
        .unwrap_or(99)
}

// ------------------------------------------------------------------------------------------------ sending

fn send(ctx: &mut Ctx, to: u128, bytes: &[u8]) {
    let _ = ctx
        .host
        .send_custom_payload_to_player(to, proto::CHANNEL, bytes);
}

fn p_for(uuid: u128) -> Option<Vp> {
    st(|s| s.players.get(&uuid).cloned())
}

/// The packets a client gets after its VERSION (`NetworkHandler.handleVersion`).
fn handshake_packets(cfg: &Config, vp: &Vp, groups_climb_ok: bool) -> Vec<Vec<u8>> {
    let net = vp.net;
    let mut out = vec![proto::version_s2c(SERVER_VERSION)];
    if cfg.b("general.requestData") {
        out.push(proto::request_data());
    }
    if cfg.b("climbey.enabled") {
        out.push(climbey_packet(cfg, groups_climb_ok));
    }
    if cfg.b("teleport.enabled") || proto::accepts(proto::OPTION_TOGGLE, net) {
        out.push(proto::toggle(id::TELEPORT, cfg.b("teleport.enabled"), net));
    }
    if cfg.b("teleport.limitedSurvival") {
        out.push(survival_teleport_packet(cfg));
    }
    if cfg.b("worldScale.limitRange") {
        out.push(worldscale_packet(cfg));
    }
    if cfg.b("settingOverrides.thirdPersonItems") {
        out.push(proto::setting_override(
            &[("thirdPersonItems", "true".into())],
            false,
        ));
    }
    if cfg.b("settingOverrides.thirdPersonItemsCustom") {
        out.push(proto::setting_override(
            &[("thirdPersonItemsCustom", "true".into())],
            false,
        ));
    }
    // crawling: Horizon has the crawl pose, so the packet is sent when the setting is on
    if cfg.b("crawling.enabled") {
        out.push(proto::toggle(id::CRAWL, true, net));
    }
    if proto::accepts(proto::OPTION_TOGGLE, net) {
        out.push(proto::flag(
            id::ATTACK_WHILE_BLOCKING,
            cfg.b("vrChanges.allowAttacksWhileBlocking"),
        ));
    }
    out.push(vr_switching_packet(cfg));
    if proto::accepts(proto::DUAL_WIELDING, net) {
        out.push(proto::flag(
            id::DUAL_WIELDING,
            cfg.b("vrChanges.dualWielding"),
        ));
    }
    if proto::accepts(proto::SERVER_VR_CHANGES, net) {
        let ch = cfg.vr_changes();
        if !ch.is_empty() {
            out.push(proto::server_vr_changes(&ch));
        }
    }
    out.push(proto::network_version(net));
    out
}

fn blockmode_ordinal(m: &str) -> u8 {
    match m {
        "WHITELIST" => 1,
        "BLACKLIST" => 2,
        _ => 0,
    }
}

/// `PacketUtils.getClimbeyServerPayload`: a player with the climb permission gets `DISABLED` (climb anywhere).
fn climbey_packet(cfg: &Config, has_climb_perm: bool) -> Vec<u8> {
    let mut mode = cfg.s("climbey.blockmode");
    if mode != "DISABLED" && !cfg.s("permissions.climbperm").trim().is_empty() && has_climb_perm {
        mode = "DISABLED".into();
    }
    let blocks = (mode != "DISABLED").then(|| cfg.list("climbey.blocklist"));
    proto::climbing(
        cfg.b("climbey.enabled"),
        blockmode_ordinal(&mode),
        blocks.as_deref(),
    )
}
fn survival_teleport_packet(cfg: &Config) -> Vec<u8> {
    proto::setting_override(
        &[
            ("limitedTeleport", "true".into()),
            ("teleportLimitUp", cfg.i("teleport.upLimit").to_string()),
            ("teleportLimitDown", cfg.i("teleport.downLimit").to_string()),
            (
                "teleportLimitHoriz",
                cfg.i("teleport.horizontalLimit").to_string(),
            ),
        ],
        !cfg.b("teleport.limitedSurvival"),
    )
}
fn worldscale_packet(cfg: &Config) -> Vec<u8> {
    proto::setting_override(
        &[
            ("worldScale.min", display(&cfg.get("worldScale.min"))),
            ("worldScale.max", display(&cfg.get("worldScale.max"))),
        ],
        !cfg.b("worldScale.limitRange"),
    )
}
fn vr_switching_packet(cfg: &Config) -> Vec<u8> {
    proto::flag(
        id::VR_SWITCHING,
        cfg.b("vrSwitching.enabled") && !cfg.b("general.vr_only"),
    )
}

/// What a changed setting sends to every Vivecraft client (`ConfigValue.setPacketFunction`); None for the settings
/// that send nothing.
fn update_packet(cfg: &Config, path: &str, vp: &Vp, climb_perm: bool) -> Option<Vec<u8>> {
    let net = vp.net;
    match path {
        "climbey.enabled" | "climbey.blockmode" | "climbey.blocklist" | "permissions.climbperm" => {
            Some(climbey_packet(cfg, climb_perm))
        }
        "crawling.enabled" => Some(proto::toggle(id::CRAWL, cfg.b(path), net)),
        "teleport.enabled" => Some(proto::toggle(id::TELEPORT, cfg.b(path), net)),
        "teleport.limitedSurvival"
        | "teleport.upLimit"
        | "teleport.downLimit"
        | "teleport.horizontalLimit" => Some(survival_teleport_packet(cfg)),
        "worldScale.limitRange" | "worldScale.min" | "worldScale.max" => {
            Some(worldscale_packet(cfg))
        }
        "settingOverrides.thirdPersonItems" => Some(proto::setting_override(
            &[("thirdPersonItems", "true".into())],
            !cfg.b(path),
        )),
        "settingOverrides.thirdPersonItemsCustom" => Some(proto::setting_override(
            &[("thirdPersonItemsCustom", "true".into())],
            !cfg.b(path),
        )),
        "vrSwitching.enabled" => Some(vr_switching_packet(cfg)),
        "vrChanges.dualWielding" => Some(proto::flag(id::DUAL_WIELDING, cfg.b(path))),
        "vrChanges.allowAttacksWhileBlocking" => {
            Some(proto::flag(id::ATTACK_WHILE_BLOCKING, cfg.b(path)))
        }
        _ => None,
    }
}

/// True when the packet is a "turn it off" the client cannot take without a rejoin (before OPTION_TOGGLE).
fn needs_rejoin(bytes: &[u8], net: i32) -> bool {
    if proto::accepts(proto::OPTION_TOGGLE, net) {
        return false;
    }
    match bytes.first().copied() {
        Some(id::SETTING_OVERRIDE) => bytes.ends_with(b"true"),
        Some(id::CRAWL) | Some(id::TELEPORT) => bytes.len() == 1,
        _ => false,
    }
}

// ------------------------------------------------------------------------------------------------ config io

fn load_config(ctx: &mut Ctx) {
    let mut pairs: BTreeMap<String, Value> = BTreeMap::new();
    let mut from = "defaults";
    if let Some(obj) = ctx.get("config").and_then(|v| v.as_object().cloned()) {
        pairs = obj.into_iter().collect();
        from = "store";
    } else if let Some(dir) = ctx.server_dir() {
        let p = dir
            .join("plugins")
            .join("Vivecraft-Spigot-Extension")
            .join("config.yml");
        if let Ok(text) = std::fs::read_to_string(&p) {
            match config::yaml_pairs(&text) {
                Ok(m) => {
                    pairs = m;
                    from = "the Paper plugin's config.yml";
                }
                Err(e) => ctx.log(format!("could not read {}: {e}", p.display())),
            }
        }
    }
    let mut cfg = Config::defaults();
    for w in cfg.load(&pairs) {
        ctx.log(format!("config: {w} (reset to the default)"));
    }
    let min = min_version_of(&cfg);
    st(|s| {
        s.cfg = cfg;
        s.min_version = min;
    });
    ctx.log(format!("config loaded from {from}"));
    save_config(ctx);
}

fn min_version_of(cfg: &Config) -> ViveVersion {
    let m = cfg.s("general.minViveVersion");
    if m.is_empty() {
        ViveVersion::unknown()
    } else {
        ViveVersion::parse(&m)
    }
}

fn save_config(ctx: &mut Ctx) {
    let pairs = st(|s| s.cfg.to_pairs());
    let _ = ctx.set("config", config::pairs_to_json(&pairs));
}

// ------------------------------------------------------------------------------------------------ handlers

fn is_op(ctx: &Ctx, uuid: u128) -> bool {
    ctx.is_op(uuid)
        || ctx
            .online()
            .iter()
            .any(|p| p.uuid == uuid && p.permission >= 2)
}

fn climb_perm(ctx: &Ctx, uuid: u128, name: &str) -> bool {
    let node = st(|s| s.cfg.s("permissions.climbperm"));
    let node = node.trim();
    !node.is_empty() && ctx.has_perm(uuid, name, node)
}

fn on_version(
    ctx: &mut Ctx,
    uuid: u128,
    name: String,
    version: String,
    vr: bool,
    max: i32,
    min: i32,
    legacy: bool,
) {
    let net = if legacy {
        proto::LEGACY
    } else if proto::MIN_SUPPORTED <= max && min <= proto::MAX_SUPPORTED {
        max.min(proto::MAX_SUPPORTED)
    } else {
        ctx.tell(
            uuid,
            "Unsupported vivecraft version, VR features will not work",
        );
        return;
    };
    let vp = Vp {
        name: name.clone(),
        version: ViveVersion::parse(&version),
        mc_minor: mc_minor(&version),
        net,
        vr,
        state: None,
        draw: 0.0,
        world_scale: 1.0,
        height_scale: 1.0,
        active_part: 0,
        use_part_for_aim: false,
        crawling: false,
        wants_damage_direction: false,
        legacy: [None, None, None],
    };
    if st(|s| s.cfg.b("debug.debugLogging")) {
        ctx.log(format!(
            "player '{name}' joined with vivecraft '{version}' (network version {net}, VR {vr})"
        ));
    }
    st(|s| s.players.insert(uuid, vp.clone()));
    let cp = climb_perm(ctx, uuid, &name);
    let packets = st(|s| handshake_packets(&s.cfg, &vp, cp));
    for p in packets {
        send(ctx, uuid, &p);
    }
    update_groups(ctx, uuid, &name);
}

fn update_groups(ctx: &mut Ctx, uuid: u128, name: &str) {
    let (enabled, vr_group, non_vr_group, vp) = st(|s| {
        (
            s.cfg.b("permissions.groupsEnabled"),
            s.cfg.s("permissions.VRgroup"),
            s.cfg.s("permissions.NonVRgroup"),
            s.players.get(&uuid).map(|v| v.vr),
        )
    });
    if !enabled {
        return;
    }
    let mut doc = hplug::read_permissions(&*ctx.host);
    let mut changed = false;
    for (group, want) in [
        (vr_group, vp == Some(true)),
        (non_vr_group, vp == Some(false)),
    ] {
        if group.trim().is_empty() {
            continue;
        }
        if doc
            .get("groups")
            .and_then(|g| g.get(group.as_str()))
            .is_none()
        {
            ctx.log(format!(
                "Couldn't change {name} in group {group}. Group may not exist!"
            ));
            continue;
        }
        changed |= edit_group(&mut doc, uuid, name, &group, want);
    }
    if changed {
        let _ = hplug::write_permissions(&*ctx.host, &doc);
    }
}

fn on_message(ctx: &mut Ctx, channel: &str, data: &[u8]) {
    if channel != proto::CHANNEL {
        return;
    }
    let Some(uuid) = ctx.player_uuid() else {
        return;
    };
    let Some(msg) = proto::parse_c2s(data) else {
        return;
    };
    let name = ctx
        .online()
        .into_iter()
        .find(|p| p.uuid == uuid)
        .map(|p| p.name)
        .unwrap_or_default();
    if let C2s::Version {
        version,
        vr,
        max,
        min,
        legacy,
    } = msg
    {
        return on_version(ctx, uuid, name, version, vr, max, min, legacy);
    }
    if !st(|s| s.players.contains_key(&uuid)) {
        return;
    }
    match msg {
        C2s::IsVrActive(vr) => {
            let changed = st(|s| match s.players.get_mut(&uuid) {
                Some(p) if p.vr != vr => {
                    p.vr = vr;
                    true
                }
                _ => false,
            });
            if changed {
                update_groups(ctx, uuid, &name);
                if !vr {
                    // the others stop drawing this player's VR state
                    let pkt = proto::vr_active(false, uuid);
                    for o in nearby(ctx, uuid) {
                        send(ctx, o, &pkt);
                    }
                    st(|s| {
                        if let Some(p) = s.players.get_mut(&uuid) {
                            p.state = None;
                        }
                    });
                }
            }
        }
        C2s::Draw(d) => set(uuid, |p| p.draw = d),
        C2s::WorldScale(w) => set(uuid, |p| p.world_scale = w),
        C2s::Height(h) => set(uuid, |p| p.height_scale = h),
        C2s::State(s) => set(uuid, |p| p.state = Some(s)),
        C2s::Teleport([x, y, z]) => {
            if st(|s| s.cfg.b("teleport.enabled")) {
                ctx.teleport(&name, x as f64, y as f64, z as f64);
            }
        }
        C2s::ActiveHand { part, use_for_aim } => set(uuid, |p| {
            // a seated player only ever uses the main hand (or the head)
            p.active_part = if p.seated() && part != 9 { 0 } else { part };
            p.use_part_for_aim = use_for_aim;
        }),
        C2s::Crawl(c) => {
            if st(|s| s.cfg.b("crawling.enabled")) {
                set(uuid, |p| p.crawling = c)
            }
        }
        C2s::DamageDirection => set(uuid, |p| p.wants_damage_direction = true),
        C2s::LegacyHead { seated, pose } => legacy_data(ctx, uuid, 0, seated, pose),
        C2s::LegacyController0 { left_handed, pose } => {
            legacy_data(ctx, uuid, 1, left_handed, pose)
        }
        C2s::LegacyController1 { left_handed, pose } => {
            legacy_data(ctx, uuid, 2, left_handed, pose)
        }
        // climbing/jumping: the Java handler only resets fall distance and adds hunger; neither has an engine API
        C2s::Climbing
        | C2s::Jumping
        | C2s::AimReset(_)
        | C2s::AimDir(_)
        | C2s::AimPos(_)
        | C2s::Unknown(_)
        | C2s::Version { .. } => {}
    }
}

fn set(uuid: u128, f: impl FnOnce(&mut Vp)) {
    st(|s| {
        if let Some(p) = s.players.get_mut(&uuid) {
            f(p)
        }
    });
}

/// `handleLegacyData`: the three legacy packets make one state.
fn legacy_data(ctx: &mut Ctx, uuid: u128, slot: usize, flag: bool, pose: proto::Pose) {
    let pos = ctx
        .online()
        .into_iter()
        .find(|p| p.uuid == uuid)
        .map(|p| p.position);
    set(uuid, |p| {
        p.legacy[slot] = Some((flag, pose));
        if let [Some((seated, head)), Some((lh, main)), Some((_, off))] = p.legacy {
            let mut state = VrState {
                seated,
                hmd: head,
                left_handed: lh,
                main,
                off,
                fbt: 0,
                trackers: vec![],
            };
            if p.mc_minor < 16 {
                if let Some(pos) = pos {
                    let neg = [-pos[0], -pos[1], -pos[2]];
                    state = VrState {
                        hmd: head.offset(neg),
                        main: main.offset(neg),
                        off: off.offset(neg),
                        ..state
                    };
                }
            }
            p.state = Some(state);
            p.legacy = [None, None, None];
        }
    });
}

/// Vivecraft players in the same dimension within the tracking distance of `uuid` (not `uuid` itself).
fn nearby(ctx: &Ctx, uuid: u128) -> Vec<u128> {
    let online = ctx.online();
    let Some(me) = online.iter().find(|p| p.uuid == uuid) else {
        return vec![];
    };
    let dist = view_distance(ctx);
    st(|s| {
        online
            .iter()
            .filter(|o| {
                o.uuid != uuid && s.players.contains_key(&o.uuid) && o.dimension == me.dimension
            })
            .filter(|o| {
                let d = [
                    o.position[0] - me.position[0],
                    o.position[1] - me.position[1],
                    o.position[2] - me.position[2],
                ];
                d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < dist * dist
            })
            .map(|o| o.uuid)
            .collect()
    })
}

/// `(getViewDistance() + 1) * 16` blocks.
fn view_distance(ctx: &Ctx) -> f64 {
    let vd = ctx
        .server_dir()
        .and_then(|d| std::fs::read_to_string(d.join("server.properties")).ok())
        .and_then(|t| {
            t.lines().find_map(|l| {
                l.strip_prefix("view-distance=")
                    .and_then(|v| v.trim().parse::<f64>().ok())
            })
        })
        .unwrap_or(10.0);
    (vd + 1.0) * 16.0
}

/// The tick: delayed join checks, VR state fan-out, permission cache.
fn tick(ctx: &mut Ctx) {
    if !st(|s| std::mem::replace(&mut s.loaded, true)) {
        load_config(ctx);
    }
    let now = ctx.tick();
    // joins whose Vivecraft info had `messageAndKickDelay` ticks to arrive
    let due: Vec<u128> = st(|s| {
        s.pending
            .iter()
            .filter(|(_, t)| now >= **t)
            .map(|(u, _)| *u)
            .collect()
    });
    for u in due {
        st(|s| s.pending.remove(&u));
        join_check(ctx, u);
    }
    // the state of each VR player to the Vivecraft players around it
    if st(|s| s.cfg.b("general.sendData")) {
        let senders: Vec<(u128, Vp)> = st(|s| {
            s.players
                .iter()
                .filter(|(_, p)| p.vr && p.state.is_some())
                .map(|(u, p)| (*u, p.clone()))
                .collect()
        });
        if !senders.is_empty() {
            let to_owner = st(|s| s.cfg.b("general.sendDataToOwner"));
            let pos: HashMap<u128, [f64; 3]> = ctx
                .online()
                .into_iter()
                .map(|p| (p.uuid, p.position))
                .collect();
            for (u, vp) in senders {
                let Some(state) = &vp.state else { continue };
                let mut targets = nearby(ctx, u);
                if to_owner {
                    targets.push(u);
                }
                for t in targets {
                    let Some(rx) = p_for(t) else { continue };
                    let (shown, offset) = if rx.net == proto::LEGACY && rx.mc_minor < 16 {
                        (state.for_client(rx.net, pos.get(&u).copied()), true)
                    } else {
                        (state.for_client(rx.net, None), false)
                    };
                    let _ = offset;
                    send(
                        ctx,
                        t,
                        &proto::uber(u, &shown, vp.world_scale, vp.height_scale),
                    );
                }
            }
        }
    }
    if now % 20 == 0 {
        refresh_pvp_perms(ctx);
    }
}

fn refresh_pvp_perms(ctx: &mut Ctx) {
    let vive: Vec<(u128, String)> = st(|s| {
        s.players
            .iter()
            .map(|(u, p)| (*u, p.name.clone()))
            .collect()
    });
    // every online player can be attacked, so cache all of them
    let online = ctx.online();
    let _ = vive;
    let doc = hplug::read_permissions(&*ctx.host);
    let mut bits = HashMap::new();
    for p in &online {
        let env = hplug::perm_env_for(&*ctx.host, &doc, p.uuid);
        let b = hplug::with_perm_env(env, || {
            NOPVP_NODES.iter().enumerate().fold(0u8, |acc, (i, n)| {
                if hplug::permission_matches(&doc, p.uuid, &p.name, n) {
                    acc | (1 << i)
                } else {
                    acc
                }
            })
        });
        bits.insert(p.uuid, b);
    }
    st(|s| s.nopvp = bits);
}

fn join_check(ctx: &mut Ctx, uuid: u128) {
    let Some(rec) = ctx.online().into_iter().find(|p| p.uuid == uuid) else {
        return;
    };
    let vp = p_for(uuid);
    let (cfg, min) = st(|s| (s.cfg.clone(), s.min_version.clone()));
    let op = is_op(ctx, uuid);
    if let Some(reason) = kick_reason(
        &cfg,
        &min,
        op,
        &rec.name,
        vp.as_ref().map(|v| (v.vr, &v.version)),
    ) {
        ctx.kick(&rec.name, &reason);
        if cfg.b("debug.debugLogging") {
            ctx.log(format!("{} got kicked: {reason}", rec.name));
        }
        return;
    }
    if vp.is_none() && cfg.b("debug.debugLogging") {
        ctx.log(format!("{} joined without vivecraft", rec.name));
    }
    if cfg.b("messages.enabled") {
        let m = cfg.s(&message_path(
            "welcome",
            vp.as_ref().map(|v| (v.vr, v.seated())),
        ));
        if !m.is_empty() {
            ctx.broadcast(format_message(&m, &rec.name, &[]));
        }
    }
    update_groups(ctx, uuid, &rec.name);
}

fn pvp(d: &hplug::Damage) -> bool {
    let (Some(a), Some(v)) = (d.attacker_player, d.victim_player) else {
        return false;
    };
    if a == v {
        return false;
    }
    st(|s| {
        let mode = |u: u128| {
            s.players
                .get(&u)
                .map(|p| (p.vr, p.seated()))
                .unwrap_or((false, false))
        };
        let bits = s.nopvp.get(&a).copied().unwrap_or(0) | s.nopvp.get(&v).copied().unwrap_or(0);
        match pvp_blocked(&s.cfg, mode(a), mode(v), bits) {
            Some((l1, l2)) => {
                if s.cfg.b("pvp.notifyBlockedDamage") {
                    let text = {
                        let t = |k: &str| s.lang.get(k).cloned().unwrap_or_else(|| k.to_owned());
                        t("vivecraft.pvp.canceled")
                            .replacen("%s", &t(l1), 1)
                            .replacen("%s", &t(l2), 1)
                    };
                    d.tell(a, text);
                }
                true
            }
            None => false,
        }
    })
}

// ------------------------------------------------------------------------------------------------ command

fn say(ctx: &mut Ctx, lines: &str) {
    for l in lines.split('\n') {
        ctx.reply(l);
    }
}

fn config_command(ctx: &mut Ctx, args: &Args) -> CmdResult {
    let line = args.rest(0);
    let w: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    if w.is_empty() {
        return Err(
            "Usage: /vivecraft-server-config <option>  (help, list, reload or a config path)"
                .into(),
        );
    }
    let label = "vivecraft-server-config";
    match w[0].as_str() {
        "help" => {
            say(
                ctx,
                &tr(
                    "vivecraft.command.usage",
                    &[label.into(), gold("help"), gold("list"), gold("reload")],
                ),
            );
            say(
                ctx,
                &tr(
                    "vivecraft.command.usage.config",
                    &[
                        label.into(),
                        gold("get"),
                        gold("set"),
                        gold("reset"),
                        gold("add/remove"),
                    ],
                ),
            );
            if let Some(path) = w.get(1) {
                if st(|s| s.cfg.entry(path).is_some()) {
                    let base = format!("vivecraft.serverSettings.{path}");
                    ctx.reply(format!("{}: {path}", tr(&base, &[])));
                    for suffix in [".tooltip", ".tooltipall", ".tooltipspigot"] {
                        let key = format!("{base}{suffix}");
                        if st(|s| s.lang.contains_key(&key)) {
                            say(ctx, &tr(&key, &[]));
                        }
                    }
                }
            }
            Ok(())
        }
        "list" => {
            let online = ctx.online();
            ctx.reply(if online.len() == 1 {
                tr("vivecraft.command.listOnePlayer", &[])
            } else {
                tr("vivecraft.command.listPlayers", &[online.len().to_string()])
            });
            let vive: Vec<(u128, Vp)> =
                st(|s| s.players.iter().map(|(u, p)| (*u, p.clone())).collect());
            ctx.reply(if vive.len() == 1 {
                tr("vivecraft.command.listOneVivePlayer", &[])
            } else {
                tr(
                    "vivecraft.command.listVivePlayers",
                    &[vive.len().to_string()],
                )
            });
            for (_, p) in vive {
                let mode = tr(
                    if !p.vr {
                        "vivecraft.mode.nonVR"
                    } else if p.seated() {
                        "vivecraft.mode.seatedVR"
                    } else {
                        "vivecraft.mode.standingVR"
                    },
                    &[],
                );
                let mut l = format!("{}: {mode}", p.name);
                if w.get(1).map(String::as_str) == Some("withVersion") {
                    l.push_str(&format!(
                        ", {}({})",
                        p.version.full,
                        if p.version.is_valid() {
                            p.version.version_string()
                        } else {
                            "unknown format".into()
                        }
                    ));
                }
                ctx.reply(l);
            }
            Ok(())
        }
        "reload" => {
            let before = st(|s| s.cfg.to_pairs());
            load_config(ctx);
            let after = st(|s| s.cfg.to_pairs());
            let mut changes = 0;
            for (k, v) in &after {
                if before.get(k) != Some(v) {
                    changes += 1;
                    ctx.reply(tr(
                        "vivecraft.command.reload.changed",
                        &[
                            k.clone(),
                            green(display(&before.get(k).cloned().unwrap_or(Value::Null))),
                            green(display(v)),
                        ],
                    ));
                    apply_change(ctx, k);
                }
            }
            ctx.reply(tr("vivecraft.command.reload", &[changes.to_string()]));
            Ok(())
        }
        path => {
            let path = path.to_owned();
            if st(|s| s.cfg.entry(&path).is_none()) {
                ctx.reply(tr("vivecraft.command.unknownConfig", &[red(&path)]));
                return Err("unknown config".into());
            }
            let Some(action) = w.get(1).cloned() else {
                ctx.reply(red(tr("vivecraft.command.noAction", &[])));
                return Err("no action".into());
            };
            let cur = |p: &str| st(|s| display(&s.cfg.get(p)));
            match action.as_str() {
                "get" => {
                    ctx.reply(tr(
                        "vivecraft.command.configGet",
                        &[path.clone(), green(cur(&path))],
                    ));
                    return Ok(());
                }
                "reset" => {
                    st(|s| s.cfg.reset(&path));
                    ctx.reply(tr(
                        "vivecraft.command.configReset",
                        &[path.clone(), green(cur(&path))],
                    ));
                }
                "add" | "remove" | "set" => {
                    let Some(value) = w.get(2).cloned() else {
                        ctx.reply(red(tr("vivecraft.command.noValue", &[])));
                        return Err("no value".into());
                    };
                    if action == "set" {
                        let r = st(|s| s.cfg.set_text(&path, &value));
                        match r {
                            Ok(_) => ctx.reply(tr(
                                "vivecraft.command.configSet",
                                &[path.clone(), green(cur(&path))],
                            )),
                            Err(SetError::ListSet) => {
                                ctx.reply(red(tr("vivecraft.command.list.set", &[])));
                                return Err("list".into());
                            }
                            Err(SetError::NotANumber(v)) => {
                                ctx.reply(red(tr("vivecraft.command.number.invalid", &[red(v)])));
                                return Err("number".into());
                            }
                            Err(SetError::OutOfRange(v, lo, hi)) => {
                                ctx.reply(tr(
                                    "vivecraft.command.number.outOfRange",
                                    &[red(v), green(lo), green(hi), path.clone()],
                                ));
                                return Err("range".into());
                            }
                            Err(SetError::Invalid(v)) => {
                                ctx.reply(tr("vivecraft.command.invalid", &[red(v), path.clone()]));
                                return Err("invalid".into());
                            }
                        }
                    } else {
                        let is_list = st(|s| {
                            s.cfg
                                .entry(&path)
                                .is_some_and(|e| e.kind == config::Kind::List)
                        });
                        if !is_list {
                            ctx.reply(red(tr("vivecraft.command.nonList", &[action.clone()])));
                            return Err("not a list".into());
                        }
                        let changed = st(|s| s.cfg.list_edit(&path, action == "add", &value))
                            .unwrap_or(false);
                        if action == "add" && !changed {
                            ctx.reply(tr("vivecraft.command.list.alreadyIn", &[value.clone()]));
                            return Ok(());
                        }
                        ctx.reply(tr(
                            "vivecraft.command.configSet",
                            &[path.clone(), green(cur(&path))],
                        ));
                    }
                }
                other => {
                    ctx.reply(red(tr(
                        "vivecraft.command.notValidAction",
                        &[other.to_owned()],
                    )));
                    return Err("action".into());
                }
            }
            save_config(ctx);
            apply_change(ctx, &path);
            if st(|s| s.cfg.entry(&path).is_some_and(|e| e.needs_reload)) {
                ctx.reply(tr("vivecraft.command.needsReload", &[]));
            }
            Ok(())
        }
    }
}

/// The side effects of a changed setting (`setOnUpdate` and `setPacketFunction`).
fn apply_change(ctx: &mut Ctx, path: &str) {
    if path == "general.minViveVersion" {
        let m = st(|s| min_version_of(&s.cfg));
        let raw = st(|s| s.cfg.s("general.minViveVersion"));
        if !raw.is_empty() && !m.is_valid() {
            ctx.reply(tr("vivecraft.command.invalid.viveVersion", &[raw]));
        }
        st(|s| s.min_version = m);
    }
    if matches!(
        path,
        "general.vr_only" | "general.vive_only" | "general.minViveVersion" | "general.allow_op"
    ) {
        // updateViveVROnly: kick whoever is no longer allowed, tell the clients whether switching is allowed
        for p in ctx.online() {
            join_check_kick_only(ctx, p.uuid);
        }
        let cfg = st(|s| s.cfg.clone());
        let ids: Vec<u128> = st(|s| s.players.keys().copied().collect());
        for u in ids {
            send(ctx, u, &vr_switching_packet(&cfg));
        }
        return;
    }
    let cfg = st(|s| s.cfg.clone());
    let players: Vec<(u128, Vp)> = st(|s| s.players.iter().map(|(u, p)| (*u, p.clone())).collect());
    let kick = cfg.b("general.kickPlayersOnSettingUpdate");
    let mut unsupported = false;
    for (u, vp) in players {
        let cp = climb_perm(ctx, u, &vp.name);
        let Some(pkt) = update_packet(&cfg, path, &vp, cp) else {
            continue;
        };
        if needs_rejoin(&pkt, vp.net) {
            if kick {
                ctx.kick(&vp.name, &tr("vivecraft.setting.kick", &[]));
            } else {
                unsupported = true;
            }
            continue;
        }
        send(ctx, u, &pkt);
    }
    if unsupported {
        ctx.reply(gold(tr(
            "vivecraft.command.unsupportedClient",
            &[green("general.kickPlayersOnSettingUpdate")],
        )));
    }
    if path == "crawling.enabled" && !cfg.b(path) {
        st(|s| s.players.values_mut().for_each(|p| p.crawling = false));
    }
}

fn join_check_kick_only(ctx: &mut Ctx, uuid: u128) {
    let Some(rec) = ctx.online().into_iter().find(|p| p.uuid == uuid) else {
        return;
    };
    let vp = p_for(uuid);
    let (cfg, min) = st(|s| (s.cfg.clone(), s.min_version.clone()));
    let op = is_op(ctx, uuid);
    if let Some(reason) = kick_reason(
        &cfg,
        &min,
        op,
        &rec.name,
        vp.as_ref().map(|v| (v.vr, &v.version)),
    ) {
        ctx.kick(&rec.name, &reason);
    }
}

// ------------------------------------------------------------------------------------------------ public API

/// For other plugins (the Paper plugin's `VRAPI` / PlaceholderAPI `%vivecraft_mode%`): the player's mode string from
/// `messages.papi.mode.*` ("VR", "Seated VR", "NonVR", "No Vivecraft").
pub fn mode_of(uuid: u128) -> String {
    st(|s| {
        let key = match s.players.get(&uuid) {
            None => "messages.papi.mode.Vanilla",
            Some(p) if !p.vr => "messages.papi.mode.NonVR",
            Some(p) if p.seated() => "messages.papi.mode.SeatedVR",
            Some(_) => "messages.papi.mode.VR",
        };
        s.cfg.s(key)
    })
}

pub fn is_vive_player(uuid: u128) -> bool {
    st(|s| s.players.contains_key(&uuid))
}

pub fn is_vr_player(uuid: u128) -> bool {
    st(|s| s.players.get(&uuid).is_some_and(|p| p.vr))
}

/// `VRAPI.triggerHapticPulse`: `part` is the `VRBodyPart` ordinal (0 main hand, 1 off hand ...). Only VR players on a
/// client that knows haptic packets feel it.
pub fn send_haptic(
    ctx: &mut Ctx,
    uuid: u128,
    part: u8,
    duration: f32,
    frequency: f32,
    amplitude: f32,
    delay: f32,
) -> bool {
    match p_for(uuid) {
        Some(p) if p.vr && proto::accepts(proto::HAPTIC_PACKET, p.net) => {
            send(
                ctx,
                uuid,
                &proto::haptic(part, duration, frequency, amplitude, delay),
            );
            true
        }
        _ => false,
    }
}

pub fn plugin() -> Plugin {
    Plugin::new("vivecraft")
        .command("vivecraft-server-config [args:text]", 2, config_command)
        .alias("vive")
        .alias("vse")
        .on_plugin_message(on_message)
        .every(1, tick)
        .on_join(|ctx| {
            let Some(u) = ctx.player_uuid() else { return };
            let delay = st(|s| s.cfg.i("general.messageAndKickDelay")).max(1) as u64;
            let now = ctx.tick();
            st(|s| s.pending.insert(u, now + delay));
            // announce the channel so a Fabric/NeoForge client sends on it (as the voicechat plugin does)
            let _ = ctx.run_later(1, move |c| {
                let _ = c.host.send_custom_payload_to_player(
                    u,
                    "minecraft:register",
                    proto::CHANNEL.as_bytes(),
                );
            });
        })
        .on_quit(|ctx| {
            let Some(u) = ctx.player_uuid() else { return };
            let name = ctx.try_player().map(|p| p.name.clone()).unwrap_or_default();
            let had = st(|s| {
                s.pending.remove(&u);
                s.nopvp.remove(&u);
                s.players.remove(&u).is_some()
            });
            let _ = had;
            let (on, msg) = st(|s| {
                (
                    s.cfg.b("messages.enabled"),
                    s.cfg.s("messages.leaveMessage"),
                )
            });
            if on && !msg.is_empty() {
                ctx.broadcast(format_message(&msg, &name, &[]));
            }
        })
        .on_death(|ctx, cause| {
            let Some(u) = ctx.player_uuid() else { return };
            let name = ctx.try_player().map(|p| p.name.clone()).unwrap_or_default();
            let (on, vp) = st(|s| {
                (
                    s.cfg.b("messages.enabled"),
                    s.players.get(&u).map(|p| (p.vr, p.seated())),
                )
            });
            if !on {
                return;
            }
            // the killer's name is not part of the hook; the plain death line is the one used
            let _ = cause;
            let m = st(|s| s.cfg.s(&message_path("death", vp)));
            if !m.is_empty() {
                ctx.broadcast(format_message(&m, &name, &[]));
            }
        })
        .on_damage(pvp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with(pairs: &[(&str, &str)]) -> Config {
        let mut c = Config::defaults();
        for (k, v) in pairs {
            c.set_text(k, v).unwrap();
        }
        c
    }

    #[test]
    fn kick_rules() {
        let v = ViveVersion::parse("Vivecraft MC1.21.5 jrbudda-VR 1.3.4");
        let unknown = ViveVersion::unknown();
        let c = cfg_with(&[("general.vr_only", "true")]);
        assert_eq!(
            kick_reason(&c, &unknown, false, "Bob", None).as_deref(),
            Some("This server is configured for VR players only.")
        );
        assert_eq!(
            kick_reason(&c, &unknown, false, "Bob", Some((false, &v))).as_deref(),
            Some("This server is configured for VR players only.")
        );
        assert_eq!(
            kick_reason(&c, &unknown, false, "Bob", Some((true, &v))),
            None
        );
        // an op is let in while allow_op is true
        assert_eq!(kick_reason(&c, &unknown, true, "Bob", None), None);
        let c2 = cfg_with(&[("general.vr_only", "true"), ("general.allow_op", "false")]);
        assert!(kick_reason(&c2, &unknown, true, "Bob", None).is_some());
        let c = cfg_with(&[("general.vive_only", "true")]);
        assert_eq!(
            kick_reason(&c, &unknown, false, "Bob", None).as_deref(),
            Some("This server is configured for Vivecraft players only.")
        );
        assert_eq!(
            kick_reason(&c, &unknown, false, "Bob", Some((false, &v))),
            None
        );
        let min = ViveVersion::parse("1.4.0");
        let c = Config::defaults();
        assert_eq!(
            kick_reason(&c, &min, false, "Bob", Some((true, &v))).as_deref(),
            Some(
                "This server is configured to only allow Vivecraft '1.4.0' and newer. You are using Vivecraft '1.3.4'"
            )
        );
        assert_eq!(
            kick_reason(
                &c,
                &ViveVersion::parse("1.3.0"),
                false,
                "Bob",
                Some((true, &v))
            ),
            None
        );
        // a player without Vivecraft is not "outdated"
        assert_eq!(kick_reason(&c, &min, false, "Bob", None), None);
    }

    #[test]
    fn pvp_matrix() {
        let on = Config::defaults();
        let standing: Mode = (true, false);
        let seated: Mode = (true, true);
        let non: Mode = (false, false);
        for a in [standing, seated, non] {
            for v in [standing, seated, non] {
                assert_eq!(
                    pvp_blocked(&on, a, v, 0),
                    None,
                    "{a:?} vs {v:?} is allowed by default"
                );
            }
        }
        let c = cfg_with(&[("pvp.VRvsVR", "false")]);
        assert_eq!(
            pvp_blocked(&c, standing, standing, 0),
            Some(("vivecraft.mode.standingVR", "vivecraft.mode.standingVR"))
        );
        assert_eq!(pvp_blocked(&c, seated, standing, 0), None);
        let c = cfg_with(&[("pvp.VRvsNONVR", "false")]);
        assert_eq!(
            pvp_blocked(&c, non, standing, 0),
            Some(("vivecraft.mode.nonVR", "vivecraft.mode.standingVR"))
        );
        assert_eq!(
            pvp_blocked(&c, standing, non, 0),
            Some(("vivecraft.mode.nonVR", "vivecraft.mode.standingVR"))
        );
        assert_eq!(pvp_blocked(&c, seated, non, 0), None);
        let c = cfg_with(&[("pvp.SEATEDVRvsNONVR", "false")]);
        assert!(
            pvp_blocked(&c, seated, non, 0).is_some() && pvp_blocked(&c, non, seated, 0).is_some()
        );
        let c = cfg_with(&[("pvp.VRvsSEATEDVR", "false")]);
        assert_eq!(
            pvp_blocked(&c, seated, standing, 0),
            Some(("vivecraft.mode.seatedVR", "vivecraft.mode.standingVR"))
        );
        let c = cfg_with(&[("pvp.SEATEDVRvsSEATEDVR", "false")]);
        assert_eq!(
            pvp_blocked(&c, seated, seated, 0),
            Some(("vivecraft.mode.seatedVR", "vivecraft.mode.seatedVR"))
        );
        // the permission nodes block even when the config allows it
        assert!(pvp_blocked(&on, standing, standing, 1 << 0).is_some());
        assert!(pvp_blocked(&on, seated, standing, 1 << 1).is_some());
        assert!(pvp_blocked(&on, non, standing, 1 << 2).is_some());
        assert!(pvp_blocked(&on, seated, seated, 1 << 3).is_some());
        assert!(pvp_blocked(&on, non, seated, 1 << 4).is_some());
        assert!(pvp_blocked(&on, non, non, 0b11111).is_none());
    }

    #[test]
    fn messages_and_paths() {
        assert_eq!(
            format_message(
                "&player was slain by &cause in standing VR!",
                "Anna",
                &[("&cause", "Zombie")]
            ),
            "Anna was slain by Zombie in standing VR!"
        );
        assert_eq!(message_path("welcome", None), "messages.welcomeVanilla");
        assert_eq!(
            message_path("welcome", Some((true, false))),
            "messages.welcomeVR"
        );
        assert_eq!(
            message_path("death", Some((true, true))),
            "messages.deathSeated"
        );
        assert_eq!(
            message_path("death", Some((false, false))),
            "messages.deathNonVR"
        );
        let c = Config::defaults();
        for kind in ["welcome", "death"] {
            for m in [
                None,
                Some((true, false)),
                Some((true, true)),
                Some((false, false)),
            ] {
                assert!(c.entry(&message_path(kind, m)).is_some(), "{kind} {m:?}");
            }
        }
    }

    #[test]
    fn mc_version_of_the_client() {
        assert_eq!(mc_minor("Vivecraft MC1.21.5 jrbudda-VR 1.3.4"), 21);
        assert_eq!(mc_minor("Vivecraft MC1.12.2 jrbudda-NONVR 1.1.9"), 12);
        assert_eq!(mc_minor("nothing"), 99);
    }

    #[test]
    fn handshake_order_and_contents() {
        let mut c = Config::defaults();
        let vp = Vp {
            name: "A".into(),
            version: ViveVersion::unknown(),
            mc_minor: 21,
            net: proto::AIM_OVERRIDE,
            vr: true,
            state: None,
            draw: 0.0,
            world_scale: 1.0,
            height_scale: 1.0,
            active_part: 0,
            use_part_for_aim: false,
            crawling: false,
            wants_damage_direction: false,
            legacy: [None, None, None],
        };
        let ids = |p: &[Vec<u8>]| p.iter().map(|b| b[0]).collect::<Vec<_>>();
        // defaults: version, requestData, teleport, crawl, attack-while-blocking, vr switching, dual wielding,
        // server vr changes (the bow multipliers differ from the client's), network version
        let p = handshake_packets(&c, &vp, false);
        assert_eq!(
            ids(&p),
            [
                id::VERSION,
                id::REQUESTDATA,
                id::TELEPORT,
                id::CRAWL,
                id::ATTACK_WHILE_BLOCKING,
                id::VR_SWITCHING,
                id::DUAL_WIELDING,
                id::SERVER_VR_CHANGES,
                id::NETWORK_VERSION
            ]
        );
        assert_eq!(
            p[0],
            proto::version_s2c("Vivecraft-Spigot-Extension 1.3.15-1")
        );
        assert_eq!(p.last().unwrap(), &[id::NETWORK_VERSION, 8]);
        c.set_text("climbey.enabled", "true").unwrap();
        c.set_text("climbey.blockmode", "blacklist").unwrap();
        c.set_text("teleport.limitedSurvival", "true").unwrap();
        c.set_text("worldScale.limitRange", "true").unwrap();
        let p = handshake_packets(&c, &vp, false);
        assert!(
            ids(&p).contains(&id::CLIMBING)
                && ids(&p)
                    .iter()
                    .filter(|i| **i == id::SETTING_OVERRIDE)
                    .count()
                    == 2
        );
        // the climb permission lifts the block list
        let climb = |perm| climbey_packet(&c, perm);
        assert_eq!(climb(false)[2], 2);
        assert_eq!(climb(true)[2], 0);
        // legacy clients get no feature packets beyond the basics and no toggle flags
        let mut old = vp.clone();
        old.net = proto::LEGACY;
        let p = handshake_packets(&Config::defaults(), &old, false);
        assert!(
            !ids(&p).contains(&id::ATTACK_WHILE_BLOCKING) && !ids(&p).contains(&id::DUAL_WIELDING)
        );
        assert_eq!(
            p.iter().find(|b| b[0] == id::TELEPORT).unwrap(),
            &[id::TELEPORT]
        );
    }

    #[test]
    fn updates_and_rejoin_rule() {
        let c = Config::defaults();
        let mut vp = Vp {
            name: "A".into(),
            version: ViveVersion::unknown(),
            mc_minor: 21,
            net: proto::OPTION_TOGGLE,
            vr: true,
            state: None,
            draw: 0.0,
            world_scale: 1.0,
            height_scale: 1.0,
            active_part: 0,
            use_part_for_aim: false,
            crawling: false,
            wants_damage_direction: false,
            legacy: [None, None, None],
        };
        assert_eq!(
            update_packet(&c, "teleport.enabled", &vp, false),
            Some(vec![id::TELEPORT, 1])
        );
        assert_eq!(update_packet(&c, "general.vr_only", &vp, false), None);
        assert!(!needs_rejoin(&[id::TELEPORT], vp.net));
        vp.net = proto::DAMAGE_DIRECTION;
        let off = proto::toggle(id::TELEPORT, false, vp.net);
        assert!(
            needs_rejoin(&off, vp.net),
            "switching teleport off needs a rejoin before OPTION_TOGGLE"
        );
        assert!(
            !needs_rejoin(&proto::toggle(id::TELEPORT, true, vp.net), vp.net)
                || proto::toggle(id::TELEPORT, true, vp.net).len() == 1
        );
    }

    #[test]
    fn permission_groups_edit_the_file() {
        let uuid = 0x1234_5678_9abc_def0_1234_5678_9abc_def0u128;
        let mut doc = json!({"groups": {"default": {"nodes": []}, "vive.vivegroup": {"nodes": ["a"]}}, "players": {}});
        assert!(edit_group(&mut doc, uuid, "Anna", "vive.vivegroup", true));
        assert!(
            !edit_group(&mut doc, uuid, "Anna", "vive.vivegroup", true),
            "already in it"
        );
        assert!(
            hplug::player_groups(&doc, uuid, "Anna")
                .iter()
                .any(|g| g == "vive.vivegroup")
        );
        assert!(edit_group(&mut doc, uuid, "Anna", "vive.vivegroup", false));
        assert!(
            !hplug::player_groups(&doc, uuid, "Anna")
                .iter()
                .any(|g| g == "vive.vivegroup")
        );
        // a group the file does not have is left alone ("Group may not exist")
        assert!(!edit_group(
            &mut doc,
            uuid,
            "Anna",
            "vive.non-vivegroup",
            true
        ));
    }

    #[test]
    fn language_and_command_texts() {
        let usage = tr(
            "vivecraft.command.configSet",
            &["teleport.upLimit".into(), "7".into()],
        );
        assert_eq!(usage, "teleport.upLimit is now set to: '7'");
        assert_eq!(
            tr("vivecraft.pvp.canceled", &["a".into(), "b".into()]),
            "canceled a vs b damage"
        );
        assert_eq!(tr("vivecraft.no.such.key", &[]), "vivecraft.no.such.key");
        assert!(tr("vivecraft.serverSettings.teleport.upLimit", &[]).len() > 3);
        // every tooltip key the help command reads belongs to a real setting
        for e in Config::defaults().entries() {
            assert!(
                st(|s| s
                    .lang
                    .contains_key(&format!("vivecraft.serverSettings.{}", e.path))),
                "no help name for {}",
                e.path
            );
        }
    }
}
