use crate::regions::*;
use hplug::{Action, Args, Ctx, Plugin, json};
use hplug_plugin_worldedit::geometry::{Pos, Region};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
static LOAD_FAILED: AtomicBool = AtomicBool::new(true);
static STORE: OnceLock<Mutex<Option<Store>>> = OnceLock::new();
fn state() -> std::sync::MutexGuard<'static, Option<Store>> {
    STORE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
#[derive(Clone)]
struct Cached {
    subject: Subject,
    dimension: String,
    pos: [f64; 3],
    last_heal: Option<Instant>,
    last_feed: Option<Instant>,
    original_mode: Option<i32>,
}
static CORRECTIONS: OnceLock<Mutex<HashMap<u128, (String, [f64; 3], Instant)>>> = OnceLock::new();
fn corrections() -> std::sync::MutexGuard<'static, HashMap<u128, (String, [f64; 3], Instant)>> {
    CORRECTIONS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
static PLAYERS: OnceLock<Mutex<HashMap<u128, Cached>>> = OnceLock::new();
fn players() -> std::sync::MutexGuard<'static, HashMap<u128, Cached>> {
    PLAYERS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
fn base(ctx: &Ctx) -> Result<PathBuf, String> {
    Ok(ctx.host.config_dir()?.join("hplug/worldguard"))
}
fn init(ctx: &Ctx) -> Result<(), String> {
    if state().is_some() {
        return Ok(());
    }
    LOAD_FAILED.store(true, Ordering::Relaxed);
    let path = base(ctx)?.join("regions.json");
    let store = if path.exists() {
        serde_json::from_slice::<Store>(&std::fs::read(&path).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Invalid WorldGuard storage: {e}"))?
    } else {
        Store::default()
    };
    for w in store.worlds.values() {
        w.validate()?;
    }
    *state() = Some(store);
    LOAD_FAILED.store(false, Ordering::Relaxed);
    Ok(())
}
fn reload(ctx: &Ctx) -> Result<(), String> {
    let old = state().clone();
    *state() = None;
    if let Err(e) = init(ctx) {
        LOAD_FAILED.store(old.is_none(), Ordering::Relaxed);
        *state() = old;
        return Err(e);
    }
    Ok(())
}
fn save(ctx: &Ctx) -> Result<(), String> {
    init(ctx)?;
    let path = base(ctx)?.join("regions.json");
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(state().as_ref().unwrap()).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)
        .and_then(|_| std::fs::rename(tmp, path))
        .map_err(|e| e.to_string())
}
fn settings(ctx: &Ctx) -> serde_yaml::Value {
    // called per player per tick: re-parse only when config.yml's (mtime, len) changed
    static CACHE: std::sync::Mutex<
        Option<(
            std::path::PathBuf,
            std::time::SystemTime,
            u64,
            serde_yaml::Value,
        )>,
    > = std::sync::Mutex::new(None);
    let Some(path) = base(ctx).ok().map(|p| p.join("config.yml")) else {
        return Default::default();
    };
    let key = std::fs::metadata(&path)
        .ok()
        .and_then(|m| Some((m.modified().ok()?, m.len())));
    if let Some((m, l)) = key
        && let Some((p, cm, cl, v)) = &*CACHE.lock().unwrap_or_else(|e| e.into_inner())
        && *p == path
        && *cm == m
        && *cl == l
    {
        return v.clone();
    }
    let v: serde_yaml::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_yaml::from_str(&s).ok())
        .unwrap_or_default();
    if let Some((m, l)) = key {
        *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((path, m, l, v.clone()));
    }
    v
}
fn subject(ctx: &Ctx, uuid: u128, name: &str, dim: &str) -> Subject {
    // Inside a player's own hook or command the engine's player list is out of reach (empty), so the acting
    // player's record comes from the context; without this an op had no region bypass there.
    let permission = ctx
        .try_player()
        .filter(|p| p.uuid == uuid)
        .map(|p| p.permission)
        .or_else(|| {
            ctx.online()
                .into_iter()
                .find(|p| p.uuid == uuid)
                .map(|p| p.permission)
        });
    subject_with(ctx, uuid, name, dim, permission)
}
/// `permission` = the player's op level when known. The per-tick loop already holds the player list and passes it,
/// instead of cloning the whole list from the host once per player (O(players^2)).
fn subject_with(ctx: &Ctx, uuid: u128, name: &str, dim: &str, permission: Option<u8>) -> Subject {
    subject_from(
        &settings(ctx),
        &hplug::read_permissions(ctx.host),
        uuid,
        name,
        dim,
        permission,
    )
}
/// [`subject_with`] from config and permissions already read: each read is several filesystem calls, too many to
/// make per player per tick.
fn subject_from(
    config: &serde_yaml::Value,
    perms: &json::Value,
    uuid: u128,
    name: &str,
    dim: &str,
    permission: Option<u8>,
) -> Subject {
    let op_bypass =
        config["op-permissions"].as_bool().unwrap_or(true) && permission.is_some_and(|p| p >= 2);
    let world_name = match dim {
        "minecraft:overworld" => "world",
        "minecraft:the_nether" => "world_nether",
        "minecraft:the_end" => "world_the_end",
        _ => dim.strip_prefix("worlds:").unwrap_or(dim),
    };
    let bypass = op_bypass
        || hplug::permission_matches(
            perms,
            uuid,
            name,
            &format!("worldguard.region.bypass.{world_name}"),
        )
        || hplug::permission_matches(
            perms,
            uuid,
            name,
            &format!("worldguard.region.bypass.{dim}"),
        );
    let groups = hplug::player_groups(perms, uuid, name);
    Subject {
        uuid: format!("{uuid:032x}"),
        name: name.into(),
        groups,
        bypass,
    }
}
fn current_world(ctx: &Ctx, dim: &str) -> World {
    if init(ctx).is_err() {
        let mut w = World::default();
        w.regions.insert(
            "__global__".into(),
            ProtectedRegion {
                id: "__global__".into(),
                shape: Region::Global,
                priority: 0,
                parent: None,
                members: Domain::default(),
                owners: Domain::default(),
                flags: STATE_FLAGS
                    .split_whitespace()
                    .map(|n| (n.into(), json::json!("deny")))
                    .collect(),
            },
        );
        return w;
    }
    hplug_plugin_claims::spawn_members(ctx);
    let mut w = state()
        .as_ref()
        .and_then(|s| s.world(dim))
        .cloned()
        .unwrap_or_default();
    if let Some((d, x1, z1, x2, z2)) = hplug_plugin_claims::spawn_box()
        && d == dim
    {
        let r = w
            .regions
            .entry("spawn".into())
            .or_insert_with(|| ProtectedRegion {
                id: "spawn".into(),
                shape: Region::cuboid([x1, -64, z1], [x2, 319, z2]),
                priority: 0,
                parent: None,
                members: Domain::default(),
                owners: Domain::default(),
                flags: BTreeMap::from([(
                    "deny-message".into(),
                    json::json!("Only members can build at spawn."),
                )]),
            });
        let shared = hplug_plugin_claims::spawn_members(ctx);
        // claims mirrors owners for SpawnStone, without promoting them to members.
        r.members.uuids.retain(|u| shared.contains(u));
        for u in shared {
            if !r.owners.uuids.contains(&u) {
                r.members.uuids.insert(u);
            }
        }
    }
    w
}
fn build_check(ctx: &Ctx, uuid: u128, name: &str, dim: &str, p: Pos, action: &str) -> bool {
    let s = players()
        .get(&uuid)
        .map(|p| p.subject.clone())
        .unwrap_or_else(|| subject(ctx, uuid, name, dim));
    current_world(ctx, dim).allowed(
        p,
        &s,
        match action {
            "break" => "block-break",
            "damage" => "damage-animals",
            _ => "block-place",
        },
    )
}
fn denied(ctx: &mut Ctx, p: Pos, flag: &str) -> bool {
    let Some(player) = ctx.try_player().cloned() else {
        return false;
    };
    let w = current_world(ctx, &player.dimension);
    let s = subject(ctx, player.uuid, &player.name, &player.dimension);
    if w.allowed(p, &s, flag) {
        return false;
    }
    ctx.tell(player.uuid, w.denied_message(p, &s));
    true
}
fn entity_position(ctx: &mut Ctx, entity: i32) -> Option<Pos> {
    let dimension = ctx.try_player()?.dimension.clone();
    ctx.host
        .level_entities(&dimension)
        .into_iter()
        .find(|(id, _, _)| *id == entity as u32)
        .map(|(_, _, p)| p.map(|v| v.floor() as i32))
}
fn perm(ctx: &Ctx, node: &str) -> Result<(), String> {
    let Some(p) = ctx.try_player() else {
        return Ok(());
    };
    if ctx.has_perm(p.uuid, &p.name, node) {
        Ok(())
    } else {
        Err(format!("Missing permission: {node}"))
    }
}
fn region_perm(
    ctx: &Ctx,
    world: &World,
    region: &ProtectedRegion,
    action: &str,
) -> Result<(), String> {
    let Some(p) = ctx.try_player() else {
        return Ok(());
    };
    let subject = subject(ctx, p.uuid, &p.name, &p.dimension);
    let (member, owner) = world.association(region, &subject);
    let nodes = permission_nodes(action, &region.id, member, owner);
    if nodes.iter().any(|node| ctx.has_perm(p.uuid, &p.name, node)) {
        Ok(())
    } else {
        Err(format!("Missing permission: {}", nodes.join(" or ")))
    }
}
fn target(ctx: &Ctx, s: &str) -> Result<String, String> {
    if let Some(g) = s.strip_prefix("g:") {
        if g.is_empty() {
            return Err("Group name required".into());
        }
        return Ok(s.into());
    }
    if let Some(u) = hplug::parse_uuid(s) {
        return Ok(format!("{u:032x}"));
    }
    ctx.find_online(s)
        .map(|p| format!("{:032x}", p.uuid))
        .or_else(|| ctx.uuid_for_name(s).map(|p| format!("{:032x}", p.0)))
        .ok_or_else(|| format!("Unknown player {s}"))
}
fn sync_spawn(ctx: &mut Ctx, dim: &str) -> Result<(), String> {
    let r = state()
        .as_ref()
        .and_then(|s| s.world(dim))
        .and_then(|w| w.regions.get("spawn"))
        .cloned();
    if let Some(r) = r {
        let (lo, hi) = r.shape.bounds();
        let mut members = r
            .members
            .uuids
            .iter()
            .chain(r.owners.uuids.iter())
            .cloned()
            .collect::<Vec<_>>();
        for name in r.members.players.iter().chain(r.owners.players.iter()) {
            if let Ok(id) = target(ctx, name) {
                members.push(id);
            }
        }
        hplug_plugin_claims::sync_spawn(ctx, dim, lo, hi, members);
    }
    Ok(())
}
/// Import every child world directory, transactionally: malformed files do not replace existing state.
fn import(ctx: &mut Ctx) -> Result<usize, String> {
    let root = base(ctx)?.join("import");
    let imported;
    let count;
    if !root.exists() {
        return Err(format!("No import directory: {}", root.display()));
    }
    imported = import_directory(&root)?;
    count = imported.worlds.values().map(|w| w.regions.len()).sum();
    let old = state().clone();
    *state() = Some(imported);
    if let Err(e) = save(ctx) {
        *state() = old;
        return Err(e);
    }
    let dims: Vec<_> = state().as_ref().unwrap().worlds.keys().cloned().collect();
    for dim in dims {
        sync_spawn(ctx, &dim)?;
    }
    Ok(count)
}
fn parse_args(ctx: &Ctx, args: &Args) -> Result<(String, Vec<String>), String> {
    let mut dim = ctx
        .try_player()
        .map(|p| p.dimension.clone())
        .unwrap_or_else(|| "minecraft:overworld".into());
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args.get(i).unwrap() == "-w" {
            dim = dimension(args.get(i + 1).ok_or("-w needs a world")?);
            i += 2;
        } else {
            out.push(args.get(i).unwrap().clone());
            i += 1;
        }
    }
    Ok((dim, out))
}
const STATE_FLAGS: &str = "passthrough build block-break block-place use interact damage-animals pvp sleep respawn-anchors potion-splash item-frame-rotation firework-damage use-anvil use-dripleaf wind-charge-burst pistons tnt chest-access ride vehicle-place vehicle-destroy lighter block-trampling fire-spread lava-fire lava-flow water-flow item-drop item-pickup exp-drops xp-drops mob-damage mob-spawning creeper-explosion enderdragon-block-damage ghast-fireball other-explosion breeze-charge-explosion wither-damage enderman-grief snowman-trails ravager-grief entity-painting-destroy entity-item-frame-destroy entity-armor-stand-destroy entity-glow-item-frame-destroy lightning copper-golem-waxed-frozen copper-golem-oxidization leaf-decay grass-growth mycelium-spread vine-growth rock-growth sculk-growth crop-growth soil-dry coral-fade copper-fade moisture-change lava-harden snow-fall snow-melt ice-form ice-melt frosted-ice-form frosted-ice-melt mushroom-growth send-chat receive-chat invincible fall-damage natural-health-regen natural-hunger-drain health-regen hunger-drain entry exit exit-via-teleport enderpearl chorus-fruit-teleport";
const VALUE_FLAGS: &str = "deny-message entry-deny-message exit-deny-message greeting farewell greeting-title farewell-title teleport spawn teleport-message notify-enter notify-leave game-mode time-lock weather-lock allowed-cmds blocked-cmds deny-spawn heal-delay heal-amount heal-min-health heal-max-health feed-delay feed-amount feed-min-hunger feed-max-hunger exit-override nonplayer-protection-domains";
fn flag_value(name: &str, s: &str, ctx: &Ctx) -> Result<json::Value, String> {
    if STATE_FLAGS.split_whitespace().any(|n| n == name) {
        return match s.to_lowercase().as_str() {
            "allow" | "deny" => Ok(json::Value::String(s.to_lowercase())),
            _ => Err("State flags accept allow, deny, or none (unset)".into()),
        };
    }
    if !VALUE_FLAGS.split_whitespace().any(|n| n == name) {
        return Err(format!("Unknown flag: {name}"));
    }
    if [
        "heal-delay",
        "heal-amount",
        "feed-delay",
        "feed-amount",
        "feed-min-hunger",
        "feed-max-hunger",
    ]
    .contains(&name)
    {
        let n = s
            .parse::<i32>()
            .map_err(|_| "Integer flag value required")?;
        if name.ends_with("delay") && n < 0 {
            return Err("Delay must be nonnegative".into());
        }
        return Ok(json::json!(n));
    }
    if ["heal-min-health", "heal-max-health"].contains(&name) {
        let n = s.parse::<f64>().map_err(|_| "Numeric health required")?;
        if !n.is_finite() {
            return Err("Finite health required".into());
        }
        return Ok(json::json!(n));
    }
    if ["notify-enter", "notify-leave", "exit-override"].contains(&name) {
        return match s.to_ascii_lowercase().as_str() {
            "true" => Ok(json::json!(true)),
            "false" => Ok(json::json!(false)),
            _ => Err("Boolean flag value required".into()),
        };
    }
    if matches!(name, "teleport" | "spawn") && s == "here" {
        let p = ctx.try_player().ok_or("Player required for here")?;
        return Ok(
            json::json!({"world":p.dimension,"x":p.position[0],"y":p.position[1],"z":p.position[2],"yaw":p.yaw,"pitch":p.pitch}),
        );
    }
    if s.starts_with(['[', '{']) {
        serde_json::from_str(s).map_err(|e| e.to_string())
    } else if matches!(name, "allowed-cmds" | "blocked-cmds" | "deny-spawn") {
        Ok(json::json!(s.split(',').map(str::trim).collect::<Vec<_>>()))
    } else {
        Ok(json::Value::String(s.into()))
    }
}
pub fn command(ctx: &mut Ctx, args: &Args) -> Result<(), String> {
    init(ctx)?;
    let (dim, a) = parse_args(ctx, args)?;
    let sub = a
        .first()
        .map(|s| s.to_lowercase())
        .unwrap_or_else(|| "help".into());
    let sub = match sub.as_str() {
        "def" => "define",
        "del" | "delete" | "rem" => "remove",
        "i" => "info",
        "tp" => "teleport",
        "priority" => "setpriority",
        "am" | "addmem" => "addmember",
        "rmm" | "removemem" | "remmember" => "removemember",
        s => s,
    };
    if sub == "help" {
        ctx.reply("/rg define|redefine|remove|list|info|select|flag|addmember|removemember|addowner|removeowner|setpriority|setparent|teleport|move|load|save|import [-w world]");
        return Ok(());
    }
    if matches!(sub, "define" | "list" | "load" | "save" | "import") {
        perm(ctx, &format!("worldguard.region.{sub}"))?;
    }
    if sub == "import" {
        let count = import(ctx)?;
        ctx.reply(format!("Imported {count} WorldGuard regions."));
        return Ok(());
    }
    if sub == "load" {
        reload(ctx)?;
        sync_spawn(ctx, &dim)?;
        ctx.reply("Regions loaded.");
        return Ok(());
    }
    if sub == "save" {
        save(ctx)?;
        ctx.reply("Regions saved.");
        return Ok(());
    }
    let w = current_world(ctx, &dim);
    if sub == "list" {
        ctx.reply(format!(
            "Regions in {dim}: {}",
            w.regions.keys().cloned().collect::<Vec<_>>().join(", ")
        ));
        return Ok(());
    }
    let id = a
        .get(1)
        .map(|s| s.to_lowercase())
        .ok_or("Region ID required")?;
    if !valid_id(&id) {
        return Err("Invalid region ID".into());
    }
    if sub == "define" || sub == "redefine" {
        if sub == "define" && w.regions.contains_key(&id) {
            return Err("Region already exists; use redefine".into());
        }
        if sub == "redefine" && !w.regions.contains_key(&id) {
            return Err(format!("Could not find a region by that ID: {id}"));
        }
        if sub == "redefine" {
            region_perm(ctx, &w, w.regions.get(&id).unwrap(), "redefine")?;
        }
        let shape = if id == "__global__" {
            Region::Global
        } else {
            let uuid = ctx.player_uuid().ok_or("Player selection required")?;
            let (d, r) =
                hplug_plugin_worldedit::selection(uuid).ok_or("Select a WorldEdit region first")?;
            if d != dim {
                return Err("Selection belongs to another world".into());
            }
            if !matches!(r, Region::Cuboid { .. } | Region::Polygon { .. }) {
                return Err("WorldGuard supports cuboid and polygon selections".into());
            }
            r
        };
        let mut r = w.regions.get(&id).cloned().unwrap_or(ProtectedRegion {
            id: id.clone(),
            shape: shape.clone(),
            priority: 0,
            parent: None,
            members: Domain::default(),
            owners: Domain::default(),
            flags: BTreeMap::new(),
        });
        r.shape = shape;
        for owner in a.iter().skip(2) {
            r.owners.add(&target(ctx, owner)?);
        }
        state()
            .as_mut()
            .unwrap()
            .world_mut(&dim)
            .regions
            .insert(id.clone(), r);
        save(ctx)?;
        if id == "spawn" {
            sync_spawn(ctx, &dim)?;
        }
        ctx.reply(format!(
            "Region '{id}' {}.",
            if sub == "define" {
                "defined"
            } else {
                "redefined"
            }
        ));
        return Ok(());
    }
    let mut r = w
        .regions
        .get(&id)
        .cloned()
        .ok_or_else(|| format!("Could not find a region by that ID: {id}"))?;
    region_perm(
        ctx,
        &w,
        &r,
        if sub == "flag" { "flag.regions" } else { sub },
    )?;
    match sub {
        "info" => {
            ctx.reply(format!("Region '{id}' in {dim}: {:?}; priority {}; parent {:?}; owners {:?}; members {:?}; flags {}",r.shape,r.priority,r.parent,r.owners,r.members,json::to_string(&r.flags).unwrap()));
            return Ok(());
        }
        "select" => {
            if matches!(r.shape, Region::Global) {
                return Err("Global region has no selection".into());
            }
            hplug_plugin_worldedit::set_selection(
                ctx.player_uuid().ok_or("Player required")?,
                &dim,
                r.shape,
            );
            ctx.reply(format!("Region '{id}' selected."));
            return Ok(());
        }
        "remove" => {
            let children: Vec<_> = w
                .regions
                .values()
                .filter(|r| r.parent.as_deref() == Some(&id))
                .map(|r| r.id.clone())
                .collect();
            if !children.is_empty() && !a.iter().any(|s| s == "-f") {
                return Err(format!(
                    "Region has children: {}; use -f to clear their parent",
                    children.join(", ")
                ));
            }
            let mut state = state();
            let world = state.as_mut().unwrap().world_mut(&dim);
            world.regions.remove(&id);
            for child in children {
                world.regions.get_mut(&child).unwrap().parent = None;
            }
            drop(state);
            if id == "spawn" {
                hplug_plugin_claims::clear_spawn(ctx);
            }
            save(ctx)?;
            ctx.reply(format!("Region '{id}' removed."));
            return Ok(());
        }
        "setpriority" | "priority" => {
            r.priority = a
                .get(2)
                .ok_or("Priority required")?
                .parse()
                .map_err(|_| "Invalid priority")?
        }
        "setparent" => {
            let parent = a.get(2).filter(|s| s.as_str() != "none").cloned();
            if parent.as_ref().is_some_and(|s| !w.regions.contains_key(s)) {
                return Err("Parent region not found".into());
            }
            if let Some(parent) = parent.as_ref().and_then(|id| w.regions.get(id)) {
                region_perm(ctx, &w, parent, "setparent")?;
            }
            r.parent = parent;
            let mut test = w.clone();
            test.regions.insert(id.clone(), r.clone());
            test.validate()?;
        }
        "addmember" | "removemember" | "addowner" | "removeowner" => {
            if a.len() < 3 {
                return Err("Player, UUID or g:group required".into());
            }
            let targets = a
                .iter()
                .skip(2)
                .map(|name| target(ctx, name).map(|who| (name, who)))
                .collect::<Result<Vec<_>, _>>()?;
            let mut names = Vec::new();
            for (name, who) in targets {
                let domain = if sub.ends_with("owner") {
                    &mut r.owners
                } else {
                    &mut r.members
                };
                let add = sub.starts_with("add");
                if add {
                    domain.add(&who);
                } else {
                    domain.remove(&who);
                    domain.remove(name);
                }
                names.push(name.clone());
            }
            state()
                .as_mut()
                .unwrap()
                .world_mut(&dim)
                .regions
                .insert(id.clone(), r);
            save(ctx)?;
            if id == "spawn" {
                sync_spawn(ctx, &dim)?;
            }
            let add = sub.starts_with("add");
            ctx.reply(format!(
                "{} player {} {} region '{id}'.",
                if add { "Added" } else { "Removed" },
                names.join(", "),
                if add { "to" } else { "from" }
            ));
            return Ok(());
        }
        "flag" => {
            let name = a.get(2).ok_or("Flag name required")?.to_lowercase();
            let mut values = Vec::new();
            let mut group = None;
            let mut it = a.iter().skip(3);
            while let Some(s) = it.next() {
                if s == "-g" {
                    group = Some(
                        it.next()
                            .ok_or("Flag group required")?
                            .to_lowercase()
                            .replace('-', "_"),
                    );
                } else {
                    values.push(s.clone());
                }
            }
            if let Some(g) = group {
                let normalized = match g.as_str() {
                    "all" | "everyone" => "ALL",
                    "members" => "MEMBERS",
                    "owners" => "OWNERS",
                    "nonmembers" | "non_members" => "NON_MEMBERS",
                    "nonowners" | "non_owners" => "NON_OWNERS",
                    _ => return Err("Invalid flag group".into()),
                };
                r.flags
                    .insert(format!("{name}-group"), json::json!(normalized));
            }
            let value = values.join(" ");
            if !STATE_FLAGS
                .split_whitespace()
                .chain(VALUE_FLAGS.split_whitespace())
                .any(|flag| flag == name)
            {
                return Err(format!("Unknown flag: {name}"));
            }
            let normalized_value = if value.is_empty() || value == "none" {
                "unset".into()
            } else {
                value
                    .to_lowercase()
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .take(20)
                    .collect::<String>()
            };
            region_perm(ctx, &w, &r, &format!("flag.flags.{name}"))?;
            region_perm(
                ctx,
                &w,
                &r,
                &format!("flag.flags.{name}.{normalized_value}"),
            )?;
            if value.is_empty() || value == "none" {
                r.flags.remove(&name);
            } else {
                r.flags
                    .insert(name.clone(), flag_value(&name, &value, ctx)?);
            }
            ctx.reply(format!("Flag {name} updated on '{id}'."));
        }
        "teleport" | "tp" => {
            let location=r.flags.get("teleport").cloned().unwrap_or_else(||{let(lo,hi)=r.shape.bounds();json::json!({"world":dim,"x":(f64::from(lo[0])+f64::from(hi[0]))/2.0,"y":lo[1]+1,"z":(f64::from(lo[2])+f64::from(hi[2]))/2.0})});
            let p = ctx.try_player().ok_or("Player required")?.clone();
            let target_dim = location["world"].as_str().unwrap_or(&dim);
            let x = location["x"].as_f64().ok_or("Invalid teleport x")?;
            let y = location["y"].as_f64().ok_or("Invalid teleport y")?;
            let z = location["z"].as_f64().ok_or("Invalid teleport z")?;
            if ![x, y, z].into_iter().all(f64::is_finite) {
                return Err("Invalid teleport coordinates".into());
            }
            ctx.teleport_to(&p.name, target_dim, [x, y, z], None);
            ctx.reply(format!("Teleported to region '{id}'."));
            return Ok(());
        }
        "move" => {
            let dx: i32 = a
                .get(2)
                .ok_or("/rg move <id> <dx> <dy> <dz>")?
                .parse()
                .map_err(|_| "Invalid dx")?;
            let dy: i32 = a
                .get(3)
                .ok_or("dy required")?
                .parse()
                .map_err(|_| "Invalid dy")?;
            let dz: i32 = a
                .get(4)
                .ok_or("dz required")?
                .parse()
                .map_err(|_| "Invalid dz")?;
            r.shape.translate([dx, dy, dz])?;
        }
        _ => return Err(format!("Unknown /rg operation: {sub}")),
    }
    state()
        .as_mut()
        .unwrap()
        .world_mut(&dim)
        .regions
        .insert(id.clone(), r);
    save(ctx)?;
    if id == "spawn" {
        sync_spawn(ctx, &dim)?;
    }
    if sub != "flag" {
        ctx.reply(format!("Region '{id}' updated."));
    }
    Ok(())
}
fn cached_allowed(uuid: u128, dim: &str, p: Pos, flag: &str) -> bool {
    let s = players()
        .get(&uuid)
        .map(|p| p.subject.clone())
        .unwrap_or_default();
    state()
        .as_ref()
        .and_then(|s| s.world(dim))
        .is_none_or(|w| w.allowed(p, &s, flag))
}
fn numeric(world: &World, at: Pos, subject: &Subject, flag: &str) -> Option<f64> {
    world
        .value(at, subject, flag)
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .filter(|n| n.is_finite())
}
fn vitals(
    ctx: &mut Ctx,
    p: &hplug::Player,
    world: &World,
    subject: &Subject,
    previous: Option<&Cached>,
) -> (Option<Instant>, Option<Instant>) {
    let at = p.position.map(|v| v.floor() as i32);
    let mut last_heal = previous.and_then(|p| p.last_heal);
    let mut last_feed = previous.and_then(|p| p.last_feed);
    if p.health <= 0.0 {
        return (last_heal, last_feed);
    }
    let invincible = world
        .value(at, subject, "invincible")
        .is_some_and(|v| v.as_str() == Some("allow"));
    for kind in ["heal", "feed"] {
        let (Some(amount), Some(delay)) = (
            numeric(world, at, subject, &format!("{kind}-amount")),
            numeric(world, at, subject, &format!("{kind}-delay")),
        ) else {
            continue;
        };
        if amount == 0.0
            || delay < 0.0
            || amount < 0.0 && (invincible || ![0, 2].contains(&p.game_mode))
        {
            continue;
        }
        let last = if kind == "heal" {
            &mut last_heal
        } else {
            &mut last_feed
        };
        if last.is_some_and(|t| t.elapsed().as_secs_f64() < delay) {
            continue;
        }
        if kind == "heal" {
            let maximum = ctx
                .host
                .attribute(p.uuid, "minecraft:max_health")
                .map(|(_, v)| v)
                .unwrap_or(20.0);
            let min = numeric(world, at, subject, "heal-min-health")
                .unwrap_or(0.0)
                .clamp(0.0, maximum);
            let max = numeric(world, at, subject, "heal-max-health")
                .unwrap_or(maximum)
                .clamp(0.0, maximum);
            let next = vital_change(f64::from(p.health), amount, min, max, delay == 0.0);
            if next != f64::from(p.health)
                && ctx
                    .host
                    .set_player_status(p.uuid, Some(next as f32), None, None)
            {
                *last = Some(Instant::now());
            }
        } else if let Some((food, saturation, exhaustion)) = ctx.host.player_food(p.uuid) {
            let min = numeric(world, at, subject, "feed-min-hunger")
                .unwrap_or(0.0)
                .clamp(0.0, 20.0);
            let max = numeric(world, at, subject, "feed-max-hunger")
                .unwrap_or(20.0)
                .clamp(0.0, 20.0);
            let next = vital_change(f64::from(food), amount, min, max, delay == 0.0) as i32;
            if next != food
                && ctx.host.set_player_status(
                    p.uuid,
                    None,
                    Some((next, saturation.min(next as f32), exhaustion)),
                    None,
                )
            {
                *last = Some(Instant::now());
            }
        }
    }
    (last_heal, last_feed)
}
fn tick(ctx: &mut Ctx) {
    if let Err(e) = init(ctx) {
        ctx.log(e);
        return;
    }
    let should_import = state().as_ref().is_some_and(|s| s.worlds.is_empty())
        && base(ctx).is_ok_and(|p| p.join("import").is_dir());
    if should_import {
        match import(ctx) {
            Ok(n) => ctx.log(format!("Imported {n} regions from all world directories")),
            Err(e) => {
                ctx.log(format!("Region import failed: {e}"));
                return;
            }
        }
    }
    hplug_plugin_claims::spawn_members(ctx);
    if let Some((dim, _, _, _, _)) = hplug_plugin_claims::spawn_box() {
        let w = current_world(ctx, &dim);
        state().as_mut().unwrap().worlds.insert(dim, w);
    }
    let all = ctx.online();
    let (config, perms) = (settings(ctx), hplug::read_permissions(ctx.host));
    // current_world clones the whole World (regions, flags, members): once per dimension per tick, not per player
    let mut worlds: std::collections::HashMap<String, std::rc::Rc<World>> = Default::default();
    let mut world_of = |ctx: &Ctx, dim: &str| -> std::rc::Rc<World> {
        worlds
            .entry(dim.to_owned())
            .or_insert_with(|| std::rc::Rc::new(current_world(ctx, dim)))
            .clone()
    };
    for p in &all {
        let at = p.position.map(|v| v.floor() as i32);
        let s = subject_from(
            &config,
            &perms,
            p.uuid,
            &p.name,
            &p.dimension,
            Some(p.permission),
        );
        let previous = players().get(&p.uuid).cloned();
        let world = world_of(ctx, &p.dimension);
        if let Some(old) = &previous {
            let old_at = old.pos.map(|v| v.floor() as i32);
            let source = world_of(ctx, &old.dimension);
            let from: Vec<_> = source
                .applicable(old_at)
                .iter()
                .map(|r| r.id.clone())
                .collect();
            let to: Vec<_> = world.applicable(at).iter().map(|r| r.id.clone()).collect();
            if from != to || old.dimension != p.dimension {
                let exit_override = world
                    .value(at, &s, "exit-override")
                    .is_some_and(|v| v.as_bool() == Some(true));
                if !world.allowed(at, &s, "entry")
                    || !exit_override && !source.allowed(old_at, &s, "exit")
                {
                    corrections().insert(p.uuid, (old.dimension.clone(), old.pos, Instant::now()));
                    ctx.teleport_to(&p.name, &old.dimension, old.pos, None);
                    ctx.tell(
                        p.uuid,
                        world
                            .value(at, &s, "entry-deny-message")
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_else(|| "You cannot enter or leave this region.".into()),
                    );
                    continue;
                }
                for (flag, previous_world, previous_at, next_world, next_at) in [
                    ("farewell", &source, old_at, &world, at),
                    ("greeting", &world, at, &source, old_at),
                    ("farewell-title", &source, old_at, &world, at),
                    ("greeting-title", &world, at, &source, old_at),
                ] {
                    let message = previous_world
                        .value(previous_at, &s, flag)
                        .and_then(|v| v.as_str().map(str::to_owned));
                    let other = next_world
                        .value(next_at, &s, flag)
                        .and_then(|v| v.as_str().map(str::to_owned));
                    if let Some(message) = message
                        && Some(&message) != other.as_ref()
                    {
                        let text = message
                            .replace("%name%", &p.name)
                            .replace("%world%", &p.dimension);
                        if flag.ends_with("-title") {
                            let (title, subtitle) = text.split_once('\n').unwrap_or((&text, ""));
                            ctx.host.title(
                                p.uuid,
                                &hplug::Message::literal(title),
                                &hplug::Message::literal(subtitle),
                                10,
                                70,
                                20,
                            );
                        } else {
                            ctx.tell(p.uuid, text);
                        }
                    }
                }
                for (flag, w, position, verb) in [
                    ("notify-enter", &world, at, "entered"),
                    ("notify-leave", &source, old_at, "left"),
                ] {
                    if w.value(position, &s, flag)
                        .is_some_and(|v| v.as_bool() == Some(true))
                    {
                        for viewer in &all {
                            if ctx.has_perm(viewer.uuid, &viewer.name, "worldguard.notify") {
                                ctx.tell(
                                    viewer.uuid,
                                    format!(
                                        "{} {verb} region(s): {}",
                                        p.name,
                                        if flag == "notify-enter" {
                                            to.join(", ")
                                        } else {
                                            from.join(", ")
                                        }
                                    ),
                                );
                            }
                        }
                    }
                }
            }
        }
        let mut original_mode = previous.as_ref().and_then(|p| p.original_mode);
        let mode = world
            .value(at, &s, "game-mode")
            .and_then(|v| v.as_str().map(str::to_owned));
        if let Some(mode) = mode
            && let Some(index) = ["survival", "creative", "adventure", "spectator"]
                .iter()
                .position(|m| *m == mode)
        {
            if original_mode.is_none() {
                original_mode = Some(p.game_mode);
            }
            if p.game_mode != index as i32 {
                ctx.console(format!("gamemode {mode} {}", p.name));
            }
        } else if let Some(mode) = original_mode.take()
            && let Some(mode) =
                ["survival", "creative", "adventure", "spectator"].get(mode as usize)
        {
            ctx.console(format!("gamemode {mode} {}", p.name));
        }
        let (last_heal, last_feed) = vitals(ctx, p, &world, &s, previous.as_ref());
        players().insert(
            p.uuid,
            Cached {
                subject: s,
                dimension: p.dimension.clone(),
                pos: p.position,
                last_heal,
                last_feed,
                original_mode,
            },
        );
    }
    players().retain(|u, _| all.iter().any(|p| p.uuid == *u));
}
pub fn plugin() -> Plugin {
    hplug_plugin_claims::install_region_bridge(hplug_plugin_claims::RegionBridge { command });
    hplug_plugin_worldedit::install_build_check(build_check);
    Plugin::new("worldguard")
        .command("wg [args:text]", 0, |ctx, a| {
            let sub = a.get(0).map(String::as_str).unwrap_or("version");
            match sub {
                "version" => {
                    perm(ctx, "worldguard.version")?;
                    ctx.reply("WorldGuard Horizon port; reference 7.0.19+2400-f395a16.");
                }
                "reload" => {
                    perm(ctx, "worldguard.reload")?;
                    reload(ctx)?;
                    ctx.reply("WorldGuard reloaded.");
                }
                _ => return Err("/wg reload|version".into()),
            }
            Ok(())
        })
        .on_region_rule(|r| {
            if LOAD_FAILED.load(Ordering::Relaxed) {
                return true;
            }
            let s = r
                .player
                .and_then(|u| players().get(&u).map(|p| p.subject.clone()))
                .unwrap_or_default();
            state()
                .as_ref()
                .and_then(|s| s.world(r.dimension))
                .is_some_and(|w| {
                    if r.flag == "deny-spawn" && !s.bypass {
                        let value = w.value(r.pos, &s, "deny-spawn");
                        let matches = |v: &json::Value| {
                            v.as_str().is_some_and(|n| {
                                n.trim_start_matches("minecraft:")
                                    .eq_ignore_ascii_case(r.detail.trim_start_matches("minecraft:"))
                            })
                        };
                        return value.as_ref().is_some_and(|v| {
                            if let Some(a) = v.as_array() {
                                a.iter().any(matches)
                            } else {
                                matches(v)
                            }
                        });
                    }
                    !w.allowed(r.pos, &s, r.flag)
                })
        })
        .every(1, tick)
        .on_block_break(|ctx, p| denied(ctx, p, "block-break"))
        .on_action(|ctx, a| match a {
            Action::LeftClickBlock { pos } => denied(ctx, *pos, "block-break"),
            Action::FillBucket { pos } => denied(ctx, *pos, "block-place"),
            Action::UseItemOn { pos, face, item } => {
                let block = ctx.host.block(*pos);
                let container = [
                    "chest",
                    "barrel",
                    "shulker_box",
                    "hopper",
                    "furnace",
                    "dispenser",
                    "dropper",
                    "brewing_stand",
                ]
                .iter()
                .any(|s| block.contains(s));
                if container {
                    return denied(ctx, *pos, "chest-access");
                }
                let special = if block.contains("anvil") {
                    Some("use-anvil")
                } else if block.contains("big_dripleaf") {
                    Some("use-dripleaf")
                } else if block.contains("respawn_anchor") {
                    Some("respawn-anchors")
                } else if block.ends_with("_bed") || block.contains("_bed[") {
                    Some("sleep")
                } else {
                    None
                };
                if let Some(flag) = special {
                    return denied(ctx, *pos, flag) || denied(ctx, *pos, "interact");
                }
                if ["door", "button", "lever", "gate", "trapdoor"]
                    .iter()
                    .any(|s| block.contains(s))
                {
                    return denied(ctx, *pos, "use");
                }
                if item == "minecraft:air" {
                    return denied(ctx, *pos, "interact");
                }
                let target = std::array::from_fn(|i| pos[i] + face[i]);
                if item == "minecraft:flint_and_steel" && denied(ctx, target, "lighter") {
                    return true;
                }
                denied(ctx, target, "block-place")
            }
            Action::InteractEntity { entity, kind } => {
                let Some(at) = entity_position(ctx, *entity) else {
                    return false;
                };
                if kind.contains("item_frame") && denied(ctx, at, "item-frame-rotation") {
                    return true;
                }
                denied(ctx, at, "interact")
            }
            Action::ContainerOpen { .. } => ctx
                .try_player()
                .map(|p| p.position.map(|v| v.floor() as i32))
                .is_some_and(|at| denied(ctx, at, "chest-access")),
            Action::UseItem { item } => {
                let Some(p) = ctx.try_player().cloned() else {
                    return false;
                };
                let at = p.position.map(|v| v.floor() as i32);
                if item.contains("ender_pearl") {
                    denied(ctx, at, "enderpearl")
                } else if item.contains("chorus_fruit") {
                    denied(ctx, at, "chorus-fruit-teleport")
                } else {
                    false
                }
            }
        })
        .on_explosion_source(|ctx, dim, _center, source, blocks| {
            let w = current_world(ctx, dim);
            let s = Subject::default();
            let kind = source.map(|(_, kind)| kind).unwrap_or("");
            let flag = if kind.contains("creeper") {
                "creeper-explosion"
            } else if kind.contains("tnt") {
                "tnt"
            } else if kind.contains("ghast") || kind.contains("fireball") {
                "ghast-fireball"
            } else if kind.contains("wither") {
                "wither-damage"
            } else if kind.contains("breeze") || kind.contains("wind_charge") {
                "breeze-charge-explosion"
            } else {
                "other-explosion"
            };
            blocks.retain(|p| w.allowed(*p, &s, flag));
        })
        .on_pickup(|ctx, _item, _count| {
            let Some(p) = ctx.try_player().cloned() else {
                return false;
            };
            denied(ctx, p.position.map(|v| v.floor() as i32), "item-pickup")
        })
        .on_damage(|d| {
            let Some(uuid) = d.victim_player else {
                return false;
            };
            let Some(p) = players().get(&uuid).cloned() else {
                return false;
            };
            let at = p.pos.map(|v| v.floor() as i32);
            let world = state()
                .as_ref()
                .and_then(|s| s.world(&p.dimension))
                .cloned()
                .unwrap_or_default();
            if world
                .value(at, &p.subject, "invincible")
                .and_then(|v| v.as_str().map(str::to_owned))
                .is_some_and(|v| v == "allow")
            {
                return true;
            }
            if d.attacker_player.is_some() && !world.allowed(at, &p.subject, "pvp") {
                return true;
            }
            if d.attacker_player.is_none()
                && d.attacker != 0
                && !world.allowed(at, &p.subject, "mob-damage")
            {
                return true;
            }
            d.damage_type.contains("fall") && !world.allowed(at, &p.subject, "fall-damage")
        })
        .on_attack(|ctx, entity, kind| {
            let Some(p) = ctx.try_player().cloned() else {
                return false;
            };
            let victim = ctx.online().into_iter().find(|p| p.entity_id == entity);
            if let Some(v) = victim {
                return denied(ctx, v.position.map(|v| v.floor() as i32), "pvp");
            }
            let Some(at) = entity_position(ctx, entity) else {
                return false;
            };
            let flag = match kind {
                "minecraft:painting" => "entity-painting-destroy",
                "minecraft:item_frame" => "entity-item-frame-destroy",
                "minecraft:glow_item_frame" => "entity-glow-item-frame-destroy",
                "minecraft:armor_stand" => "entity-armor-stand-destroy",
                s if s.contains("boat") || s.contains("minecart") => "vehicle-destroy",
                _ => "damage-animals",
            };
            let _ = p;
            denied(ctx, at, flag)
        })
        .on_fire(|f| {
            let world = state()
                .as_ref()
                .and_then(|s| s.world(f.dimension))
                .cloned()
                .unwrap_or_default();
            let subject = f
                .player
                .and_then(|u| players().get(&u).map(|p| p.subject.clone()))
                .unwrap_or_default();
            world
                .value(f.pos, &subject, "fire-spread")
                .is_some_and(|v| v.as_str() == Some("deny"))
                || f.cause == "lava"
                    && world
                        .value(f.pos, &subject, "lava-fire")
                        .is_some_and(|v| v.as_str() == Some("deny"))
        })
        .on_teleport(|ctx, t| {
            let correction = {
                let mut q = corrections();
                q.retain(|_, (_, _, time)| time.elapsed().as_secs() < 5);
                if q.get(&t.player).is_some_and(|(dim, pos, _)| {
                    dim == t.to_dimension && (0..3).all(|i| (pos[i] - t.to[i]).abs() < 0.002)
                }) {
                    q.remove(&t.player);
                    true
                } else {
                    false
                }
            };
            if correction {
                return false;
            }
            let s = players()
                .get(&t.player)
                .map(|p| p.subject.clone())
                .unwrap_or_default();
            let from = t.from.map(|v| v.floor() as i32);
            let to = t.to.map(|v| v.floor() as i32);
            let state = state();
            let source = state.as_ref().and_then(|s| s.world(t.from_dimension));
            let target = state.as_ref().and_then(|s| s.world(t.to_dimension));
            let from_regions = source
                .map(|w| {
                    w.applicable(from)
                        .into_iter()
                        .map(|r| r.id.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let to_regions = target
                .map(|w| {
                    w.applicable(to)
                        .into_iter()
                        .map(|r| r.id.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if t.from_dimension == t.to_dimension && from_regions == to_regions {
                return false;
            }
            let exit_override = target.is_some_and(|w| {
                w.value(to, &s, "exit-override")
                    .is_some_and(|v| v.as_bool() == Some(true))
            });
            let leave = exit_override
                || source.is_none_or(|w| {
                    w.allowed(from, &s, "exit-via-teleport") && w.allowed(from, &s, "exit")
                });
            let enter = target.is_none_or(|w| w.allowed(to, &s, "entry"));
            if !leave || !enter {
                ctx.tell(t.player, "You cannot teleport across this region boundary.");
                true
            } else {
                false
            }
        })
        .on_command_line(|ctx, _name, line| {
            let p = ctx.try_player()?.clone();
            let w = current_world(ctx, &p.dimension);
            let s = subject(ctx, p.uuid, &p.name, &p.dimension);
            if s.bypass {
                return None;
            }
            let at = p.position.map(|v| v.floor() as i32);
            let root = line
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_start_matches('/');
            let blocked = w
                .value(at, &s, "blocked-cmds")
                .and_then(|v| v.as_array().cloned())
                .is_some_and(|v| {
                    v.iter().any(|x| {
                        x.as_str()
                            .is_some_and(|s| s.trim_start_matches('/') == root || s == "*")
                    })
                });
            let white = w
                .value(at, &s, "allowed-cmds")
                .and_then(|v| v.as_array().cloned());
            let allowed = white.is_none_or(|v| {
                v.iter().any(|x| {
                    x.as_str()
                        .is_some_and(|s| s.trim_start_matches('/') == root || s == "*")
                })
            });
            if blocked || !allowed {
                Some(w.denied_message(at, &s))
            } else {
                None
            }
        })
        .on_chat(|c| {
            let Some(p) = players().get(&c.player).cloned() else {
                return hplug::ChatVerdict::Allow;
            };
            if cached_allowed(
                c.player,
                &p.dimension,
                p.pos.map(|v| v.floor() as i32),
                "send-chat",
            ) {
                hplug::ChatVerdict::Allow
            } else {
                hplug::ChatVerdict::Cancel(Some("Chat is disabled in this region.".into()))
            }
        })
}
