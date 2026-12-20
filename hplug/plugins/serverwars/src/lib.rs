//! Serverwars 1.4.0 (serverwars.net) for Horizon. The Paper plugin is a client of the Serverwars service: one lobby
//! per server (1-10 players), a matchmaking queue on the service, and players moved to the game server with the
//! vanilla `transfer` command. Everything the Java plugin does is here: the `/serverwars` (`/sw`) command tree with
//! its permissions, the lobby menus, invitations, queue and tournament readiness, the match stream, the language
//! files (MiniMessage), sounds and action bars. Network calls run on threads (curl), results are applied on the tick.
//! Read `docs/lanes/serverwars.md` for what is proven and what is not.
mod api;
mod mm;
mod state;

use crate::api::{ApiErr, Http};
use crate::state::*;
use hplug::json::{Value, json};
use hplug::{Args, CmdResult, Ctx, Message, Plugin};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const EN_US: &str = include_str!("../lang/en_US.properties");
const NL_BE: &str = include_str!("../lang/nl_BE.properties");

type Task = Box<dyn FnOnce(&mut Ctx) + Send>;

/// Who a message goes to (`Audience`).
#[derive(Clone, Debug, PartialEq)]
enum Aud {
    Player(u128),
    Console,
    Empty,
    Lobby,
    LobbyExcept(u128),
    Everyone,
}

#[derive(Clone, Debug, PartialEq)]
enum MenuKind {
    Lobby,
    /// The access-type selector; `creating` is the first step of the creator stepper.
    Access {
        creating: bool,
    },
    /// The game selector; `access` is what the first step chose (creator stepper).
    Game {
        creating: Option<Access>,
    },
}

struct Cfg {
    secret: String,
    locale: String,
    transfer_on_ready: bool,
    server_ip: String,
    backend: String,
    mc_host: String,
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg {
            secret: String::new(),
            locale: "en_US".into(),
            transfer_on_ready: true,
            server_ip: "IP_FROM_SERVER_PROPERTIES".into(),
            backend: api::DEFAULT_BACKEND.into(),
            mc_host: api::DEFAULT_MC_HOST.into(),
        }
    }
}

struct St {
    core: Core,
    cfg: Cfg,
    props: HashMap<String, String>,
    tasks: Vec<Task>,
    menus: HashMap<u128, (i32, MenuKind)>,
    menu_cd: HashMap<u128, u64>,
    /// Lobby status action bar (every 40 ticks) while no queue runs.
    status_on: bool,
    /// Queue timer (action bar key, start ms) shown every 20 ticks to the lobby.
    timer: Option<(String, u64)>,
    queue_gen: u64,
    loaded: bool,
    http: Arc<dyn Http>,
}

impl St {
    fn new() -> Self {
        St {
            core: Core::default(),
            cfg: Cfg::default(),
            props: parse_props(EN_US),
            tasks: vec![],
            menus: HashMap::new(),
            menu_cd: HashMap::new(),
            status_on: false,
            timer: None,
            queue_gen: 0,
            loaded: false,
            http: Arc::new(api::Curl),
        }
    }
}

static ST: Mutex<Option<St>> = Mutex::new(None);

fn st<T>(f: impl FnOnce(&mut St) -> T) -> T {
    let mut g = ST.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(St::new))
}

fn push_task(f: impl FnOnce(&mut Ctx) + Send + 'static) {
    st(|s| s.tasks.push(Box::new(f)));
}

// ---------------------------------------------------------------------------------------------- language

/// `java.util.Properties` as the language files need it: `key=value`, `#`/`!` comments.
fn parse_props(text: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let l = line.trim_start();
        if l.is_empty() || l.starts_with('#') || l.starts_with('!') {
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            m.insert(k.trim().to_owned(), v.trim_start().to_owned());
        }
    }
    m
}

/// `Translations.get`: the property (the key itself when missing), `MessageFormat` only with arguments, the
/// error/success prefix, then MiniMessage.
fn translate(props: &HashMap<String, String>, key: &str, args: &[String]) -> Value {
    let raw = props.get(key).cloned().unwrap_or_else(|| key.to_owned());
    let body = if args.is_empty() {
        raw
    } else {
        mm::message_format(&raw, args)
    };
    let prefix = prefix_for(key)
        .map(|p| props.get(p).cloned().unwrap_or_else(|| p.to_owned()))
        .unwrap_or_default();
    mm::parse(&format!("{prefix}{body}"))
}

fn as_text(component: Value) -> Message {
    Message::literal(mm::plain(&component)).with_component(component)
}

fn msg(key: &str, args: &[String]) -> Message {
    st(|s| as_text(translate(&s.props, key, args)))
}

fn load_lang(ctx: &Ctx, locale: &str) -> HashMap<String, String> {
    // `plugins/Serverwars/lang/<locale>.properties` of the old server (or a copy under config/hplug) wins, as the
    // Java plugin reads the files from its data folder.
    let mut props = parse_props(EN_US);
    if locale == "nl_BE" {
        props.extend(parse_props(NL_BE));
    }
    let mut candidates = vec![];
    if let Ok(dir) = ctx.host.config_dir() {
        candidates.push(
            dir.join("hplug")
                .join("serverwars")
                .join("lang")
                .join(format!("{locale}.properties")),
        );
    }
    if let Some(dir) = ctx.server_dir() {
        candidates.push(
            dir.join("plugins")
                .join("Serverwars")
                .join("lang")
                .join(format!("{locale}.properties")),
        );
    }
    for p in candidates {
        if let Ok(t) = std::fs::read_to_string(p) {
            props.extend(parse_props(&t));
            break;
        }
    }
    props
}

// ---------------------------------------------------------------------------------------------- config

/// `config/hplug/serverwars.json` first; the old plugin's `config.yml` (flat `key: value` lines) fills what is
/// missing. The server secret is never printed or logged.
fn load_config(ctx: &Ctx) -> Cfg {
    let mut old: HashMap<String, String> = HashMap::new();
    if let Some(dir) = ctx.server_dir() {
        if let Ok(t) =
            std::fs::read_to_string(dir.join("plugins").join("Serverwars").join("config.yml"))
        {
            for line in t.lines() {
                let l = line.trim();
                if l.starts_with('#') || l.is_empty() {
                    continue;
                }
                if let Some((k, v)) = l.split_once(':') {
                    old.insert(
                        k.trim().to_owned(),
                        v.trim().trim_matches('"').trim_matches('\'').to_owned(),
                    );
                }
            }
        }
    }
    let s = |k: &str| {
        ctx.get(k)
            .and_then(|v| v.as_str().map(str::to_owned))
            .or_else(|| old.get(k).cloned())
    };
    let mut cfg = Cfg::default();
    if let Some(v) = s("server_secret") {
        cfg.secret = v;
    }
    if let Some(v) = s("locale") {
        cfg.locale = v;
    }
    cfg.transfer_on_ready = ctx
        .get("transfer_on_match_ready")
        .and_then(|v| v.as_bool())
        .or_else(|| old.get("transfer_on_match_ready").map(|v| v != "false"))
        .unwrap_or(true);
    if let Some(v) = s("server_ip") {
        cfg.server_ip = v;
    }
    if let Some(v) = s("backend_url") {
        cfg.backend = v;
    }
    if let Some(v) = s("minecraft_server_ip") {
        cfg.mc_host = v;
    }
    cfg
}

/// `server.properties` of the running server.
fn server_properties(ctx: &Ctx) -> HashMap<String, String> {
    ctx.server_dir()
        .and_then(|d| std::fs::read_to_string(d.join("server.properties")).ok())
        .map(|t| parse_props(&t))
        .unwrap_or_default()
}

/// `QueueEntryCreateMapper`: `ip:port` when the server accepts transfers and has an IP, else null.
fn transfer_ip(ctx: &Ctx, server_ip: &str) -> Option<String> {
    let props = server_properties(ctx);
    let ip = if server_ip == "IP_FROM_SERVER_PROPERTIES" {
        props.get("server-ip").cloned().unwrap_or_default()
    } else {
        server_ip.to_owned()
    };
    let accepts = props
        .get("accept-transfers")
        .map(|v| v == "true")
        .unwrap_or(false);
    let port = props
        .get("server-port")
        .cloned()
        .unwrap_or_else(|| "25565".into());
    (accepts && !ip.is_empty()).then(|| format!("{ip}:{port}"))
}

// ---------------------------------------------------------------------------------------------- messaging

fn uuids_of(aud: &Aud) -> Vec<u128> {
    match aud {
        Aud::Player(u) => vec![*u],
        Aud::Lobby => st(|s| {
            s.core
                .lobby
                .as_ref()
                .map(|l| l.participants.iter().map(|p| p.uuid).collect())
                .unwrap_or_default()
        }),
        Aud::LobbyExcept(x) => st(|s| {
            s.core
                .lobby
                .as_ref()
                .map(|l| {
                    l.participants
                        .iter()
                        .map(|p| p.uuid)
                        .filter(|u| u != x)
                        .collect()
                })
                .unwrap_or_default()
        }),
        _ => vec![],
    }
}

fn say(ctx: &mut Ctx, aud: &Aud, key: &str, args: &[String]) {
    let t = msg(key, args);
    match aud {
        Aud::Everyone => ctx.host.broadcast(t),
        Aud::Console => ctx.log(t.plain()),
        Aud::Empty => {}
        other => {
            for u in uuids_of(other) {
                ctx.host.tell(u, t.clone());
            }
        }
    }
}

fn bar(ctx: &mut Ctx, aud: &Aud, key: &str, args: &[String]) {
    let t = msg(key, args);
    for u in uuids_of(aud) {
        ctx.host.action_bar(u, t.clone());
    }
}

fn name_of(ctx: &Ctx, u: u128) -> Option<String> {
    ctx.online()
        .into_iter()
        .find(|p| p.uuid == u)
        .map(|p| p.name)
}

/// `SoundKt`: `(sound, pitch, volume, delay ticks)`.
fn play(ctx: &mut Ctx, aud: &Aud, sound: &'static str, pitch: f32, volume: f32, delay: u64) {
    let names: Vec<String> = uuids_of(aud)
        .into_iter()
        .filter_map(|u| name_of(ctx, u))
        .collect();
    if names.is_empty() {
        return;
    }
    let run = move |c: &mut Ctx| {
        for n in &names {
            c.console(format!(
                "execute at {n} run playsound minecraft:{sound} master {n} ~ ~ ~ {volume} {pitch}"
            ));
        }
    };
    if delay == 0 {
        run(ctx);
    } else {
        let _ = ctx.run_later(delay, run);
    }
}

fn lobby_sound(ctx: &mut Ctx, which: &str) {
    match which {
        "set" => play(ctx, &Aud::Lobby, "ui.button.click", 1.0, 0.5, 0),
        "join" => play(ctx, &Aud::Lobby, "entity.arrow.hit_player", 2.0, 1.0, 0),
        "leave" | "kick" | "revoke" => play(ctx, &Aud::Lobby, "ui.toast.out", 1.0, 5.0, 0),
        "invite" => play(ctx, &Aud::Lobby, "ui.toast.in", 1.0, 5.0, 0),
        "enter_queue" => play(ctx, &Aud::Lobby, "block.beacon.activate", 1.0, 1.0, 0),
        "leave_queue" => play(ctx, &Aud::Lobby, "block.beacon.deactivate", 1.0, 1.0, 0),
        "match_found" => {
            play(ctx, &Aud::Lobby, "block.end_portal.spawn", 1.0, 0.5, 0);
            play(ctx, &Aud::Lobby, "item.goat_horn.sound.2", 1.0, 1.0, 12);
        }
        _ => {}
    }
}

fn fail_to(ctx: &mut Ctx, aud: &Aud, f: &Fail) {
    say(ctx, aud, f.key, &f.args);
}

// ---------------------------------------------------------------------------------------------- permissions

const TREE: &[(&str, &str)] = &[
    ("serverwars.commands.config", "serverwars.commands"),
    (
        "serverwars.commands.config.reload",
        "serverwars.commands.config",
    ),
    ("serverwars.commands.lobby", "serverwars.commands"),
    (
        "serverwars.commands.lobby.menu",
        "serverwars.commands.lobby",
    ),
    (
        "serverwars.commands.lobby.create",
        "serverwars.commands.lobby",
    ),
    ("serverwars.commands.lobby.set", "serverwars.commands.lobby"),
    (
        "serverwars.commands.lobby.set.access",
        "serverwars.commands.lobby.set",
    ),
    (
        "serverwars.commands.lobby.set.game",
        "serverwars.commands.lobby.set",
    ),
    (
        "serverwars.commands.lobby.invite",
        "serverwars.commands.lobby",
    ),
    (
        "serverwars.commands.lobby.uninvite",
        "serverwars.commands.lobby",
    ),
    (
        "serverwars.commands.lobby.delete",
        "serverwars.commands.lobby",
    ),
    (
        "serverwars.commands.lobby.join",
        "serverwars.commands.lobby",
    ),
    (
        "serverwars.commands.lobby.join.others",
        "serverwars.commands.lobby",
    ),
    (
        "serverwars.commands.lobby.leave",
        "serverwars.commands.lobby",
    ),
    (
        "serverwars.commands.lobby.kick",
        "serverwars.commands.lobby",
    ),
    ("serverwars.commands.queue", "serverwars.commands"),
    (
        "serverwars.commands.queue.enter",
        "serverwars.commands.queue",
    ),
    (
        "serverwars.commands.queue.leave",
        "serverwars.commands.queue",
    ),
    ("serverwars.commands.match.enter", ""),
    ("serverwars.commands.tournament.ready", ""),
    ("serverwars.commands.tournament.unready", ""),
];

/// Nodes with `default: true` in plugin.yml (everything else is `default: op`).
const DEFAULT_TRUE: &[&str] = &[
    "serverwars.commands.lobby.menu",
    "serverwars.commands.lobby.join",
    "serverwars.commands.lobby.leave",
    "serverwars.commands.match.enter",
];

/// A node and all the parents that grant it as a child (Bukkit permission children).
fn chain(node: &str) -> Vec<String> {
    let mut v = vec![node.to_owned()];
    let mut cur = node.to_owned();
    while let Some((_, parent)) = TREE.iter().find(|(n, _)| *n == cur) {
        if parent.is_empty() {
            break;
        }
        v.push((*parent).to_owned());
        cur = (*parent).to_owned();
    }
    if node.starts_with("serverwars.commands.") && !v.iter().any(|n| n == "serverwars.commands") {
        v.push("serverwars.commands".into());
    }
    v
}

fn allowed(ctx: &Ctx, node: &str) -> bool {
    let Some(p) = ctx.try_player() else {
        return true;
    };
    allowed_for(ctx, p.uuid, &p.name, node)
}

fn allowed_for(ctx: &Ctx, uuid: u128, name: &str, node: &str) -> bool {
    let chain = chain(node);
    if chain.iter().any(|n| ctx.has_perm(uuid, name, n)) {
        return true;
    }
    DEFAULT_TRUE.contains(&node) && ctx.has_default_perm(uuid, name, node)
}

// ---------------------------------------------------------------------------------------------- items / menus

fn snbt_item(
    material: &str,
    name_mm: &str,
    lore_mm: &[String],
    head_of: Option<&str>,
) -> Option<hplug::ItemStack> {
    let mut name = mm::parse(name_mm);
    name["italic"] = json!(false);
    let lore: Vec<Value> = lore_mm
        .iter()
        .map(|l| {
            let mut c = mm::parse(l);
            c["italic"] = json!(false);
            c
        })
        .collect();
    let mut comps = format!("\"minecraft:custom_name\":{}", name);
    if !lore.is_empty() {
        comps.push_str(&format!(",\"minecraft:lore\":{}", Value::Array(lore)));
    }
    if let Some(n) = head_of {
        comps.push_str(&format!(",\"minecraft:profile\":{{\"name\":{}}}", json!(n)));
    }
    let id = format!("minecraft:{}", material.to_lowercase());
    hplug::item_from_snbt(&format!(
        "{{id:{},count:1,components:{{{comps}}}}}",
        json!(id)
    ))
}

#[derive(Clone, Debug, PartialEq)]
enum Action {
    None,
    Kick(u128, String),
    Join,
    QueueEnter,
    QueueLeave,
    Delete,
    Game,
    Access,
    PickAccess(Access),
    PickGame(String),
}

type Layout = Vec<(Option<hplug::ItemStack>, Action)>;

const TITLE_LOBBY: &str = "Serverwar";
const SHADOW: &str = "<shadow:#A35700:0.75>";

fn filler() -> Option<hplug::ItemStack> {
    snbt_item("gray_stained_glass_pane", "", &[], None)
}

fn lobby_layout(ctx: &Ctx, viewer: u128, viewer_name: &str) -> Layout {
    let mut v: Layout = (0..54).map(|_| (filler(), Action::None)).collect();
    let (lobby, has_match, in_queue) =
        st(|s| (s.core.lobby.clone(), s.core.has_match(), s.core.in_queue()));
    let Some(l) = lobby else { return v };
    let has = |node: &str| allowed_for(ctx, viewer, viewer_name, node);
    let slots = [20usize, 21, 22, 23, 24, 29, 30, 31, 32, 33];
    for (i, p) in l.participants.iter().enumerate().take(10) {
        let can = has("serverwars.commands.lobby.kick") && !has_match;
        let lore = if can {
            vec![format!("{SHADOW}<white>Click to kick {}.", p.name)]
        } else {
            vec![]
        };
        v[slots[i]] = (
            snbt_item(
                "player_head",
                &format!("{SHADOW}<yellow>{}", p.name),
                &lore,
                Some(&p.name),
            ),
            if can {
                Action::Kick(p.uuid, p.name.clone())
            } else {
                Action::None
            },
        );
    }
    if l.participants.len() < MAX_LOBBY_SIZE
        && has("serverwars.commands.lobby.join")
        && !l.participants.iter().any(|p| p.uuid == viewer)
        && !has_match
    {
        v[slots[l.participants.len()]] = (
            snbt_item(
                "acacia_button",
                &format!("{SHADOW}<yellow>Join Serverwar"),
                &[format!("{SHADOW}<white>Click to join the Serverwar.")],
                None,
            ),
            Action::Join,
        );
    }
    let can_queue = has(if in_queue {
        "serverwars.commands.queue.leave"
    } else {
        "serverwars.commands.queue.enter"
    });
    let (qmat, qname) = if in_queue {
        ("ender_eye", "In queue...".to_owned())
    } else if has_match {
        ("ender_pearl", "Preparing match...".to_owned())
    } else if can_queue {
        ("ender_pearl", "Enter queue".to_owned())
    } else {
        ("ender_pearl", "Waiting for players...".to_owned())
    };
    let qlore = if can_queue && !has_match {
        vec![format!(
            "{SHADOW}<white>{}",
            if in_queue {
                "Click to leave queue."
            } else {
                "Click to enter the match making queue."
            }
        )]
    } else {
        vec![]
    };
    v[4] = (
        snbt_item(qmat, &format!("{SHADOW}<gold><bold>{qname}"), &qlore, None),
        if !can_queue || has_match {
            Action::None
        } else if in_queue {
            Action::QueueLeave
        } else {
            Action::QueueEnter
        },
    );
    v[8] = if has_match || !has("serverwars.commands.lobby.delete") {
        (filler(), Action::None)
    } else {
        (
            snbt_item(
                "barrier",
                &format!("{SHADOW}<yellow>Delete lobby"),
                &[format!("{SHADOW}<white>Click to delete lobby.")],
                None,
            ),
            Action::Delete,
        )
    };
    let can_game = has("serverwars.commands.lobby.set.game") && !has_match;
    let gmat = st(|s| s.core.game_type(&l.game.name).map(|g| g.material.clone()))
        .unwrap_or(l.game.material.clone());
    let mut glore: Vec<String> = l
        .game
        .description
        .iter()
        .map(|d| format!("{SHADOW}<white>{d}"))
        .collect();
    if can_game {
        glore.push(format!("{SHADOW}<yellow>Click to change the game."));
    }
    v[26] = (
        snbt_item(
            &gmat,
            &format!("{SHADOW}<yellow>Game: <gold>{}", capitalize(&l.game.name)),
            &glore,
            None,
        ),
        if can_game { Action::Game } else { Action::None },
    );
    let can_access = has("serverwars.commands.lobby.set.access") && !has_match;
    let mut alore = vec![format!("{SHADOW}<white>{}", l.access.description())];
    if can_access {
        alore.push(format!("{SHADOW}<yellow>Click to change who can join."));
    }
    v[35] = (
        snbt_item(
            &l.access.material().replace("minecraft:", ""),
            &format!("{SHADOW}<yellow>Access: <gold>{}", l.access.title()),
            &alore,
            None,
        ),
        if can_access {
            Action::Access
        } else {
            Action::None
        },
    );
    v
}

fn access_layout() -> Layout {
    let mut v: Layout = (0..27).map(|_| (filler(), Action::None)).collect();
    for (slot, a) in [(11usize, Access::Open), (15, Access::InviteOnly)] {
        v[slot] = (
            snbt_item(
                &a.material().replace("minecraft:", ""),
                &format!("{SHADOW}<yellow>{}", a.title()),
                &[format!("{SHADOW}<white>{}", a.description())],
                None,
            ),
            Action::PickAccess(a),
        );
    }
    v
}

fn game_layout() -> Layout {
    let mut v: Layout = (0..27).map(|_| (filler(), Action::None)).collect();
    let slots = [10usize, 11, 12, 13, 14, 15, 16];
    let games = st(|s| s.core.game_types.clone());
    for (i, g) in games.iter().enumerate().take(slots.len()) {
        let lore: Vec<String> = g
            .description
            .iter()
            .map(|d| format!("{SHADOW}<white>{d}"))
            .collect();
        v[slots[i]] = (
            snbt_item(
                &g.material,
                &format!("{SHADOW}<yellow>{}", g.name),
                &lore,
                None,
            ),
            Action::PickGame(g.name.clone()),
        );
    }
    v
}

fn layout_of(
    ctx: &Ctx,
    viewer: u128,
    viewer_name: &str,
    kind: &MenuKind,
) -> (Layout, &'static str) {
    match kind {
        MenuKind::Lobby => (lobby_layout(ctx, viewer, viewer_name), TITLE_LOBBY),
        MenuKind::Access { .. } => (access_layout(), "Who can join?"),
        MenuKind::Game { .. } => (game_layout(), "What game?"),
    }
}

fn open_menu(ctx: &mut Ctx, viewer: u128, kind: MenuKind) {
    let Some(name) = name_of(ctx, viewer) else {
        return;
    };
    let (layout, title) = layout_of(ctx, viewer, &name, &kind);
    let rows = (layout.len() / 9) as u8;
    let items: Vec<Option<hplug::ItemStack>> = layout.into_iter().map(|(i, _)| i).collect();
    if let Some(w) = ctx
        .host
        .open_menu(viewer, rows, Message::literal(title), items)
    {
        st(|s| s.menus.insert(viewer, (w, kind)));
    }
}

fn open_menu_later(ctx: &mut Ctx, viewer: u128, kind: MenuKind) {
    let _ = ctx.run_later(1, move |c| open_menu(c, viewer, kind.clone()));
}

fn refresh_lobby_menus(ctx: &mut Ctx) {
    let viewers: Vec<u128> = st(|s| {
        s.menus
            .iter()
            .filter(|(_, (_, k))| *k == MenuKind::Lobby)
            .map(|(u, _)| *u)
            .collect()
    });
    for v in viewers {
        let Some(name) = name_of(ctx, v) else {
            continue;
        };
        let (layout, _) = layout_of(ctx, v, &name, &MenuKind::Lobby);
        ctx.host
            .set_menu_items(v, layout.into_iter().map(|(i, _)| i).collect());
    }
}

fn close_lobby_menus(ctx: &mut Ctx) {
    let viewers: Vec<u128> = st(|s| {
        s.menus
            .iter()
            .filter(|(_, (_, k))| *k == MenuKind::Lobby)
            .map(|(u, _)| *u)
            .collect()
    });
    for v in viewers {
        ctx.host.close_menu(v);
        st(|s| s.menus.remove(&v));
    }
}

fn menu_click(ctx: &mut Ctx, window: i32, slot: i32) {
    let Some(viewer) = ctx.player_uuid() else {
        return;
    };
    let Some((w, kind)) = st(|s| s.menus.get(&viewer).cloned()) else {
        return;
    };
    if w != window || slot < 0 {
        return;
    }
    let Some(name) = name_of(ctx, viewer) else {
        return;
    };
    // MenuCooldownService: 8 ticks between clicks of one player
    let now = ctx.tick();
    if st(|s| s.menu_cd.get(&viewer).is_some_and(|until| now < *until)) {
        return;
    }
    let (layout, _) = layout_of(ctx, viewer, &name, &kind);
    let Some((_, action)) = layout.into_iter().nth(slot as usize) else {
        return;
    };
    if action == Action::None {
        return;
    }
    st(|s| s.menu_cd.insert(viewer, now + 8));
    play(ctx, &Aud::Player(viewer), "ui.button.click", 1.0, 0.5, 0);
    match (kind, action) {
        (MenuKind::Lobby, Action::Join) => {
            op_join(ctx, &Aud::Player(viewer), viewer, &name);
            refresh_lobby_menus(ctx);
        }
        (MenuKind::Lobby, Action::Kick(u, n)) => {
            op_kick(ctx, &Aud::Player(viewer), u, &n);
            if st(|s| s.menus.get(&u).is_some()) {
                ctx.host.close_menu(u);
                st(|s| s.menus.remove(&u));
            }
            refresh_lobby_menus(ctx);
        }
        (MenuKind::Lobby, Action::QueueEnter) => {
            enter_queue(ctx, Aud::Player(viewer), false);
            refresh_lobby_menus(ctx);
        }
        (MenuKind::Lobby, Action::QueueLeave) => {
            leave_queue(ctx, Aud::Player(viewer));
            refresh_lobby_menus(ctx);
        }
        (MenuKind::Lobby, Action::Delete) => {
            op_delete(ctx, &Aud::Player(viewer), false);
        }
        (MenuKind::Lobby, Action::Game) => {
            open_menu_later(ctx, viewer, MenuKind::Game { creating: None })
        }
        (MenuKind::Lobby, Action::Access) => {
            open_menu_later(ctx, viewer, MenuKind::Access { creating: false })
        }
        (MenuKind::Access { creating }, Action::PickAccess(a)) => {
            if !allowed_for(ctx, viewer, &name, "serverwars.commands.lobby.set.game") {
                return;
            }
            if creating {
                open_menu_later(ctx, viewer, MenuKind::Game { creating: Some(a) });
            } else {
                op_set_access(ctx, &Aud::Player(viewer), a);
                open_menu_later(ctx, viewer, MenuKind::Lobby);
            }
        }
        (MenuKind::Game { creating }, Action::PickGame(g)) => {
            if !allowed_for(ctx, viewer, &name, "serverwars.commands.lobby.set.game") {
                return;
            }
            let Some(game) = st(|s| s.core.game_type(&g).cloned()) else {
                return;
            };
            match creating {
                Some(a) => {
                    if op_create(
                        ctx,
                        &Aud::Player(viewer),
                        Some((viewer, name.clone())),
                        a,
                        game,
                    ) {
                        open_menu_later(ctx, viewer, MenuKind::Lobby);
                    }
                }
                None => {
                    op_set_game(ctx, &Aud::Player(viewer), game);
                    open_menu_later(ctx, viewer, MenuKind::Lobby);
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------------- lobby operations

/// Every lobby change makes the Java `lobby` property leave the queue (`ObservableProperty.afterChange`).
fn lobby_changed(ctx: &mut Ctx) {
    if st(|s| s.core.in_queue()) {
        leave_queue(ctx, Aud::Empty);
    }
}

fn counts(l: &Lobby) -> [String; 2] {
    [l.participants.len().to_string(), MAX_LOBBY_SIZE.to_string()]
}

/// `LobbyCreateOperation`; true on success.
fn op_create(
    ctx: &mut Ctx,
    to: &Aud,
    executor: Option<(u128, String)>,
    access: Access,
    game: GameType,
) -> bool {
    match st(|s| s.core.create_lobby(access, game)) {
        Err(f) => {
            fail_to(ctx, to, &f);
            false
        }
        Ok(_) => {
            st(|s| s.status_on = true);
            if access == Access::Open {
                match &executor {
                    Some((_, n)) => say(
                        ctx,
                        &Aud::Everyone,
                        "command.lobby.create.success.open_announcement_by_player",
                        &[n.clone()],
                    ),
                    None => say(
                        ctx,
                        &Aud::Everyone,
                        "command.lobby.create.success.open_announcement",
                        &[],
                    ),
                }
            }
            if let Some((u, n)) = executor {
                if let Ok(l) = st(|s| s.core.join(u, &n, true)) {
                    lobby_sound(ctx, "join");
                    let _ = l;
                }
            }
            say(ctx, to, "command.lobby.create.success", &[]);
            lobby_changed(ctx);
            true
        }
    }
}

fn op_join(ctx: &mut Ctx, to: &Aud, uuid: u128, name: &str) -> bool {
    match st(|s| s.core.join(uuid, name, false)) {
        Ok(l) => {
            lobby_sound(ctx, "join");
            say(ctx, &Aud::Player(uuid), "command.lobby.join.success", &[]);
            let c = counts(&l);
            say(
                ctx,
                &Aud::Lobby,
                "command.lobby.join.success.notify_lobby",
                &[name.to_owned(), c[0].clone(), c[1].clone()],
            );
            lobby_changed(ctx);
            true
        }
        Err(f) => {
            // the Java join operation reports to the joiner
            let _ = to;
            fail_to(ctx, &Aud::Player(uuid), &f);
            false
        }
    }
}

fn op_kick(ctx: &mut Ctx, to: &Aud, uuid: u128, name: &str) -> bool {
    match st(|s| s.core.kick(uuid)) {
        Ok(l) => {
            lobby_sound(ctx, "kick");
            say(ctx, to, "command.lobby.kick.success", &[name.to_owned()]);
            let c = counts(&l);
            say(
                ctx,
                &Aud::Lobby,
                "command.lobby.kick.success.notify_lobby",
                &[name.to_owned(), c[0].clone(), c[1].clone()],
            );
            say(
                ctx,
                &Aud::Player(uuid),
                "command.lobby.kick.success.notify_kickee",
                &[],
            );
            lobby_changed(ctx);
            true
        }
        Err(f) => {
            fail_to(ctx, to, &f);
            false
        }
    }
}

fn op_delete(ctx: &mut Ctx, to: &Aud, confirmed: bool) -> bool {
    if !confirmed {
        // unconfirmedDelete: only a warning, and only when there is a lobby to delete
        let key = if st(|s| s.core.lobby.is_some()) {
            "command.lobby.delete.error.warning"
        } else {
            "command.lobby.delete.error.no_lobby"
        };
        say(ctx, to, key, &[]);
        return st(|s| s.core.lobby.is_some());
    }
    let audience_before = Aud::Lobby;
    let who = uuids_of(&audience_before);
    match st(|s| s.core.delete()) {
        Ok(_) => {
            st(|s| s.status_on = false);
            close_lobby_menus(ctx);
            let t = msg("command.lobby.delete.success.notify_lobby", &[]);
            for u in who {
                ctx.host.tell(u, t.clone());
            }
            lobby_changed(ctx);
            true
        }
        Err(f) => {
            fail_to(ctx, to, &f);
            false
        }
    }
}

fn op_set_access(ctx: &mut Ctx, to: &Aud, a: Access) -> bool {
    match st(|s| s.core.set_access(a)) {
        Ok(_) => {
            lobby_sound(ctx, "set");
            say(
                ctx,
                to,
                "command.lobby.set.access_type.success",
                &[a.value().to_owned()],
            );
            say(
                ctx,
                &Aud::Lobby,
                "command.lobby.set.access_type.success.notify_lobby",
                &[a.value().to_owned()],
            );
            if a == Access::Open {
                say(
                    ctx,
                    &Aud::Everyone,
                    "command.lobby.set.access_type.success.open_announcement",
                    &[],
                );
            }
            lobby_changed(ctx);
            true
        }
        Err(f) => {
            fail_to(ctx, to, &f);
            false
        }
    }
}

fn op_set_game(ctx: &mut Ctx, to: &Aud, g: GameType) -> bool {
    let name = g.name.clone();
    match st(|s| s.core.set_game(g)) {
        Ok(_) => {
            lobby_sound(ctx, "set");
            say(
                ctx,
                to,
                "command.lobby.set.game_type.success",
                &[name.clone()],
            );
            say(
                ctx,
                &Aud::Lobby,
                "command.lobby.set.game_type.success.notify_lobby",
                &[name],
            );
            lobby_changed(ctx);
            true
        }
        Err(f) => {
            fail_to(ctx, to, &f);
            false
        }
    }
}

// ---------------------------------------------------------------------------------------------- queue / match

fn api_error_key(e: &ApiErr, map: &[(&str, &'static str)]) -> &'static str {
    map.iter()
        .find(|(c, _)| *c == e.code)
        .map(|(_, k)| *k)
        .unwrap_or("command.error.api_exception")
}

fn log_api(what: &str, e: &ApiErr) {
    println!(
        "[serverwars] [API] {} | {} | {}: {}",
        e.status, what, e.code, e.message
    );
}

/// The match check the Java `MatchService.checkInMatch` makes (blocking: call from a thread).
fn check_in_match(http: &dyn Http, backend: &str, server_uuid: &str) -> Result<bool, ApiErr> {
    let url = format!(
        "{}/matches?filter_server_uuid={server_uuid}&filter_in_session=true",
        api::base(backend)
    );
    let (code, body) = http.request("GET", &url, None).map_err(|e| ApiErr {
        status: 0,
        code: "IO".into(),
        message: e,
    })?;
    api::parse_match_count(&api::check(code, &body)?).map(|n| n > 0)
}

fn enter_queue(ctx: &mut Ctx, to: Aud, tournament: bool) {
    let tick = ctx.tick();
    match st(|s| s.core.can_enter_queue(tick)) {
        Err(None) => return,
        Err(Some(f)) => return fail_to(ctx, &to, &f),
        Ok(()) => {}
    }
    say(
        ctx,
        &to,
        if tournament {
            "command.tournament.readying"
        } else {
            "command.queue.entering"
        },
        &[],
    );
    let (http, cfg_backend, secret, server_ip, server, lobby) = st(|s| {
        (
            s.http.clone(),
            s.cfg.backend.clone(),
            s.cfg.secret.clone(),
            s.cfg.server_ip.clone(),
            s.core.server.clone(),
            s.core.lobby.clone(),
        )
    });
    let Some(lobby) = lobby else { return };
    let ip = transfer_ip(ctx, &server_ip);
    let players = lobby.participants.clone();
    let game = lobby.game.name.clone();
    let participants = players.len();
    std::thread::spawn(move || {
        let result = (|| -> Result<Result<String, &'static str>, ApiErr> {
            let server = server.ok_or_else(|| ApiErr { status: 0, code: "NO_SERVER".into(), message: "Cached server is null. Is the secret correctly configured in the plugin's config?".into() })?;
            if check_in_match(&*http, &cfg_backend, &server.uuid)? {
                return Ok(Err("command.queue.enter.error.already_in_match"));
            }
            let entry = api::queue_entry_body(&secret, &players, &game, ip.as_deref());
            let (url, body) = if tournament {
                (
                    format!("{}/tournamentParticipants/ready", api::base(&cfg_backend)),
                    json!({"queueEntryCreateDto": entry}),
                )
            } else {
                (format!("{}/queue/enter", api::base(&cfg_backend)), entry)
            };
            let (code, resp) = http
                .request("POST", &url, Some(&body.to_string()))
                .map_err(|e| ApiErr {
                    status: 0,
                    code: "IO".into(),
                    message: e,
                })?;
            api::parse_queue_uuid(&api::check(code, &resp)?).map(Ok)
        })();
        push_task(move |ctx| match result {
            Ok(Err(key)) => say(
                ctx,
                &to,
                key,
                &[participants.to_string(), MIN_LOBBY_SIZE.to_string()],
            ),
            Ok(Ok(uuid)) => queue_entered(ctx, uuid, tournament),
            Err(e) => {
                log_api(
                    if tournament {
                        "Could not ready for tournament"
                    } else {
                        "Could not enter queue"
                    },
                    &e,
                );
                let map: &[(&str, &'static str)] = if tournament {
                    &[
                        (
                            "SERVER_SECRET_SECRET_NOT_FOUND",
                            "command.error.invalid_server_secret",
                        ),
                        (
                            "TOURNAMENT_PARTICIPANT_VALIDATION_READY_ALREADY_READY",
                            "command.tournament.ready.error.already_ready",
                        ),
                        (
                            "TOURNAMENT_PARTICIPANT_VALIDATION_READY_NOT_IN_READY_TOURNAMENT",
                            "command.tournament.ready.error.no_tournament",
                        ),
                        (
                            "TOURNAMENT_PARTICIPANT_VALIDATION_READY_INVALID_GAME_TYPE",
                            "command.tournament.ready.error.invalid_game_type",
                        ),
                        (
                            "TOURNAMENT_PARTICIPANT_VALIDATION_READY_INVALID_TEAM_SIZE",
                            "command.tournament.ready.error.invalid_team_size",
                        ),
                    ]
                } else {
                    &[(
                        "QUEUE_ENTRY_VALIDATION_ALREADY_IN_MATCH",
                        "command.queue.enter.error.already_in_match",
                    )]
                };
                say(ctx, &to, api_error_key(&e, map), &[]);
            }
        });
    });
}

fn queue_entered(ctx: &mut Ctx, uuid: String, tournament: bool) {
    let now = hplug::now_ms();
    let tick = ctx.tick();
    let (gen_, backend) = st(|s| {
        s.core.queue_uuid = Some(uuid.clone());
        s.core.queue_enter_ms = Some(now);
        s.timer = Some((
            if tournament {
                "queue.tournament_waiting.action_bar"
            } else {
                "queue.time_in_queue.action_bar"
            }
            .to_owned(),
            now,
        ));
        s.status_on = false;
        s.core.cooldown_until = tick + if tournament { 50 } else { COOLDOWN_AFTER_ENTER };
        s.queue_gen += 1;
        (s.queue_gen, s.cfg.backend.clone())
    });
    say(
        ctx,
        &Aud::Lobby,
        if tournament {
            "command.tournament.ready.success"
        } else {
            "command.queue.enter.success.notify_lobby"
        },
        &[],
    );
    lobby_sound(ctx, "enter_queue");
    println!(
        "[serverwars] [QUEUE] {}",
        if tournament {
            "Server marked ready, waiting for tournament to start..."
        } else {
            "Entering queue, searching for opponents..."
        }
    );
    // the queue stream: no event for 10 s ends it
    let url = format!("{}/queue/{uuid}", api::base(&backend));
    std::thread::spawn(move || {
        let result = api::sse(&url, Duration::from_secs(10), |data| {
            if st(|s| s.queue_gen != gen_) {
                return false;
            }
            if let Some(ev) = api::parse_queue_event(data) {
                push_task(move |ctx| on_queue_event(ctx, ev));
            }
            true
        });
        if let Err(e) = result {
            if st(|s| s.queue_gen == gen_) {
                println!("[serverwars] [QUEUE LISTEN Error] {e}");
                push_task(|ctx| leave_queue(ctx, Aud::Empty));
            }
        }
    });
}

fn on_queue_event(ctx: &mut Ctx, ev: api::QueueStatus) {
    use api::QueueStatus::*;
    match ev {
        MatchFound(m) => {
            close_lobby_menus(ctx);
            let backend = st(|s| {
                s.core.queue_uuid = None;
                s.core.queue_enter_ms = None;
                s.timer = None;
                s.core.match_uuid = Some(m.clone());
                s.queue_gen += 1;
                s.cfg.backend.clone()
            });
            bar(ctx, &Aud::Lobby, "queue.match_found.action_bar", &[]);
            say(ctx, &Aud::Lobby, "queue.success.match_found", &[]);
            lobby_sound(ctx, "match_found");
            listen_match(m, backend);
        }
        LeftQueue => {
            if st(|s| s.core.in_queue()) {
                say(
                    ctx,
                    &Aud::Lobby,
                    "command.queue.leave.error.forced_to_leave_queue",
                    &[],
                );
                leave_queue(ctx, Aud::Empty);
            }
        }
        TournamentCancelled => {
            println!("[serverwars] [QUEUE] Tournament cancelled");
            say(
                ctx,
                &Aud::Lobby,
                "command.tournament.ready.error.tournament_cancelled",
                &[],
            );
            leave_queue(ctx, Aud::Empty);
        }
        NoMatchFound => println!(
            "[serverwars] [QUEUE] Time in queue: {}ms",
            st(|s| s
                .core
                .queue_enter_ms
                .map(|t| hplug::now_ms().saturating_sub(t))
                .unwrap_or(0))
        ),
        Error(e) => println!("[serverwars] [QUEUE] ERROR: {e}"),
    }
}

fn listen_match(match_uuid: String, backend: String) {
    let url = format!("{}/matches/{match_uuid}/status", api::base(&backend));
    std::thread::spawn(move || {
        let r = api::sse(&url, Duration::from_secs(120), |data| {
            match api::parse_match_event(data) {
                Some(s) if s == "open" => {
                    println!("[serverwars] [QUEUE] Match open! Game server is ready to join.");
                    push_task(send_lobby_to_match);
                    return false;
                }
                Some(s) => println!(
                    "[serverwars] [QUEUE] MatchStatusEvent(matchUuid={match_uuid}, status={s})"
                ),
                None => {}
            }
            true
        });
        if let Err(e) = r {
            println!("[serverwars] [MATCH STATUS LISTEN Error] {e}");
        }
    });
}

/// `Lobby.sendParticipantsToMatch`.
fn send_lobby_to_match(ctx: &mut Ctx) {
    let Some(lobby) = st(|s| s.core.lobby.clone()) else {
        println!("[serverwars] Could not send Lobby to match, no lobby found.");
        return;
    };
    let (slug, host, transfer) = st(|s| {
        (
            s.core.server.as_ref().map(|x| x.slug.clone()),
            s.cfg.mc_host.clone(),
            s.cfg.transfer_on_ready,
        )
    });
    let slug = slug.unwrap_or_default();
    say(
        ctx,
        &Aud::Lobby,
        "queue.success.match_ready",
        &[slug.clone()],
    );
    if transfer {
        for p in &lobby.participants {
            match transfer_line(&slug, &host, &p.name) {
                Some(line) => ctx.console(line),
                None => println!(
                    "[serverwars] [MATCH] Transfer aborted - serverSlug or host failed sanitisation (slug='{slug}')"
                ),
            }
        }
    }
    st(|s| s.core.match_uuid = None);
    op_delete(ctx, &Aud::Empty, true);
}

fn leave_queue(ctx: &mut Ctx, to: Aud) {
    let tick = ctx.tick();
    if st(|s| s.core.cooling(tick)) {
        return;
    }
    let Some(q) = st(|s| s.core.queue_uuid.clone()) else {
        return say(ctx, &to, "command.queue.leave.error.not_in_queue", &[]);
    };
    let (http, backend) = st(|s| {
        s.core.queue_uuid = None;
        s.timer = None;
        s.queue_gen += 1;
        (s.http.clone(), s.cfg.backend.clone())
    });
    say(ctx, &to, "command.queue.leaving", &[]);
    std::thread::spawn(move || {
        let url = format!("{}/queue/leave", api::base(&backend));
        let r = http
            .request("PUT", &url, Some(&json!({"queueEntryUuid": q}).to_string()))
            .map_err(|e| ApiErr {
                status: 0,
                code: "IO".into(),
                message: e,
            })
            .and_then(|(c, b)| api::check(c, &b));
        push_task(move |ctx| match r {
            Ok(_) => {
                let tick = ctx.tick();
                if st(|s| s.core.lobby.is_some()) {
                    say(
                        ctx,
                        &Aud::Lobby,
                        "command.queue.leave.success.notify_lobby",
                        &[],
                    );
                    lobby_sound(ctx, "leave_queue");
                    st(|s| s.status_on = true);
                }
                let waited = st(|s| {
                    s.core
                        .queue_enter_ms
                        .take()
                        .map(|t| hplug::now_ms().saturating_sub(t))
                        .unwrap_or(0)
                });
                println!("[serverwars] [QUEUE] Left queue, time in queue: {waited}ms");
                st(|s| s.core.cooldown_until = tick + COOLDOWN_AFTER_LEAVE);
            }
            Err(e) => {
                log_api("Could not leave queue", &e);
                say(
                    ctx,
                    &to,
                    api_error_key(
                        &e,
                        &[(
                            "QUEUE_ENTRY_NOT_IN_QUEUE",
                            "command.queue.leave.error.not_in_queue",
                        )],
                    ),
                    &[],
                );
            }
        });
    });
}

/// `/serverwars match enter [player]`.
fn match_enter(joiner: u128, joiner_name: String) {
    let (http, backend, server) =
        st(|s| (s.http.clone(), s.cfg.backend.clone(), s.core.server.clone()));
    std::thread::spawn(move || {
        let r = match server {
            Some(sv) => check_in_match(&*http, &backend, &sv.uuid),
            None => Err(ApiErr {
                status: 0,
                code: "NO_SERVER".into(),
                message: "Cached server is null".into(),
            }),
        };
        push_task(move |ctx| match r {
            Ok(true) => {
                let (slug, host) = st(|s| {
                    (
                        s.core
                            .server
                            .as_ref()
                            .map(|x| x.slug.clone())
                            .unwrap_or_default(),
                        s.cfg.mc_host.clone(),
                    )
                });
                if let Some(line) = transfer_line(&slug, &host, &joiner_name) {
                    ctx.console(line);
                }
            }
            Ok(false) => say(
                ctx,
                &Aud::Player(joiner),
                "command.match.join.error.not_in_match",
                &[],
            ),
            Err(e) => {
                log_api("Could not get active matches", &e);
                say(
                    ctx,
                    &Aud::Player(joiner),
                    "command.error.api_exception",
                    &[],
                );
            }
        });
    });
}

fn fetch_game_types_and_server() {
    let (http, backend, secret) =
        st(|s| (s.http.clone(), s.cfg.backend.clone(), s.cfg.secret.clone()));
    std::thread::spawn(move || {
        let base = api::base(&backend);
        let types = http
            .request("GET", &format!("{base}/gameServerTypes"), None)
            .map_err(|e| ApiErr {
                status: 0,
                code: "IO".into(),
                message: e,
            })
            .and_then(|(c, b)| api::check(c, &b))
            .and_then(|b| api::parse_game_types(&b));
        let server = if secret.is_empty() {
            Err(ApiErr {
                status: 0,
                code: "SERVER_SECRET_SECRET_NOT_FOUND".into(),
                message: "no server_secret configured".into(),
            })
        } else {
            http.request("GET", &format!("{base}/servers/secret/{secret}"), None)
                .map_err(|e| ApiErr {
                    status: 0,
                    code: "IO".into(),
                    message: e,
                })
                .and_then(|(c, b)| api::check(c, &b))
                .and_then(|b| api::parse_server(&b))
        };
        push_task(move |_| {
            match types {
                Ok(t) => st(|s| {
                    if s.core.game_types.is_empty() {
                        s.core.game_types = t
                    }
                }),
                Err(e) => log_api("Could not get available game server types", &e),
            }
            match server {
                Ok(sv) => st(|s| {
                    if s.core.server.is_none() {
                        s.core.server = Some(sv)
                    }
                }),
                Err(e) => {
                    log_api("Could not get server", &e);
                    println!(
                        "[serverwars] Cached server is null. Is the secret correctly configured in the plugin's config?"
                    );
                }
            }
        });
    });
}

fn reload(ctx: &mut Ctx) {
    leave_queue(ctx, Aud::Empty);
    let cfg = load_config(ctx);
    let props = load_lang(ctx, &cfg.locale);
    st(|s| {
        s.cfg = cfg;
        s.props = props;
    });
    // Test aid: `game_types_override` / `server_override` in config/hplug/serverwars.json stand in for the two
    // startup API calls (a network failure later does not erase them).
    if let Some(list) = ctx
        .get("game_types_override")
        .and_then(|v| v.as_array().cloned())
    {
        let types: Vec<GameType> = list
            .iter()
            .filter_map(|g| {
                Some(GameType {
                    name: g.get("name")?.as_str()?.to_owned(),
                    material: g
                        .get("material")
                        .and_then(|m| m.as_str())
                        .unwrap_or("STONE")
                        .to_owned(),
                    description: g
                        .get("description")
                        .and_then(|d| d.as_array())
                        .map(|d| {
                            d.iter()
                                .filter_map(|x| x.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default(),
                })
            })
            .collect();
        st(|s| s.core.game_types = types);
    }
    if let Some(sv) = ctx.get("server_override") {
        if let (Some(u), Some(sl)) = (
            sv.get("uuid").and_then(|x| x.as_str()),
            sv.get("slug").and_then(|x| x.as_str()),
        ) {
            st(|s| {
                s.core.server = Some(ServerInfo {
                    uuid: u.to_owned(),
                    slug: sl.to_owned(),
                })
            });
        }
    }
    fetch_game_types_and_server();
}

// ---------------------------------------------------------------------------------------------- commands

fn resolve(ctx: &Ctx, arg: &str) -> Option<(u128, String)> {
    if arg == "@s" {
        return ctx.try_player().map(|p| (p.uuid, p.name.clone()));
    }
    ctx.find_online(arg).map(|p| (p.uuid, p.name))
}

fn unknown(ctx: &mut Ctx) {
    ctx.reply("§cUnknown or incomplete command, see below for error");
}

fn run(ctx: &mut Ctx, args: &Args) -> CmdResult {
    let line = args.rest(0);
    let w: Vec<&str> = line.split_whitespace().collect();
    let sender = ctx.try_player().map(|p| (p.uuid, p.name.clone()));
    let me = sender
        .as_ref()
        .map(|(u, _)| Aud::Player(*u))
        .unwrap_or(Aud::Console);
    let need = |ctx: &Ctx, nodes: &[&str]| nodes.iter().any(|n| allowed(ctx, n));
    match w.as_slice() {
        ["config", "reload"] if allowed(ctx, "serverwars.commands.config.reload") => {
            reload(ctx);
            ctx.reply("§7Config reloaded.");
        }
        ["lobby"]
            if need(
                ctx,
                &[
                    "serverwars.commands.lobby",
                    "serverwars.commands.lobby.create",
                    "serverwars.commands.lobby.set.access",
                    "serverwars.commands.lobby.invite",
                    "serverwars.commands.lobby.uninvite",
                    "serverwars.commands.lobby.join",
                    "serverwars.commands.lobby.leave",
                    "serverwars.commands.lobby.kick",
                    "serverwars.commands.lobby.delete",
                ],
            ) =>
        {
            let Some((u, _)) = sender else {
                return Ok(say(ctx, &me, "command.lobby.error.not_a_player", &[]));
            };
            if !allowed(ctx, "serverwars.commands.lobby.menu") {
                return Ok(say(ctx, &me, "command.error.no_permission", &[]));
            }
            if st(|s| s.core.lobby.is_some()) {
                open_menu_later(ctx, u, MenuKind::Lobby);
            } else {
                if !allowed(ctx, "serverwars.commands.lobby.create") {
                    return Ok(say(ctx, &me, "command.error.no_lobby", &[]));
                }
                open_menu_later(ctx, u, MenuKind::Access { creating: true });
            }
            play(ctx, &me, "entity.ender_eye.death", 1.5, 1.2, 0);
        }
        ["lobby", "create", access, game] if allowed(ctx, "serverwars.commands.lobby.create") => {
            let Some(a) = Access::from_value(access) else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.lobby.error.invalid_access_type",
                    &[(*access).to_owned()],
                ));
            };
            let Some(g) = st(|s| s.core.game_type(game).cloned()) else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.lobby.error.invalid_game_type",
                    &[(*game).to_owned()],
                ));
            };
            op_create(ctx, &me, sender, a, g);
        }
        ["lobby", "set", "access", access]
            if allowed(ctx, "serverwars.commands.lobby.set.access") =>
        {
            let Some(a) = Access::from_value(access) else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.lobby.error.invalid_access_type",
                    &[(*access).to_owned()],
                ));
            };
            op_set_access(ctx, &me, a);
        }
        ["lobby", "set", "game", game] if allowed(ctx, "serverwars.commands.lobby.set.game") => {
            let Some(g) = st(|s| s.core.game_type(game).cloned()) else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.lobby.error.invalid_game_type",
                    &[(*game).to_owned()],
                ));
            };
            op_set_game(ctx, &me, g);
        }
        ["lobby", "invite", "accept"] => {
            let Some((u, n)) = sender else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.lobby.invite.accept.self.error.not_a_player",
                    &[],
                ));
            };
            match st(|s| s.core.accept(u, &n)) {
                Ok(l) => {
                    lobby_sound(ctx, "join");
                    say(ctx, &me, "command.lobby.invite.accept.success", &[]);
                    let c = counts(&l);
                    say(
                        ctx,
                        &Aud::LobbyExcept(u),
                        "command.lobby.invite.accept.success.notify_lobby",
                        &[n, c[0].clone(), c[1].clone()],
                    );
                    lobby_changed(ctx);
                }
                Err(f) => fail_to(ctx, &me, &f),
            }
        }
        ["lobby", "invite", "decline"] => {
            let Some((u, n)) = sender else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.lobby.invite.decline.self.error.not_a_player",
                    &[],
                ));
            };
            match st(|s| s.core.decline(u)) {
                Ok(_) => {
                    say(ctx, &me, "command.lobby.invite.decline.success", &[]);
                    say(
                        ctx,
                        &Aud::Lobby,
                        "command.lobby.invite.decline.success.notify_lobby",
                        &[n],
                    );
                    lobby_changed(ctx);
                }
                Err(f) => fail_to(ctx, &me, &f),
            }
        }
        ["lobby", "invite", who] if allowed(ctx, "serverwars.commands.lobby.invite") => {
            let Some((u, n)) = sender else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.lobby.invite.error.inviter_not_a_player",
                    &[],
                ));
            };
            let Some((iu, iname)) = resolve(ctx, who) else {
                return Err("No player was found".into());
            };
            match st(|s| s.core.invite(u, iu, &iname)) {
                Ok(_) => {
                    lobby_sound(ctx, "invite");
                    say(ctx, &me, "command.lobby.invite.success", &[iname.clone()]);
                    say(
                        ctx,
                        &Aud::Lobby,
                        "command.lobby.invite.success.notify_lobby",
                        &[iname, n.clone()],
                    );
                    say(
                        ctx,
                        &Aud::Player(iu),
                        "command.lobby.invite.success.invitee_receive",
                        &[n],
                    );
                    lobby_changed(ctx);
                }
                Err(f) => fail_to(ctx, &me, &f),
            }
        }
        ["lobby", "uninvite", who] if allowed(ctx, "serverwars.commands.lobby.uninvite") => {
            let Some((_, n)) = sender else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.lobby.uninvite.error.uninviter_not_a_player",
                    &[],
                ));
            };
            let Some((iu, iname)) = resolve(ctx, who) else {
                return Err("No player was found".into());
            };
            match st(|s| s.core.uninvite(iu, &iname)) {
                Ok(_) => {
                    lobby_sound(ctx, "revoke");
                    say(
                        ctx,
                        &Aud::Lobby,
                        "command.lobby.uninvite.success.notify_lobby",
                        &[iname.clone(), n.clone()],
                    );
                    say(ctx, &me, "command.lobby.uninvite.success", &[iname]);
                    say(
                        ctx,
                        &Aud::Player(iu),
                        "command.lobby.uninvite.success.uninvitee_receive",
                        &[n],
                    );
                    lobby_changed(ctx);
                }
                Err(f) => fail_to(ctx, &me, &f),
            }
        }
        ["lobby", "join"] if allowed(ctx, "serverwars.commands.lobby.join") => {
            let Some((u, n)) = sender else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.lobby.join.self.error.not_a_player",
                    &[],
                ));
            };
            op_join(ctx, &me, u, &n);
        }
        ["lobby", "join", who] if allowed(ctx, "serverwars.commands.lobby.join") => {
            let Some((u, n)) = resolve(ctx, who) else {
                return Err("No player was found".into());
            };
            op_join(ctx, &me, u, &n);
        }
        ["lobby", "leave"] if allowed(ctx, "serverwars.commands.lobby.leave") => {
            let Some((u, n)) = sender else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.lobby.leave.self.error.not_a_player",
                    &[],
                ));
            };
            match st(|s| s.core.leave(u)) {
                Ok(l) => {
                    lobby_sound(ctx, "leave");
                    say(ctx, &me, "command.lobby.leave.success", &[]);
                    let c = counts(&l);
                    say(
                        ctx,
                        &Aud::Lobby,
                        "command.lobby.leave.success.notify_lobby",
                        &[n, c[0].clone(), c[1].clone()],
                    );
                    lobby_changed(ctx);
                }
                Err(f) => fail_to(ctx, &me, &f),
            }
        }
        ["lobby", "kick", who] if allowed(ctx, "serverwars.commands.lobby.kick") => {
            let Some((u, n)) = resolve(ctx, who) else {
                return Err("No player was found".into());
            };
            op_kick(ctx, &me, u, &n);
        }
        ["lobby", "delete"] if allowed(ctx, "serverwars.commands.lobby.delete") => {
            op_delete(ctx, &me, false);
        }
        ["lobby", "delete", "confirm"] if allowed(ctx, "serverwars.commands.lobby.delete") => {
            op_delete(ctx, &me, true);
        }
        ["queue", "enter"] if allowed(ctx, "serverwars.commands.queue.enter") => {
            enter_queue(ctx, me, false)
        }
        ["queue", "leave"] if allowed(ctx, "serverwars.commands.queue.leave") => {
            leave_queue(ctx, me)
        }
        ["match", "enter"] if allowed(ctx, "serverwars.commands.match.enter") => {
            let Some((u, n)) = sender else {
                return Ok(say(
                    ctx,
                    &me,
                    "command.match.join.self.error.not_a_player",
                    &[],
                ));
            };
            match_enter(u, n);
        }
        ["match", "enter", who] if allowed(ctx, "serverwars.commands.match.enter") => {
            let Some((u, n)) = resolve(ctx, who) else {
                return Err("No player was found".into());
            };
            match_enter(u, n);
        }
        ["tournament", "ready"] if allowed(ctx, "serverwars.commands.tournament.ready") => {
            enter_queue(ctx, me, true)
        }
        ["tournament", "unready"] if allowed(ctx, "serverwars.commands.tournament.unready") => {
            leave_queue(ctx, me)
        }
        _ => unknown(ctx),
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------- plugin

fn tick(ctx: &mut Ctx) {
    if !st(|s| std::mem::replace(&mut s.loaded, true)) {
        reload(ctx);
    }
    let tasks: Vec<Task> = st(|s| std::mem::take(&mut s.tasks));
    for t in tasks {
        t(ctx);
    }
    let now = ctx.tick();
    if now % 40 == 0 && st(|s| s.status_on && s.core.lobby.is_some()) {
        if let Some(l) = st(|s| s.core.lobby.clone()) {
            bar(
                ctx,
                &Aud::Lobby,
                "lobby.status.action_bar",
                &[
                    capitalize(&l.game.name),
                    l.participants.len().to_string(),
                    MAX_LOBBY_SIZE.to_string(),
                ],
            );
        }
    }
    if now % 20 == 0 {
        if let Some((key, start)) = st(|s| s.timer.clone()) {
            let secs = hplug::now_ms().saturating_sub(start) / 1000;
            let args: Vec<String> = if key.contains("time_in_queue") {
                vec![format_time(secs)]
            } else {
                vec![]
            };
            bar(ctx, &Aud::Lobby, &key, &args);
        }
    }
}

pub fn plugin() -> Plugin {
    Plugin::new("serverwars")
        .command("serverwars [args:text]", 0, run)
        .alias("sw")
        .every(1, tick)
        .on_join(|ctx| {
            let Some(u) = ctx.player_uuid() else { return };
            ctx.run_later(1, move |c| {
                if st(|s| {
                    s.core
                        .lobby
                        .as_ref()
                        .is_some_and(|l| l.access == Access::Open)
                }) {
                    say(
                        c,
                        &Aud::Player(u),
                        "command.lobby.create.success.open_announcement",
                        &[],
                    );
                }
                let (http, backend, server) =
                    st(|s| (s.http.clone(), s.cfg.backend.clone(), s.core.server.clone()));
                if let Some(sv) = server {
                    std::thread::spawn(move || {
                        if let Ok(true) = check_in_match(&*http, &backend, &sv.uuid) {
                            push_task(move |c| say(c, &Aud::Player(u), "match_active", &[]));
                        }
                    });
                }
            });
        })
        .on_quit(|ctx| {
            let Some(u) = ctx.player_uuid() else { return };
            st(|s| {
                s.menus.remove(&u);
                s.menu_cd.remove(&u);
            });
            let name = ctx.try_player().map(|p| p.name.clone()).unwrap_or_default();
            if let Ok(l) = st(|s| s.core.leave(u)) {
                let c = counts(&l);
                let t = msg(
                    "command.lobby.leave.success.notify_lobby",
                    &[name, c[0].clone(), c[1].clone()],
                );
                for v in uuids_of(&Aud::Lobby) {
                    ctx.host.tell(v, t.clone());
                }
                push_task(lobby_changed);
            }
        })
        .on_menu_click(|ctx, window, slot, _button, _mode| menu_click(ctx, window, slot))
        .on_menu_close(|ctx, window| {
            if let Some(u) = ctx.player_uuid() {
                st(|s| {
                    if s.menus.get(&u).is_some_and(|(w, _)| *w == window) {
                        s.menus.remove(&u);
                    }
                });
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translate_prefixes_formats_and_falls_back_to_the_key() {
        let props = parse_props(EN_US);
        let c = translate(&props, "command.lobby.join.error.lobby_full", &[]);
        assert_eq!(mm::plain(&c), "[Serverwars] The Serverwar lobby is full.");
        let c = translate(
            &props,
            "command.lobby.join.success.notify_lobby",
            &["Anna".into(), "2".into(), "10".into()],
        );
        assert_eq!(
            mm::plain(&c),
            "Serverwars Anna has joined the Serverwar 2/10."
        );
        // a key the language file lacks shows as itself (Properties.getProperty(key, key)); "error" keys get the prefix
        let c = translate(&props, "command.lobby.error.not_a_player", &[]);
        assert_eq!(
            mm::plain(&c),
            "[Serverwars] command.lobby.error.not_a_player"
        );
        let c = translate(&props, "queue.time_in_queue.action_bar", &["01:05".into()]);
        assert_eq!(mm::plain(&c), "Time in queue: 01:05");
    }

    #[test]
    fn invite_message_keeps_its_clickable_buttons_after_message_format() {
        let props = parse_props(EN_US);
        let c = translate(
            &props,
            "command.lobby.invite.success.invitee_receive",
            &["Anna".into()],
        );
        let s = c.to_string();
        assert!(
            s.contains("/serverwars lobby invite accept")
                && s.contains("/serverwars lobby invite decline"),
            "{s}"
        );
        assert!(mm::plain(&c).contains("Anna invited you to join the Serverwars lobby"));
    }

    #[test]
    fn every_language_key_the_code_uses_exists() {
        let props = parse_props(EN_US);
        for key in [
            "command.error.no_lobby",
            "command.error.no_permission",
            "command.error.api_exception",
            "command.error.preparing_match",
            "command.lobby.create.success",
            "command.lobby.set.access_type.success",
            "command.lobby.set.game_type.success",
            "command.lobby.join.success",
            "command.lobby.leave.success",
            "command.lobby.kick.success.notify_kickee",
            "command.lobby.invite.success",
            "command.lobby.uninvite.success",
            "command.lobby.delete.success.notify_lobby",
            "command.queue.entering",
            "command.queue.leaving",
            "command.queue.enter.success.notify_lobby",
            "command.queue.leave.success.notify_lobby",
            "command.tournament.readying",
            "command.tournament.ready.success",
            "queue.success.match_found",
            "queue.success.match_ready",
            "queue.match_found.action_bar",
            "queue.tournament_waiting.action_bar",
            "match_active",
            "lobby.status.action_bar",
            "command.match.join.error.not_in_match",
            "command.lobby.delete.error.warning",
        ] {
            assert!(props.contains_key(key), "missing {key}");
        }
    }

    #[test]
    fn permission_chain_follows_plugin_yml_children() {
        let c = chain("serverwars.commands.lobby.set.access");
        assert_eq!(
            c,
            [
                "serverwars.commands.lobby.set.access",
                "serverwars.commands.lobby.set",
                "serverwars.commands.lobby",
                "serverwars.commands"
            ]
        );
        assert_eq!(
            chain("serverwars.commands.match.enter"),
            ["serverwars.commands.match.enter", "serverwars.commands"]
        );
    }

    #[test]
    fn menu_items_parse_as_real_items() {
        assert!(
            snbt_item(
                "iron_sword",
                "<yellow>pvp",
                &["<white>Compete".into()],
                None
            )
            .is_some()
        );
        assert!(snbt_item("player_head", "<yellow>Anna", &[], Some("Anna")).is_some());
        assert!(filler().is_some());
        let l = access_layout();
        assert_eq!(l.len(), 27);
        assert_eq!(l[11].1, Action::PickAccess(Access::Open));
        assert_eq!(l[15].1, Action::PickAccess(Access::InviteOnly));
    }
}
