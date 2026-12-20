//! Port of Veinminer 2.13.0 (de.miraculixx, Paper jar `VeinMiner.jar`; the live server runs it server-side only, no client
//! mod, no enchantment add-on). Breaking a block of a configured group/list with the right tool breaks the whole connected
//! vein: BFS over the cube of `searchRadius` around every found block, layer by layer, at most `maxChain` blocks.
//!
//! * Activation (`VeinMinerEvent.allowedToVeinmine`): survival (not creative), crops ripe, `permissionRestricted` ->
//!   `veinminer.use`, block in a group (`groups.json`, tags expanded) or in `blocks.json`, `mustSneak`, `cooldown`
//!   (ticks, set after every vein), `needCorrectTool` (the block must drop something with the held tool),
//!   the group's `tools`, `decreaseDurability` (stops at 1 durability left), `separateGroupMining` (else all blocks of
//!   the group mix in one vein). Per-group `override` objects replace any setting for that group.
//! * Breaking: every other block of the vein is broken `1 + delay * layer` ticks later through
//!   `Host::player_break_block` (the game's own survival break: drops with the tool's enchantments, wear, XP, stats,
//!   events - region plugins see these breaks like the first).
//! * Commands `/veinminer`: help, reload, toggle, blocks [add|remove <id|#tag>], groups [list|create|remove|edit|presets],
//!   settings <key> [value] (+ `client ...`); permissions `veinminer.reload|blocks|toggle|settings|groups|use`
//!   (ops and the console pass; others through permissions.json).
//! * Data: `config/hplug/veinminer.json` (`settings`, `groups`, `blocks`, `enabled`); the first start imports the live
//!   `plugins/Veinminer/{settings,groups,blocks}.json`.
//! Not ported: the client mod protocol (key press, block highlight, shapes), the `miningSpeedModifier` attribute (0.0
//! live), `hungerPerBlock` extra exhaustion (0.0 live), the enchantment add-on, auto-update, `mergeItemDrops`.
mod tags;
mod vein;

use hplug::json::{self, Map, Value, json as j};
use hplug::{Args, CmdResult, Ctx, Plugin, now_ms};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use vein::Settings;

const DEFAULT_SETTINGS: &str = include_str!("../defaults/settings.json");
const DEFAULT_GROUPS: &str = include_str!("../defaults/groups.json");

static COOLDOWN: Mutex<Option<HashMap<u128, u64>>> = Mutex::new(None);
static IN_VEIN: Mutex<Option<HashSet<u128>>> = Mutex::new(None);
static TAGS: Mutex<Option<HashMap<String, Arc<BTreeSet<String>>>>> = Mutex::new(None);

// ---------------- config ----------------
fn read_live(ctx: &Ctx, name: &str) -> Option<Value> {
    let p = ctx
        .server_dir()?
        .join("plugins")
        .join("Veinminer")
        .join(name);
    json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}
fn ensure_imported(ctx: &mut Ctx) {
    if ctx.get("imported").is_some() {
        return;
    }
    let live_s = read_live(ctx, "settings.json");
    let live_g = read_live(ctx, "groups.json");
    let live_b = read_live(ctx, "blocks.json");
    let from_live = live_s.is_some() || live_g.is_some() || live_b.is_some();
    let _ = ctx.set(
        "settings",
        live_s.unwrap_or_else(|| json::from_str(DEFAULT_SETTINGS).unwrap()),
    );
    let _ = ctx.set(
        "groups",
        live_g.unwrap_or_else(|| json::from_str(DEFAULT_GROUPS).unwrap()),
    );
    let _ = ctx.set(
        "blocks",
        live_b.filter(|v| v.is_array()).unwrap_or_else(|| j!([])),
    );
    let _ = ctx.set("enabled", j!(true));
    let _ = ctx.set(
        "imported",
        j!(if from_live {
            "plugins/Veinminer"
        } else {
            "defaults"
        }),
    );
    ctx.log(format!(
        "first start: configuration {}",
        if from_live {
            "imported from plugins/Veinminer"
        } else {
            "created from the defaults"
        }
    ));
}
fn settings_json(ctx: &Ctx) -> Value {
    ctx.get("settings")
        .unwrap_or_else(|| json::from_str(DEFAULT_SETTINGS).unwrap())
}
fn groups(ctx: &Ctx) -> Vec<Value> {
    ctx.get("groups")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}
fn block_list(ctx: &Ctx) -> Vec<String> {
    ctx.get("blocks")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}
fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
fn enabled(ctx: &Ctx) -> bool {
    ctx.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true)
}

// ---------------- tags ----------------
fn tag_set(ctx: &Ctx, kind: &str, tag: &str) -> Arc<BTreeSet<String>> {
    let key = format!("{kind}|{}", tag.trim_start_matches('#'));
    if let Some(s) = TAGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&key))
    {
        return s.clone();
    }
    let set = Arc::new(tags::resolve(kind, tag, &|p| {
        ctx.host.data(p).and_then(|b| String::from_utf8(b).ok())
    }));
    TAGS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(key, set.clone());
    set
}
fn expand(ctx: &Ctx, kind: &str, entries: &[String]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for e in entries {
        if e.starts_with('#') {
            out.extend(tag_set(ctx, kind, e).iter().cloned());
        } else {
            out.insert(if e.contains(':') {
                e.clone()
            } else {
                format!("minecraft:{e}")
            });
        }
    }
    out
}

// ---------------- the vein ----------------
struct Plan {
    settings: Settings,
    targets: BTreeSet<String>,
}
fn held(ctx: &Ctx, uuid: u128) -> (String, u32) {
    ctx.main_hand_item(uuid)
        .map(|s| (s.item.to_string(), s.damage))
        .unwrap_or_else(|| ("minecraft:air".to_owned(), 0))
}
fn age_of(ctx: &Ctx, pos: [i32; 3]) -> Option<i32> {
    ctx.host
        .block_property(pos, "age")
        .and_then(|a| a.parse().ok())
}
/// `allowedToVeinmine`: the plan for breaking `block` at `pos`, or None.
fn allowed(
    ctx: &Ctx,
    uuid: u128,
    name: &str,
    sneaking: bool,
    game_mode: i32,
    pos: [i32; 3],
    block: &str,
) -> Option<Plan> {
    if game_mode == 1 {
        return None;
    }
    if !vein::mature(block, age_of(ctx, pos)) {
        return None;
    }
    let base = settings_json(ctx);
    // groupedBlocks: every group holding the block; its first override wins
    let mut group_blocks = BTreeSet::new();
    let mut group_tools = BTreeSet::new();
    let mut over: Option<Value> = None;
    let mut is_group = false;
    for g in groups(ctx) {
        let blocks = expand(ctx, "block", &strings(&g["blocks"]));
        if !blocks.contains(block) {
            continue;
        }
        is_group = true;
        if over.is_none() {
            over = g.get("override").cloned();
        }
        group_blocks.extend(blocks);
        group_tools.extend(expand(ctx, "item", &strings(&g["tools"])));
    }
    let settings = Settings::from(&base, over.as_ref());
    if settings.permission_restricted && !ctx.has_perm(uuid, name, "veinminer.use") {
        return None;
    }
    let listed = expand(ctx, "block", &block_list(ctx)).contains(block);
    if !is_group && !listed {
        return None;
    }
    if settings.must_sneak && !sneaking {
        return None;
    }
    let now = now_ms();
    if COOLDOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&uuid))
        .is_some_and(|until| *until > now)
    {
        return None;
    }
    let (tool, damage) = held(ctx, uuid);
    if settings.need_correct_tool {
        let pick = tag_set(ctx, "block", "minecraft:mineable/pickaxe");
        let inc = |tier: &str| {
            (*tag_set(
                ctx,
                "block",
                &format!("minecraft:incorrect_for_{tier}_tool"),
            ))
            .clone()
        };
        if vein::drops_empty(block, &tool, &pick, &inc) {
            return None;
        }
    }
    if is_group && !group_tools.is_empty() && !group_tools.contains(&tool) {
        return None;
    }
    if settings.decrease_durability && vein::remaining(&tool, damage) <= 1 {
        return None;
    }
    let targets = if is_group && !settings.separate_group_mining {
        group_blocks
    } else {
        std::iter::once(block.to_owned()).collect()
    };
    Some(Plan { settings, targets })
}

fn try_vein(ctx: &mut Ctx, pos: [i32; 3]) {
    let Some(p) = ctx.try_player().cloned() else {
        return;
    };
    if !enabled(ctx)
        || IN_VEIN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|s| s.contains(&p.uuid))
    {
        return;
    }
    let block = ctx.host.block(pos);
    let Some(plan) = allowed(ctx, p.uuid, &p.name, p.sneaking, p.game_mode, pos, &block) else {
        return;
    };
    let targets = plan.targets.clone();
    let s = plan.settings.clone();
    let hits = {
        let c: &Ctx = ctx;
        vein::collect(
            pos,
            s.radius(),
            s.max_chain.max(1) as usize,
            &mut |q| targets.contains(&c.host.block(q)),
            &mut |q| vein::mature(&c.host.block(q), age_of(c, q)),
        )
    };
    if s.cooldown > 0 {
        COOLDOWN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(p.uuid, now_ms() + s.cooldown as u64 * 50);
    }
    if s.debug {
        ctx.tell(
            p.uuid,
            format!("Veinmining {} blocks of {block}", hits.len()),
        );
    }
    for (q, layer) in hits.into_iter().filter(|(q, _)| *q != pos) {
        let (uuid, targets, s) = (p.uuid, plan.targets.clone(), plan.settings.clone());
        ctx.run_later(1 + (s.delay.max(0) as u64) * layer as u64, move |c| {
            break_one(c, uuid, q, &targets, &s)
        });
    }
}
/// `triggerBreaking`: the block must still be a target, ripe, and the tool must have durability left.
fn break_one(ctx: &mut Ctx, uuid: u128, q: [i32; 3], targets: &BTreeSet<String>, s: &Settings) {
    let Some(p) = ctx.online().into_iter().find(|p| p.uuid == uuid) else {
        return;
    };
    if p.game_mode == 1
        || !targets.contains(&ctx.host.block(q))
        || !vein::mature(&ctx.host.block(q), age_of(ctx, q))
    {
        return;
    }
    let (tool, damage) = held(ctx, uuid);
    if s.decrease_durability && vein::remaining(&tool, damage) <= 1 {
        return;
    }
    if s.hunger_per_block > 0.0
        && ctx
            .host
            .player_food(uuid)
            .is_some_and(|(food, sat, _)| food == 0 && sat == 0.0)
    {
        return;
    }
    IN_VEIN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashSet::new)
        .insert(uuid);
    ctx.host.player_break_block(uuid, q, false);
    IN_VEIN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashSet::new)
        .remove(&uuid);
}

// ---------------- commands ----------------
fn ok(s: impl AsRef<str>) -> String {
    format!("§a{}", s.as_ref())
}
fn err(s: impl AsRef<str>) -> String {
    format!("§c{}", s.as_ref())
}
fn usage(ctx: &mut Ctx, syntax: &str) {
    ctx.reply(format!("§cCorrect Syntax: §7{syntax}"));
}
fn can(ctx: &Ctx, node: &str) -> bool {
    match ctx.try_player() {
        None => true,
        Some(p) => p.permission >= 2 || ctx.has_perm(p.uuid, &p.name, node),
    }
}
fn parse_value(old: &Value, text: &str) -> Option<Value> {
    match old {
        Value::Bool(_) => text.parse::<bool>().ok().map(Value::Bool),
        Value::Number(n) if n.is_i64() => text.parse::<i64>().ok().map(|v| j!(v)),
        Value::Number(_) => text.parse::<f64>().ok().map(|v| j!(v)),
        _ => text
            .parse::<bool>()
            .map(Value::Bool)
            .ok()
            .or_else(|| text.parse::<i64>().map(|v| j!(v)).ok())
            .or_else(|| text.parse::<f64>().map(|v| j!(v)).ok()),
    }
}
fn show(v: &Value) -> String {
    match v {
        Value::Null => "none".into(),
        Value::String(s) => s.clone(),
        o => o.to_string(),
    }
}
/// `settings <key> [value]` on `obj` (settings.json, its `client` object or a group's `override`).
fn setting_cmd(
    ctx: &mut Ctx,
    store: &str,
    path: &[&str],
    name: &str,
    value: Option<&str>,
) -> CmdResult {
    let mut root = ctx.get(store).unwrap_or(Value::Null);
    let mut cur = &mut root;
    for k in path {
        if !cur[*k].is_object() {
            cur[*k] = Value::Object(Map::new());
        }
        cur = &mut cur[*k];
    }
    match value {
        None => {
            let v = cur.get(name).cloned().unwrap_or(Value::Null);
            let line = if v.is_null() {
                format!("{}{}{}", "§a", name, err(" is not set"))
            } else {
                format!("§a{name} is currently set to §a{}", show(&v))
            };
            ctx.reply(line);
        }
        Some(text) => {
            let new = if text.eq_ignore_ascii_case("none") || text.eq_ignore_ascii_case("null") {
                Value::Null
            } else {
                parse_value(cur.get(name).unwrap_or(&Value::Null), text)
                    .ok_or_else(|| format!("'{text}' is not a valid value for {name}"))?
            };
            cur[name] = new.clone();
            ctx.set(store, root)?;
            ctx.reply(format!("§a{name} set to §a{}", show(&new)));
        }
    }
    Ok(())
}
fn presets() -> Vec<(&'static str, Vec<&'static str>, Vec<&'static str>, Value)> {
    vec![
        (
            "Logs",
            vec![
                "#minecraft:logs",
                "minecraft:mushroom_stem",
                "minecraft:brown_mushroom_block",
                "minecraft:red_mushroom_block",
            ],
            vec!["#minecraft:axes"],
            Value::Null,
        ),
        (
            "Leaves",
            vec!["#minecraft:leaves"],
            vec!["#minecraft:hoes", "minecraft:shears"],
            Value::Null,
        ),
        ("Crops", vec!["#minecraft:crops"], vec![], Value::Null),
        (
            "ConcretePowder",
            vec!["#minecraft:concrete_powder"],
            vec!["#minecraft:shovels"],
            Value::Null,
        ),
        (
            "Terracotta",
            vec!["#minecraft:terracotta"],
            vec!["#minecraft:pickaxes"],
            Value::Null,
        ),
        (
            "Grassy",
            vec![
                "#minecraft:edible_for_sheep",
                "minecraft:tall_grass",
                "minecraft:large_fern",
                "minecraft:bush",
                "minecraft:dead_bush",
            ],
            vec![],
            j!({"maxChain": 50, "searchRadius": 3}),
        ),
        (
            "Stones",
            vec![
                "#minecraft:base_stone_overworld",
                "minecraft:cobblestone",
                "minecraft:cobbled_deepslate",
            ],
            vec!["#minecraft:pickaxes"],
            Value::Null,
        ),
        (
            "NetherStones",
            vec!["#minecraft:base_stone_nether", "minecraft:smooth_basalt"],
            vec!["#minecraft:pickaxes"],
            Value::Null,
        ),
    ]
}
fn new_group(name: &str, blocks: &[&str], tools: &[&str], over: Value) -> Value {
    let mut o = Map::new();
    for k in vein::KEYS {
        o.insert(k.into(), Value::Null);
    }
    if let Value::Object(m) = over {
        for (k, v) in m {
            o.insert(k, v);
        }
    }
    j!({"name": name, "blocks": blocks, "tools": tools, "override": Value::Object(o)})
}
fn groups_cmd(ctx: &mut Ctx, a: &[&str]) -> CmdResult {
    let mut gs = groups(ctx);
    let find = |gs: &Vec<Value>, n: &str| {
        gs.iter().position(|g| {
            g["name"]
                .as_str()
                .is_some_and(|x| x.eq_ignore_ascii_case(n))
        })
    };
    match a.first().copied() {
        None | Some("list") => {
            if gs.is_empty() {
                ctx.reply(err("No groups configured"));
            }
            ctx.reply("§a§lGroups");
            for g in &gs {
                ctx.reply(format!("§7 - §a{}§7\n   Blocks: §a{}§7\n   Tools: §a{}", g["name"].as_str().unwrap_or("?"), strings(&g["blocks"]).join(", "), {
                    let t = strings(&g["tools"]);
                    if t.is_empty() { "none".to_owned() } else { t.join(", ") }
                }));
            }
        }
        Some("create") => {
            let Some(name) = a.get(1) else { return Ok(usage(ctx, "/veinminer groups create <name>")) };
            if find(&gs, name).is_some() {
                ctx.reply(format!("§a{name}{}", err(" already exists")));
                return Ok(());
            }
            gs.push(new_group(name, &[], &[], Value::Null));
            ctx.set("groups", Value::Array(gs))?;
            ctx.reply(format!("§aCreated group §a{name}§7\nAdd blocks with §a/veinminer groups edit {name} add-block <block>"));
        }
        Some("remove") => {
            let Some(name) = a.get(1) else { return Ok(usage(ctx, "/veinminer groups remove <name>")) };
            match find(&gs, name) {
                Some(i) => {
                    gs.remove(i);
                    ctx.set("groups", Value::Array(gs))?;
                    ctx.reply(format!("§aRemoved group §a{name}"));
                }
                None => ctx.reply(format!("§aGroup §a{name}{}", err(" does not exist"))),
            }
        }
        Some("presets") => match a.get(1).and_then(|n| presets().into_iter().find(|p| p.0.eq_ignore_ascii_case(n))) {
            None => ctx.reply("Quick add preconfigured groups and settings: Logs, Leaves, Crops, ConcretePowder, Terracotta, Grassy, Stones, NetherStones"),
            Some((n, b, t, o)) => {
                if find(&gs, n).is_some() {
                    ctx.reply(format!("§a{n}{}", err(" already exists")));
                } else {
                    gs.push(new_group(n, &b, &t, o));
                    ctx.set("groups", Value::Array(gs))?;
                    ctx.reply(format!("§aAdded preset group §a{n}"));
                }
            }
        },
        Some("edit") => {
            let (Some(name), Some(op)) = (a.get(1), a.get(2)) else { return Ok(usage(ctx, "/veinminer groups edit <group> <add-block|remove-block|add-tool|remove-tool|override> ...")) };
            let Some(i) = find(&gs, name) else {
                ctx.reply(format!("§aGroup §a{name}{}", err(" does not exist")));
                return Ok(());
            };
            let gname = gs[i]["name"].as_str().unwrap_or(name).to_owned();
            if *op == "override" {
                let Some(key) = a.get(3) else { return Ok(usage(ctx, "/veinminer groups edit <group> override <setting> [value]")) };
                if !vein::KEYS.contains(key) {
                    return Err(format!("Unknown setting {key}"));
                }
                let mut root = j!({"groups": gs.clone()});
                let mut o = gs[i]["override"].clone();
                if !o.is_object() {
                    o = Value::Object(Map::new());
                }
                match a.get(4) {
                    None => ctx.reply(format!("§aOverride §a{key}§a for {gname}: §a{}", show(&o[*key]))),
                    Some(t) => {
                        o[*key] = if t.eq_ignore_ascii_case("none") { Value::Null } else { parse_value(&settings_json(ctx)[*key], t).ok_or_else(|| format!("'{t}' is not a valid value"))? };
                        root["groups"][i]["override"] = o.clone();
                        ctx.set("groups", root["groups"].clone())?;
                        ctx.reply(format!("§aOverride §a{key}§a set to §a{}", show(&o[*key])));
                    }
                }
                return Ok(());
            }
            let (field, label, adding) = match *op {
                "add-block" => ("blocks", "block", true),
                "remove-block" => ("blocks", "block", false),
                "add-tool" => ("tools", "tool", true),
                "remove-tool" => ("tools", "tool", false),
                _ => return Ok(usage(ctx, "/veinminer groups edit <group> <add-block|remove-block|add-tool|remove-tool|override> ...")),
            };
            let Some(key) = a.get(3) else { return Ok(usage(ctx, &format!("/veinminer groups edit {gname} {op} <{label}>"))) };
            let mut list = strings(&gs[i][field]);
            if adding {
                if list.iter().any(|x| x == key) {
                    ctx.reply(format!("§a{key}{}§a{gname}", err(" is already in group ")));
                    return Ok(());
                }
                list.push((*key).to_owned());
            } else {
                match list.iter().position(|x| x == key) {
                    Some(p) => {
                        list.remove(p);
                    }
                    None => {
                        ctx.reply(format!("§a{key}{}§a{gname}", err(" is not in group ")));
                        return Ok(());
                    }
                }
            }
            gs[i][field] = j!(list);
            ctx.set("groups", Value::Array(gs))?;
            ctx.reply(if adding { format!("§aAdded {label} §a{key}§a to group §a{gname}") } else { format!("§aRemoved {label} §a{key}§a from group §a{gname}") });
        }
        Some(_) => usage(ctx, "/veinminer groups <list|create|remove|edit|presets>"),
    }
    Ok(())
}
fn run(ctx: &mut Ctx, args: &Args) -> CmdResult {
    ensure_imported(ctx);
    let line = args.0.join(" ");
    let a: Vec<&str> = line.split_whitespace().collect();
    let node = |n: &str| format!("veinminer.{n}");
    let deny = |ctx: &mut Ctx, n: &str| -> bool {
        if can(ctx, &node(n)) {
            false
        } else {
            ctx.reply(err("You do not have permission to use this command."));
            true
        }
    };
    match a.first().copied() {
        None | Some("help") => {
            ctx.reply("§a§lVeinminer §7- mine whole veins with one block break");
            for l in [
                "/veinminer reload §7- reload the configuration",
                "/veinminer toggle §7- switch veinmining on or off",
                "/veinminer blocks [add|remove <block>] §7- single veinmine blocks",
                "/veinminer groups [list|create|remove|edit|presets] §7- block groups",
                "/veinminer settings <setting> [<new-value>] §7- global settings",
            ] {
                ctx.reply(format!("§a{l}"));
            }
        }
        Some("reload") => {
            if deny(ctx, "reload") {
                return Ok(());
            }
            *TAGS.lock().unwrap_or_else(|e| e.into_inner()) = None;
            ctx.reply(ok("Reloaded the veinminer configuration"));
        }
        Some("toggle") => {
            if deny(ctx, "toggle") {
                return Ok(());
            }
            let on = enabled(ctx);
            ctx.set("enabled", j!(!on))?;
            ctx.reply(if on { err("Veinminer functions disabled") } else { ok("Veinminer functions enabled") });
        }
        Some("blocks") => {
            if deny(ctx, "blocks") {
                return Ok(());
            }
            let mut list = block_list(ctx);
            match (a.get(1).copied(), a.get(2)) {
                (Some("add"), Some(id)) => {
                    if list.iter().any(|x| x == id) {
                        ctx.reply(format!("§a{id}{}", err(" is already a veinminer block")));
                    } else {
                        list.push((*id).to_owned());
                        ctx.set("blocks", j!(list))?;
                        ctx.reply(format!("§aAdded §a{id}§a to veinminer blocks"));
                    }
                }
                (Some("remove"), Some(id)) => match list.iter().position(|x| x == id) {
                    Some(p) => {
                        list.remove(p);
                        ctx.set("blocks", j!(list))?;
                        ctx.reply(format!("§aRemoved §a{id}§a from veinminer blocks"));
                    }
                    None => ctx.reply(format!("§a{id}{}", err(" is not a veinminer block"))),
                },
                _ => usage(ctx, "/veinminer blocks <add/remove> <block>"),
            }
        }
        Some("groups") => {
            if deny(ctx, "groups") {
                return Ok(());
            }
            groups_cmd(ctx, &a[1..])?;
        }
        Some("settings") => {
            if deny(ctx, "settings") {
                return Ok(());
            }
            match a.get(1).copied() {
                None => usage(ctx, "/veinminer settings <setting> [<new-value>]"),
                Some("client") => match a.get(2) {
                    Some(k) if ["allow", "require", "translucentBlockHighlight", "allBlocks"].contains(k) => setting_cmd(ctx, "settings", &["client"], k, a.get(3).copied())?,
                    _ => usage(ctx, "/veinminer settings client <allow|require|translucentBlockHighlight|allBlocks> [<new-value>]"),
                },
                Some(k) if vein::KEYS.contains(&k) => setting_cmd(ctx, "settings", &[], k, a.get(2).copied())?,
                Some(k) => return Err(format!("Unknown setting {k}")),
            }
        }
        Some("enchant") => ctx.reply("§7The Veinminer Enchantment addon is not installed. Download: https://modrinth.com/mod/veinminer-enchantment"),
        Some(_) => ctx.reply(err("Unknown subcommand. Use /veinminer help")),
    }
    Ok(())
}

pub fn plugin() -> Plugin {
    Plugin::new("veinminer")
        .command("veinminer [args:text]", 0, run)
        .on_join(|ctx| ensure_imported(ctx))
        .on_block_break(|ctx, pos| {
            ensure_imported(ctx);
            try_vein(ctx, pos);
            false
        })
}
