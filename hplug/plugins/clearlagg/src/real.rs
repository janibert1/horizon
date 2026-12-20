//! Port of ClearLag++ 1.14.4 (fernsehheft; live jar `ClearLagg.jar`, config 1.8.0 layout): periodic and manual clearing of
//! dropped items and entities with a countdown, `/clearlag` (alias `/cl`), exclusions, per-world profiles, time rules, the
//! mob spawn limiter and the TPS warning. See docs/lanes/clearlagg.md for what is ported and what is not.
//! Data: `config/hplug/clearlagg.json` holds `config` (config.yml tree), `messages` (messages.yml tree), `prefs`
//! (playerdata.yml); the first start imports `plugins/ClearLag/{config,messages,playerdata}.yml`.
use crate::logic;
use hplug::json::{Map, Value, json as j};
use hplug::{Args, CmdResult, Ctx, EntityJoin, ItemStack, Plugin, now_ms};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

const DEFAULT_CONFIG: &str = include_str!("../defaults/config.yml");
const DEFAULT_MESSAGES: &str = include_str!("../defaults/messages.yml");
const VERSION: &str = "1.14.4";
const WEBSITE: &str = "https://modrinth.com/plugin/clearlag++";

// ---------------- state ----------------
static COUNTDOWN: AtomicI64 = AtomicI64::new(-1);
static LAST_ITEMS: AtomicU64 = AtomicU64::new(0);
static LAST_ENTITIES: AtomicU64 = AtomicU64::new(0);
static LAST_CLEAR_MS: AtomicU64 = AtomicU64::new(0);
static LAST_TPS_WARN: AtomicU64 = AtomicU64::new(0);
static LAST_SNAPSHOT: AtomicU64 = AtomicU64::new(0);
static STARTED_MS: AtomicU64 = AtomicU64::new(0);
static CPU: Mutex<VecDeque<f64>> = Mutex::new(VecDeque::new());
static RAM: Mutex<VecDeque<f64>> = Mutex::new(VecDeque::new());
static CPU_PREV: Mutex<Option<(u64, u64)>> = Mutex::new(None);
static DEATHS: Mutex<Vec<(String, [f64; 3], u64)>> = Mutex::new(Vec::new());
static MOBS: Mutex<Option<HashMap<(String, i32, i32), (u32, u32)>>> = Mutex::new(None);
static PER_WORLD_LAST: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
static HISTORY: Mutex<VecDeque<(u64, f64, f64, u32, u32)>> = Mutex::new(VecDeque::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------- config and messages ----------------
fn merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(bv) => merge(bv, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, o) => *b = o.clone(),
    }
}
fn defaults(text: &str) -> Value {
    serde_yaml::from_str(text).unwrap_or(Value::Null)
}
fn config(ctx: &Ctx) -> Value {
    let mut c = defaults(DEFAULT_CONFIG);
    if let Some(s) = ctx.get("config") {
        merge(&mut c, &s);
    }
    c
}
fn path<'a>(c: &'a Value, p: &str) -> Option<&'a Value> {
    p.split('.').try_fold(c, |v, k| v.get(k))
}
fn cb(c: &Value, p: &str, d: bool) -> bool {
    path(c, p).and_then(|v| v.as_bool()).unwrap_or(d)
}
fn ci(c: &Value, p: &str, d: i64) -> i64 {
    path(c, p)
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .unwrap_or(d)
}
fn cf(c: &Value, p: &str, d: f64) -> f64 {
    path(c, p).and_then(|v| v.as_f64()).unwrap_or(d)
}
fn cs(c: &Value, p: &str, d: &str) -> String {
    path(c, p).and_then(|v| v.as_str()).unwrap_or(d).to_owned()
}
fn cl(c: &Value, p: &str) -> Vec<String> {
    path(c, p).map(logic::type_ids).unwrap_or_default()
}
fn set_config_path(ctx: &mut Ctx, p: &str, v: Value) -> CmdResult {
    let mut c = ctx
        .get("config")
        .unwrap_or_else(|| Value::Object(Map::new()));
    let mut cur = &mut c;
    let parts: Vec<&str> = p.split('.').collect();
    for (i, k) in parts.iter().enumerate() {
        if !cur.is_object() {
            *cur = Value::Object(Map::new());
        }
        if i + 1 == parts.len() {
            cur[*k] = v;
            break;
        }
        cur = &mut cur[*k];
    }
    ctx.set("config", c)
}
fn messages(ctx: &Ctx) -> Value {
    let mut m = defaults(DEFAULT_MESSAGES);
    if let Some(s) = ctx.get("messages") {
        merge(&mut m, &s);
    }
    m
}
fn raw(ctx: &Ctx, key: &str, repl: &[(&str, &str)]) -> String {
    let m = messages(ctx);
    let Some(mut s) = path(&m, key).and_then(|v| v.as_str()).map(str::to_owned) else {
        return format!("§cMissing message: {key}");
    };
    s = s.replace(
        "%prefix%",
        &logic::translate(m["prefix"].as_str().unwrap_or("&e[ClearLag] &r")),
    );
    for (k, v) in repl {
        s = s.replace(k, v);
    }
    logic::translate(&s)
}
fn msg(ctx: &Ctx, key: &str, repl: &[(&str, &str)]) -> String {
    raw(ctx, key, repl)
}
fn pmsg(ctx: &Ctx, key: &str, repl: &[(&str, &str)]) -> String {
    let m = messages(ctx);
    let prefix = logic::translate(m["prefix"].as_str().unwrap_or("&e[ClearLag] &r"));
    if prefix.is_empty() {
        raw(ctx, key, repl)
    } else {
        format!("{prefix} {}", raw(ctx, key, repl))
    }
}
fn msg_list(ctx: &Ctx, key: &str) -> Vec<String> {
    let m = messages(ctx);
    path(&m, key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(logic::translate)
                .collect()
        })
        .unwrap_or_default()
}
fn unit<'a, 'b>(ctx: &'a Ctx<'b>) -> impl Fn(&str) -> String + 'a {
    move |k| raw(ctx, &format!("time-units.{k}"), &[])
}

fn ensure_imported(ctx: &mut Ctx) {
    if ctx.get("imported").is_some() {
        return;
    }
    let base = ctx.server_dir().map(|d| d.join("plugins").join("ClearLag"));
    let read = |name: &str| {
        base.as_ref()
            .and_then(|b| std::fs::read_to_string(b.join(name)).ok())
            .and_then(|t| serde_yaml::from_str::<Value>(&t).ok())
    };
    let live = read("config.yml");
    let from_live = live.is_some();
    let _ = ctx.set("config", live.unwrap_or_else(|| Value::Object(Map::new())));
    let _ = ctx.set(
        "messages",
        read("messages.yml").unwrap_or_else(|| Value::Object(Map::new())),
    );
    let prefs = read("playerdata.yml")
        .map(|v| v["players"].clone())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| j!({}));
    let _ = ctx.set("prefs", prefs);
    let _ = ctx.set(
        "imported",
        j!(if from_live {
            "plugins/ClearLag"
        } else {
            "defaults"
        }),
    );
    ctx.log(format!(
        "first start: configuration {}",
        if from_live {
            "imported from plugins/ClearLag"
        } else {
            "created from the jar defaults"
        }
    ));
    COUNTDOWN.store(-1, Ordering::SeqCst);
}

// ---------------- worlds and entities ----------------
/// The Bukkit world name of a dimension id (the three default worlds; others by their path).
fn world_name(dim: &str) -> String {
    match dim {
        "minecraft:overworld" => "world".into(),
        "minecraft:the_nether" => "world_nether".into(),
        "minecraft:the_end" => "world_the_end".into(),
        o => o.rsplit(':').next().unwrap_or(o).to_owned(),
    }
}
struct Ent {
    dim: String,
    id: u32,
    kind: String,
    pos: [f64; 3],
}
fn all_entities(ctx: &mut Ctx) -> Vec<Ent> {
    let mut out = Vec::new();
    for dim in ctx.host.levels() {
        for (id, kind, pos) in ctx.host.level_entities(&dim) {
            out.push(Ent {
                dim: dim.clone(),
                id,
                kind,
                pos,
            });
        }
    }
    out
}
fn is_living(ctx: &Ctx, id: u32) -> bool {
    ctx.host
        .entity(id)
        .and_then(|e| ctx.host.living(e))
        .is_some()
}
/// Remove an entity of any kind; true when it is gone.
fn remove(ctx: &mut Ctx, e: &Ent) -> bool {
    if e.kind == "minecraft:item" {
        return ctx.host.set_item_entity(
            &e.dim,
            e.id,
            ItemStack {
                item: "minecraft:air".into(),
                count: 0,
                damage: 0,
                extra: None,
            },
        );
    }
    ctx.host.remove_mob(&e.dim, e.id) || ctx.host.remove_entity(&e.dim, e.id)
}
fn tag_time(tags: &[String], prefix: &str) -> Option<u64> {
    tags.iter()
        .filter_map(|t| t.strip_prefix(prefix))
        .find_map(|n| n.parse().ok())
}
/// `excludedMobReason`: named / bred (breedable animal, spawner ones exempt are not tracked here) / tagged.
fn mob_exclusion(ctx: &mut Ctx, c: &Value, section: &str, e: &Ent) -> Option<&'static str> {
    let info = hplug::entity_info(ctx, &e.dim, e.id)?;
    if cb(c, &format!("{section}.named"), true) && info.named {
        return Some("named");
    }
    if cb(c, &format!("{section}.bred"), true) && info.breedable {
        return Some("bred");
    }
    if cb(c, &format!("{section}.tagged"), true)
        && info.tags.iter().any(|t| t == "clearlag_exclude")
    {
        return Some("tagged");
    }
    None
}

#[derive(Default)]
struct Preview {
    items: usize,
    entities: usize,
    matched: usize,
    by_type: BTreeMap<String, usize>,
    by_world: BTreeMap<String, usize>,
}
struct Auto {
    clear_items: bool,
    clear_entities: bool,
    use_exclude: bool,
    items: Vec<String>,
    entities: Vec<String>,
    max_removals: i64,
}
fn auto_context(ctx: &mut Ctx, c: &Value, dim: &str) -> Option<Auto> {
    let world = world_name(dim).to_lowercase();
    let mut a = Auto {
        clear_items: cb(c, "auto-clear.clear-items", true),
        clear_entities: cb(c, "auto-clear.clear-entities", false),
        use_exclude: cb(c, "auto-clear.use-exclude-lists", true),
        items: cl(c, "auto-clear.excluded-items"),
        entities: cl(c, "auto-clear.excluded-entities"),
        max_removals: -1,
    };
    if cb(c, "auto-clear.per-world-profiles.enabled", false) {
        let key = format!("auto-clear.per-world-profiles.worlds.{world}");
        if let Some(p) = path(c, &key) {
            if !p.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true) {
                return None;
            }
            let interval = p
                .get("interval-seconds")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if interval > 0 {
                let last = lock(&PER_WORLD_LAST)
                    .as_ref()
                    .and_then(|m| m.get(&world).copied())
                    .unwrap_or(0);
                if now_ms().saturating_sub(last) < interval as u64 * 1000 {
                    return None;
                }
            }
            a.clear_items = p
                .get("clear-items")
                .and_then(|v| v.as_bool())
                .unwrap_or(a.clear_items);
            a.clear_entities = p
                .get("clear-entities")
                .and_then(|v| v.as_bool())
                .unwrap_or(a.clear_entities);
            a.use_exclude = p
                .get("use-exclude-lists")
                .and_then(|v| v.as_bool())
                .unwrap_or(a.use_exclude);
            if p.get("excluded-items").is_some() {
                a.items = logic::type_ids(&p["excluded-items"]);
            }
            if p.get("excluded-entities").is_some() {
                a.entities = logic::type_ids(&p["excluded-entities"]);
            }
            a.max_removals = p
                .get("max-removals-per-cycle")
                .and_then(|v| v.as_i64())
                .unwrap_or(-1);
        }
    }
    if cb(c, "auto-clear.time-rules.enabled", false) {
        let (sec, mult_key) = if cb(c, "auto-clear.time-rules.event.enabled", false) {
            ("event", "event")
        } else {
            let time = ctx
                .host
                .level(dim)
                .and_then(|l| ctx.host.level_day_time(l))
                .unwrap_or(0);
            let day = logic::is_day(
                time,
                ci(c, "auto-clear.time-rules.day-start-tick", 0),
                ci(c, "auto-clear.time-rules.night-start-tick", 13000),
            );
            if day {
                ("day", "day")
            } else {
                ("night", "night")
            }
        };
        let base = format!("auto-clear.time-rules.{sec}");
        a.clear_items = cb(c, &format!("{base}.clear-items"), a.clear_items);
        a.clear_entities = cb(c, &format!("{base}.clear-entities"), a.clear_entities);
        if a.max_removals >= 0 {
            a.max_removals = (a.max_removals as f64
                * cf(
                    c,
                    &format!("auto-clear.time-rules.{mult_key}.removal-multiplier"),
                    1.0,
                )
                .max(0.0))
            .floor() as i64;
        }
    }
    if !a.clear_items && !a.clear_entities {
        return None;
    }
    Some(a)
}

/// `performClear(type, preview)`: `kind` is auto, all, items or entity.
fn perform_clear(ctx: &mut Ctx, kind: &str, mut preview: Option<&mut Preview>) -> usize {
    let c = config(ctx);
    let dry = preview.is_some();
    let excluded_worlds: Vec<String> = path(&c, "auto-clear.excluded-worlds")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let manual_items = cl(&c, "auto-clear.excluded-items");
    let manual_entities = cl(&c, "auto-clear.excluded-entities");
    let death_on = cb(&c, "death-item-protection.enabled", true);
    let death_secs = ci(&c, "death-item-protection.protection-duration-seconds", 600);
    let recent = cb(&c, "auto-clear.recent-activity-protection.enabled", false);
    let recent_window = ci(
        &c,
        "auto-clear.recent-activity-protection.window-seconds",
        20,
    );
    let recent_range = cf(
        &c,
        "auto-clear.recent-activity-protection.player-radius-blocks",
        8.0,
    );
    let players = ctx.online();
    let (mut items_removed, mut entities_removed) = (0usize, 0usize);
    let all = all_entities(ctx);
    let mut per_world_removed: HashMap<String, i64> = HashMap::new();
    let mut ctxs: HashMap<String, Option<Auto>> = HashMap::new();
    let mut touched: Vec<String> = Vec::new();
    for e in all {
        let wname = world_name(&e.dim).to_lowercase();
        if kind == "auto" && excluded_worlds.contains(&wname) {
            continue;
        }
        if logic::clear_immune(&e.kind) {
            continue;
        }
        let auto = if kind == "auto" {
            if !ctxs.contains_key(&e.dim) {
                let a = auto_context(ctx, &c, &e.dim);
                ctxs.insert(e.dim.clone(), a);
            }
            if ctxs[&e.dim].is_none() {
                continue;
            }
            ctxs.get(&e.dim).and_then(|a| a.as_ref())
        } else {
            None
        };
        if let Some(a) = auto {
            if a.max_removals >= 0
                && per_world_removed.get(&e.dim).copied().unwrap_or(0) >= a.max_removals
            {
                continue;
            }
        }
        let is_item = e.kind == "minecraft:item";
        let living = !is_item && is_living(ctx, e.id);
        if living
            && cb(&c, "auto-clear.exclusions.named", true)
                | cb(&c, "auto-clear.exclusions.bred", true)
                | cb(&c, "auto-clear.exclusions.tagged", true)
            && kind != "items"
            && mob_exclusion(ctx, &c, "auto-clear.exclusions", &e).is_some()
        {
            continue;
        }
        let mut count = 1usize;
        let selected = if is_item {
            let info = hplug::entity_info(ctx, &e.dim, e.id);
            let (item_id, n) = info
                .as_ref()
                .and_then(|i| i.item.clone())
                .unwrap_or_default();
            count = n.max(1) as usize;
            let tags = info.as_ref().map(|i| i.tags.clone()).unwrap_or_default();
            if death_on {
                if let Some(t) = tag_time(&tags, "clearlag_death_") {
                    if death_secs == -1
                        || now_ms().saturating_sub(t) < death_secs.max(0) as u64 * 1000
                    {
                        continue;
                    }
                }
            }
            if kind == "auto" && recent {
                let young = info.as_ref().is_some_and(|i| i.age <= recent_window * 20);
                if young
                    && players.iter().any(|p| {
                        p.dimension == e.dim
                            && (0..3)
                                .map(|k| (p.position[k] - e.pos[k]).powi(2))
                                .sum::<f64>()
                                <= recent_range * recent_range
                    })
                {
                    continue;
                }
            }
            match kind {
                "auto" => auto.is_some_and(|a| {
                    a.clear_items && logic::listed_clear(a.items.contains(&item_id), a.use_exclude)
                }),
                "all" | "items" => {
                    cb(&c, "auto-clear.clear-items", true) | (kind == "items")
                        && !manual_items.contains(&item_id)
                }
                _ => false,
            }
        } else {
            match kind {
                "auto" => auto.is_some_and(|a| {
                    a.clear_entities
                        && logic::listed_clear(a.entities.contains(&e.kind), a.use_exclude)
                }),
                "all" | "entity" => !manual_entities.contains(&e.kind),
                _ => false,
            }
        };
        if !selected {
            continue;
        }
        if let Some(p) = preview.as_deref_mut() {
            p.matched += 1;
            if is_item {
                p.items += count
            } else {
                p.entities += 1
            }
            *p.by_type
                .entry(e.kind.trim_start_matches("minecraft:").to_owned())
                .or_default() += count;
            *p.by_world.entry(world_name(&e.dim)).or_default() += count;
            continue;
        }
        if remove(ctx, &e) {
            if is_item {
                items_removed += count
            } else {
                entities_removed += 1
            }
            *per_world_removed.entry(e.dim.clone()).or_default() += 1;
            if !touched.contains(&e.dim) {
                touched.push(e.dim.clone());
            }
        }
    }
    if dry {
        let p = preview.unwrap();
        return p.items + p.entities;
    }
    if kind == "auto" && cb(&c, "auto-clear.per-world-profiles.enabled", false) {
        let mut g = lock(&PER_WORLD_LAST);
        let m = g.get_or_insert_with(HashMap::new);
        for d in ctx.host.levels() {
            m.insert(world_name(&d).to_lowercase(), now_ms());
        }
    }
    let total = items_removed + entities_removed;
    LAST_ITEMS.store(items_removed as u64, Ordering::SeqCst);
    LAST_ENTITIES.store(entities_removed as u64, Ordering::SeqCst);
    if cb(&c, "messages.broadcast-enabled", false) {
        notify_all(ctx, &c, "success", &[("{count}", &total.to_string())]);
    }
    let line = format!(
        "Clear executed ({kind}). {total} entities removed ({items_removed} items, {entities_removed} entities)."
    );
    write_log(ctx, &line);
    total
}
fn write_log(ctx: &mut Ctx, line: &str) {
    ctx.log(line);
    if let Ok(dir) = ctx.host.config_dir() {
        let p = dir.join("hplug").join("clearlagg.log");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
        {
            use std::io::Write;
            let _ = writeln!(f, "[{}] {line}", now_ms() / 1000);
        }
    }
}

// ---------------- notifications ----------------
fn pref(ctx: &Ctx, uuid: u128, key: &str) -> Option<Value> {
    ctx.get("prefs").and_then(|p| {
        p.get(format!("{:032x}", uuid))
            .or_else(|| p.get(dashed(uuid)))
            .and_then(|e| e.get(key))
            .cloned()
    })
}
fn dashed(u: u128) -> String {
    let h = format!("{u:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}
fn set_pref(ctx: &mut Ctx, uuid: u128, key: &str, v: Value) {
    let mut p = ctx.get("prefs").unwrap_or_else(|| j!({}));
    let k = dashed(uuid);
    if !p[&k].is_object() {
        p[&k] = j!({});
    }
    p[&k][key] = v;
    let _ = ctx.set("prefs", p);
}
/// Countdown (`autoclear.countdown`) or result (`autoclear.success`) to everybody in a broadcast world.
fn notify_all(ctx: &mut Ctx, c: &Value, key: &str, repl: &[(&str, &str)]) {
    let worlds: Vec<String> = path(c, "messages.broadcast-worlds")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let rawm = msg(ctx, &format!("autoclear.{key}"), repl);
    let pref_m = pmsg(ctx, &format!("autoclear.{key}"), repl);
    let default_loc = cs(c, "messages.default-location", "CHAT").to_uppercase();
    let sound_name = cs(
        c,
        &format!(
            "sounds.{}-sound",
            if key == "success" {
                "success"
            } else {
                "countdown"
            }
        ),
        "",
    );
    let (vol, pitch) = if key == "success" {
        (
            cf(c, "sounds.success-volume", 1.0),
            cf(c, "sounds.success-pitch", 1.0),
        )
    } else {
        (
            cf(c, "sounds.countdown-volume", 1.0),
            cf(c, "sounds.countdown-pitch", 1.0),
        )
    };
    let sounds_on = cb(c, "sounds.countdown-enabled", false) && !sound_name.is_empty();
    let (fi, st, fo) = (
        ci(c, "messages.title-fade-in-ticks", 10) as i32,
        ci(c, "messages.title-stay-ticks", 40) as i32,
        ci(c, "messages.title-fade-out-ticks", 10) as i32,
    );
    for p in ctx.online() {
        if !worlds.is_empty() && !worlds.contains(&world_name(&p.dimension).to_lowercase()) {
            continue;
        }
        if pref(ctx, p.uuid, "messages-enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
        {
            let loc = pref(ctx, p.uuid, "message-location")
                .and_then(|v| v.as_str().map(str::to_uppercase))
                .unwrap_or_else(|| default_loc.clone());
            match loc.as_str() {
                "TITLE" => {
                    let (t, s) = if key == "success" {
                        ("", rawm.as_str())
                    } else {
                        ("§6ClearLag", rawm.as_str())
                    };
                    ctx.host
                        .title(p.uuid, &hplug::legacy(t), &hplug::legacy(s), fi, st, fo);
                }
                "ACTIONBAR" | "ACTION_BAR" => {
                    ctx.action_bar(p.uuid, &rawm);
                }
                _ => {
                    ctx.tell(p.uuid, &pref_m);
                }
            }
        }
        if sounds_on
            && pref(ctx, p.uuid, "sounds-enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true)
        {
            ctx.host.play_sound_to(
                p.uuid,
                &logic::sound_id(&sound_name),
                "master",
                None,
                vol as f32,
                pitch as f32,
            );
        }
    }
}

// ---------------- the tasks ----------------
fn sample_system() {
    if let Some((busy, total)) = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|t| t.lines().next().and_then(logic::parse_cpu))
    {
        let mut prev = lock(&CPU_PREV);
        if let Some((pb, pt)) = *prev {
            if total > pt {
                let v = (busy - pb) as f64 * 100.0 / (total - pt) as f64;
                let mut h = lock(&CPU);
                h.push_back(v);
                while h.len() > 3600 {
                    h.pop_front();
                }
            }
        }
        *prev = Some((busy, total));
    }
    if let Some(kb) = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| logic::kb_field(&t, "VmRSS"))
    {
        let mut h = lock(&RAM);
        h.push_back(kb as f64 / 1024.0);
        while h.len() > 3600 {
            h.pop_front();
        }
    }
}
fn current_tps(ctx: &Ctx) -> f64 {
    let (rate, mspt) = ctx.host.tick_stats();
    logic::tps(rate, mspt)
}
fn start_countdown(ctx: &Ctx) {
    COUNTDOWN.store(
        ci(&config(ctx), "auto-clear.interval-seconds", 300),
        Ordering::SeqCst,
    );
}
fn has_work(ctx: &mut Ctx, min: i64) -> bool {
    let mut p = Preview::default();
    perform_clear(ctx, "auto", Some(&mut p));
    p.matched as i64 >= min.max(1)
}
fn every_second(ctx: &mut Ctx) {
    ensure_imported(ctx);
    if STARTED_MS.load(Ordering::SeqCst) == 0 {
        STARTED_MS.store(now_ms(), Ordering::SeqCst);
    }
    sample_system();
    let c = config(ctx);
    // the mob spawn limiter's chunk counts
    if cb(&c, "optimizations.mob-spawn-limiter.enabled", true) {
        refresh_mob_counts(ctx);
    }
    performance_checks(ctx, &c);
    if !cb(&c, "auto-clear.enabled", true) {
        return;
    }
    let interval = ci(&c, "auto-clear.interval-seconds", 300);
    if COUNTDOWN.load(Ordering::SeqCst) < 0 {
        COUNTDOWN.store(interval, Ordering::SeqCst);
    }
    let now = COUNTDOWN.load(Ordering::SeqCst);
    let skip_empty = cb(&c, "auto-clear.skip-if-empty.enabled", false);
    let min_entities = ci(&c, "auto-clear.skip-if-empty.min-entities", 1);
    if now <= 0 {
        if skip_empty
            && cb(&c, "auto-clear.skip-if-empty.skip-clear", true)
            && !has_work(ctx, min_entities)
        {
            // skipped this cycle
        } else {
            perform_clear(ctx, "auto", None);
        }
        LAST_CLEAR_MS.store(now_ms(), Ordering::SeqCst);
        COUNTDOWN.store(interval, Ordering::SeqCst);
        return;
    }
    let marks: Vec<i64> = path(&c, "countdown-messages-at")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    if cb(&c, "messages.broadcast-enabled", false) && marks.contains(&now) {
        if skip_empty
            && cb(&c, "auto-clear.skip-if-empty.skip-countdown", true)
            && !has_work(ctx, min_entities)
        {
            COUNTDOWN.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let seconds = now.to_string();
        let formatted = logic::format_extended(now, &unit(ctx));
        let selected = if cb(&c, "messages.countdown-use-formatted-time", false) {
            formatted.clone()
        } else {
            seconds.clone()
        };
        notify_all(
            ctx,
            &c,
            "countdown",
            &[
                ("{time}", &selected),
                ("{seconds}", &seconds),
                ("{formatted_time}", &formatted),
            ],
        );
    }
    COUNTDOWN.fetch_sub(1, Ordering::SeqCst);
}
fn performance_checks(ctx: &mut Ctx, c: &Value) {
    let now = now_ms();
    let started = STARTED_MS.load(Ordering::SeqCst);
    if cb(c, "optimizations.performance-warnings.enabled", true) {
        let delay = ci(
            c,
            "optimizations.performance-warnings.startup-delay-seconds",
            120,
        ) as u64
            * 1000;
        let every = ci(
            c,
            "optimizations.performance-warnings.check-interval-seconds",
            60,
        )
        .max(1) as u64
            * 1000;
        let tick = (now / 1000) as u64;
        if now.saturating_sub(started) >= delay && tick % (every / 1000).max(1) == 0 {
            let tps = current_tps(ctx);
            if tps < cf(c, "optimizations.performance-warnings.tps-threshold", 18.0)
                && now.saturating_sub(LAST_TPS_WARN.load(Ordering::SeqCst)) >= 5000
            {
                LAST_TPS_WARN.store(now, Ordering::SeqCst);
                let line = msg(ctx, "warnings.tps", &[("{tps}", &logic::dec2(tps))]);
                for p in ctx.online() {
                    if p.permission >= 2
                        || ctx.has_perm(p.uuid, &p.name, "clearlag.warnings.receive")
                    {
                        ctx.tell(p.uuid, &line);
                    }
                }
                ctx.log(strip(&line));
            }
        }
    }
    if cb(c, "metrics-history.enabled", false) {
        let every = ci(c, "metrics-history.sample-interval-seconds", 30).max(1) as u64;
        if (now / 1000) % every == 0 {
            let (rate, mspt) = ctx.host.tick_stats();
            let ents: Vec<_> = all_entities(ctx);
            let items = ents.iter().filter(|e| e.kind == "minecraft:item").count() as u32;
            let mut h = lock(&HISTORY);
            h.push_back((now, logic::tps(rate, mspt), mspt, ents.len() as u32, items));
            let keep = ci(c, "metrics-history.retention-days", 14) as u64 * 86_400_000;
            while h.front().is_some_and(|s| now.saturating_sub(s.0) > keep) {
                h.pop_front();
            }
        }
    }
}
fn strip(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars().peekable();
    while let Some(ch) = it.next() {
        if ch == '§' {
            it.next();
        } else {
            o.push(ch);
        }
    }
    o
}

// ---------------- the mob spawn limiter ----------------
fn refresh_mob_counts(ctx: &mut Ctx) {
    let mut m: HashMap<(String, i32, i32), (u32, u32)> = HashMap::new();
    for e in all_entities(ctx) {
        if e.kind == "minecraft:player"
            || e.kind == "minecraft:item"
            || logic::clear_immune(&e.kind)
        {
            continue;
        }
        let hostile = logic::is_hostile(&e.kind);
        if !hostile && !is_living(ctx, e.id) {
            continue;
        }
        let key = (
            e.dim.clone(),
            (e.pos[0].floor() as i32) >> 4,
            (e.pos[2].floor() as i32) >> 4,
        );
        let n = m.entry(key).or_default();
        if hostile { n.0 += 1 } else { n.1 += 1 }
    }
    *lock(&MOBS) = Some(m);
}
fn on_join(ctx: &mut Ctx, e: &EntityJoin) -> bool {
    if e.loaded_from_disk {
        return false;
    }
    let c = config(ctx);
    if e.kind == "minecraft:item" {
        return false;
    }
    if e.kind != "minecraft:player"
        && !logic::clear_immune(&e.kind)
        && cb(&c, "optimizations.mob-spawn-limiter.enabled", true)
    {
        let hostile = logic::is_hostile(e.kind);
        if (hostile || is_living(ctx, e.entity)) && spawn_blocked(&c, e, hostile) {
            return true;
        }
    }
    false
}
fn spawn_blocked(c: &Value, e: &EntityJoin, hostile: bool) -> bool {
    let limit = if hostile {
        ci(
            c,
            "optimizations.mob-spawn-limiter.hostile-limit-per-4-chunks",
            30,
        )
    } else {
        ci(
            c,
            "optimizations.mob-spawn-limiter.passive-limit-per-4-chunks",
            20,
        )
    };
    if limit < 0 {
        return false;
    }
    let (cx, cz) = (
        (e.pos[0].floor() as i32) >> 4,
        (e.pos[2].floor() as i32) >> 4,
    );
    let mut g = lock(&MOBS);
    let m = g.get_or_insert_with(HashMap::new);
    let mut count = 0i64;
    for dx in -1..=1 {
        for dz in -1..=1 {
            if let Some(n) = m.get(&(e.dimension.to_owned(), cx + dx, cz + dz)) {
                count += i64::from(if hostile { n.0 } else { n.1 });
            }
        }
    }
    // Java counts the chunks before the new mob is added; the table is refreshed once a second, so it rarely holds it yet
    if count >= limit {
        return true;
    }
    let n = m.entry((e.dimension.to_owned(), cx, cz)).or_default();
    if hostile {
        n.0 += 1
    } else {
        n.1 += 1
    }
    false
}
fn on_death_record(ctx: &mut Ctx, _cause: Option<&str>) {
    if let Some(p) = ctx.try_player().cloned() {
        let mut d = lock(&DEATHS);
        d.push((p.dimension.clone(), p.position, now_ms()));
        let now = now_ms();
        d.retain(|x| now.saturating_sub(x.2) < 30_000);
    }
}
/// Items dropped within 3 blocks and 3 s of a player's death get `clearlag_death_<ms>` (Paper: item metadata).
fn on_item_join(ctx: &mut Ctx, e: &EntityJoin) -> bool {
    if e.kind != "minecraft:item" || e.loaded_from_disk {
        return false;
    }
    let now = now_ms();
    let near = lock(&DEATHS).iter().any(|(d, p, t)| {
        d == e.dimension
            && now.saturating_sub(*t) < 3000
            && (0..3).map(|k| (p[k] - e.pos[k]).powi(2)).sum::<f64>() <= 9.0
    });
    if near && cb(&config(ctx), "death-item-protection.enabled", true) {
        if let Some(r) = ctx.host.entity(e.entity) {
            ctx.host.entity_add_tag(r, &format!("clearlag_death_{now}"));
        }
    }
    false
}

// ---------------- commands ----------------
fn allowed(ctx: &Ctx, sub: &str) -> bool {
    match ctx.try_player() {
        None => true,
        Some(p) => {
            p.permission >= 2
                || ctx.has_perm(p.uuid, &p.name, "clearlag.all")
                || ctx.has_perm(p.uuid, &p.name, &format!("clearlag.{sub}"))
        }
    }
}
fn no_perm(ctx: &mut Ctx) {
    let m = pmsg(ctx, "errors.no-permission", &[]);
    ctx.reply(m);
}
fn usage(ctx: &mut Ctx, u: &str) {
    let m = pmsg(ctx, "errors.usage", &[("{usage}", u)]);
    ctx.reply(m);
}
fn onoff(b: bool) -> &'static str {
    if b { "§aON" } else { "§cOFF" }
}
fn preview_cmd(ctx: &mut Ctx, kind: &str) {
    let c = config(ctx);
    let top = ci(&c, "dry-run.preview-top-entries", 10).max(1) as usize;
    let t0 = std::time::Instant::now();
    let mut p = Preview::default();
    perform_clear(ctx, kind, Some(&mut p));
    let ms = t0.elapsed().as_millis().to_string();
    let header = msg(ctx, "commands.clear.preview.header", &[("{type}", kind)]);
    ctx.reply(header);
    if p.matched == 0 {
        let n = msg(ctx, "commands.clear.preview.nothing", &[]);
        ctx.reply(n);
    } else {
        let s = msg(
            ctx,
            "commands.clear.preview.summary",
            &[
                ("{count}", &(p.items + p.entities).to_string()),
                ("{items}", &p.items.to_string()),
                ("{entities}", &p.entities.to_string()),
                ("{matched}", &p.matched.to_string()),
                ("{ms}", &ms),
            ],
        );
        ctx.reply(s);
        let mut types: Vec<_> = p.by_type.iter().collect();
        types.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (i, (t, n)) in types.iter().take(top).enumerate() {
            let l = msg(
                ctx,
                "commands.clear.preview.line",
                &[
                    ("{rank}", &(i + 1).to_string()),
                    ("{type}", t),
                    ("{count}", &n.to_string()),
                ],
            );
            ctx.reply(l);
        }
        if types.len() > top {
            let more = msg(
                ctx,
                "commands.clear.preview.more",
                &[("{count}", &(types.len() - top).to_string())],
            );
            ctx.reply(more);
        }
        let worlds = p
            .by_world
            .iter()
            .map(|(w, n)| format!("{w}: {n}"))
            .collect::<Vec<_>>()
            .join(", ");
        let w = msg(
            ctx,
            "commands.clear.preview.worlds",
            &[("{worlds}", &worlds)],
        );
        ctx.reply(w);
    }
    let f = msg(ctx, "commands.clear.preview.footer", &[]);
    ctx.reply(f);
}
fn kill_mobs(ctx: &mut Ctx, which: &str) -> usize {
    let c = config(ctx);
    let mut n = 0;
    for e in all_entities(ctx) {
        if logic::clear_immune(&e.kind) || e.kind == "minecraft:item" || !is_living(ctx, e.id) {
            continue;
        }
        if mob_exclusion(ctx, &c, "kill-mobs.exclusions", &e).is_some() {
            continue;
        }
        let hostile = logic::is_hostile(&e.kind);
        let take = match which {
            "all" => true,
            "evil" => hostile,
            "good" => !hostile,
            _ => false,
        };
        if take && remove(ctx, &e) {
            n += 1;
        }
    }
    n
}
fn run(ctx: &mut Ctx, args: &Args) -> CmdResult {
    ensure_imported(ctx);
    let line = args.0.join(" ");
    let a: Vec<&str> = line.split_whitespace().collect();
    if a.is_empty() {
        if !allowed(ctx, "all") && ctx.try_player().is_some_and(|p| p.permission < 2) {
            no_perm(ctx);
            return Ok(());
        }
        let h = msg(ctx, "commands.help-header", &[]);
        ctx.reply(h);
        for l in msg_list(ctx, "commands.help-lines") {
            ctx.reply(l);
        }
        return Ok(());
    }
    let sub = a[0].to_lowercase();
    let perm_node = if sub == "bossbar" {
        "bossbar"
    } else {
        sub.as_str()
    };
    let known = [
        "clear",
        "history",
        "info",
        "killmobs",
        "reload",
        "gui",
        "web",
        "nextclear",
        "topworld",
        "cpu",
        "ram",
        "specs",
        "togglemessages",
        "bossbar",
        "snapshot",
        "profile",
        "chunkfinder",
        "togglesound",
        "togglemessage",
        "unloadchunk",
        "nuke",
        "validate",
        "timerules",
        "worldprofiles",
    ];
    if !known.contains(&sub.as_str()) {
        let m = pmsg(ctx, "errors.unknown-command", &[]);
        ctx.reply(m);
        return Ok(());
    }
    let c = config(ctx);
    let preview_flag = a.iter().any(|x| x.eq_ignore_ascii_case("--preview"));
    if sub == "clear" {
        let may = allowed(ctx, "clear");
        if !(may || preview_flag && allowed(ctx, "preview")) {
            no_perm(ctx);
            return Ok(());
        }
    } else if !allowed(ctx, perm_node) {
        no_perm(ctx);
        return Ok(());
    }
    let player = ctx.try_player().cloned();
    let need_player = |ctx: &mut Ctx| -> Option<hplug::Player> {
        if player.is_none() {
            let m = pmsg(ctx, "common.player-only", &[]);
            ctx.reply(m);
        }
        player.clone()
    };
    match sub.as_str() {
        "clear" => {
            let t = a.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
            if !["items", "entity", "all"].contains(&t.as_str()) {
                usage(ctx, "/clearlag clear <items/entity/all> [--preview]");
                return Ok(());
            }
            if preview_flag {
                preview_cmd(ctx, &t);
                return Ok(());
            }
            let n = perform_clear(ctx, &t, None);
            let m = pmsg(
                ctx,
                "commands.clear.success",
                &[("{count}", &n.to_string()), ("{type}", &t)],
            );
            ctx.reply(m);
        }
        "history" => history(ctx, &c, a.get(1).copied().unwrap_or("24h")),
        "info" => {
            for (k, r) in [
                ("header", vec![]),
                ("version", vec![("{version}", VERSION)]),
            ] {
                let m = msg(ctx, &format!("commands.info.{k}"), &r);
                ctx.reply(m);
            }
            let m = msg(ctx, "commands.info.author", &[("{author}", "fernsehheft")]);
            ctx.reply(m);
            let m = msg(ctx, "commands.info.website", &[("{website}", WEBSITE)]);
            ctx.reply(m);
            let on = cb(&c, "auto-clear.enabled", true);
            let status = msg(
                ctx,
                if on {
                    "commands.info.status-yes"
                } else {
                    "commands.info.status-no"
                },
                &[],
            );
            let m = msg(ctx, "commands.info.auto-clear", &[("{status}", &status)]);
            ctx.reply(m);
            let m = msg(
                ctx,
                "commands.info.interval",
                &[(
                    "{time}",
                    &ci(&c, "auto-clear.interval-seconds", 300).to_string(),
                )],
            );
            ctx.reply(m);
        }
        "killmobs" => {
            let Some(t) = a.get(1).map(|s| s.to_lowercase()) else {
                return Ok(usage(ctx, "/clearlag killmobs <evil/good/all>"));
            };
            let n = kill_mobs(ctx, &t);
            let m = pmsg(
                ctx,
                "commands.killmobs.success",
                &[("{count}", &n.to_string()), ("{type}", &t)],
            );
            ctx.reply(m);
        }
        "reload" => {
            // the stored config is the one in memory: nothing to re-read; restart the countdown as `reloadAll()` does
            start_countdown(ctx);
            let m = pmsg(ctx, "common.reload", &[]);
            ctx.reply(m);
        }
        "gui" => {
            if need_player(ctx).is_some() {
                dashboard(ctx);
            }
        }
        "web" => {
            let m = pmsg(ctx, "web.disabled", &[]);
            ctx.reply(m);
        }
        "profile" => {
            let m = if cb(&c, "profiler.enabled", true) {
                pmsg(ctx, "profiler.spark-missing", &[])
            } else {
                pmsg(ctx, "profiler.disabled", &[])
            };
            ctx.reply(m);
        }
        "nextclear" => {
            if !cb(&c, "auto-clear.enabled", true) {
                let m = pmsg(ctx, "commands.nextclear.disabled", &[]);
                ctx.reply(m);
            } else {
                let left = COUNTDOWN.load(Ordering::SeqCst);
                let m = if left <= 0 {
                    pmsg(ctx, "commands.nextclear.in-progress", &[])
                } else {
                    pmsg(
                        ctx,
                        "commands.nextclear.time-until",
                        &[("{time}", &logic::format_time(left))],
                    )
                };
                ctx.reply(m);
            }
        }
        "topworld" => {
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for d in ctx.host.levels() {
                counts.insert(world_name(&d), ctx.host.level_entities(&d).len());
            }
            let mut v: Vec<_> = counts.into_iter().collect();
            v.sort_by(|x, y| y.1.cmp(&x.1));
            let h = msg(ctx, "commands.topworld.header", &[]);
            ctx.reply(h);
            for (i, (w, n)) in v.iter().enumerate() {
                let l = msg(
                    ctx,
                    "commands.topworld.line",
                    &[
                        ("{rank}", &(i + 1).to_string()),
                        ("{world}", w),
                        ("{count}", &n.to_string()),
                    ],
                );
                ctx.reply(l);
            }
        }
        "cpu" | "ram" => {
            let hist = if sub == "cpu" {
                lock(&CPU).clone()
            } else {
                lock(&RAM).clone()
            };
            if hist.is_empty() {
                let m = pmsg(ctx, &format!("commands.{sub}.no-data"), &[]);
                ctx.reply(m);
                return Ok(());
            }
            let h = msg(ctx, &format!("commands.{sub}.header"), &[]);
            ctx.reply(h);
            if sub == "ram" {
                let total = std::fs::read_to_string("/proc/meminfo")
                    .ok()
                    .and_then(|t| logic::kb_field(&t, "MemTotal"))
                    .unwrap_or(0)
                    / 1024;
                let m = msg(
                    ctx,
                    "commands.ram.total",
                    &[("{total}", &total.to_string())],
                );
                ctx.reply(m);
            }
            for (label, secs) in [
                ("1 min", 60),
                ("5 min", 300),
                ("10 min", 600),
                ("30 min", 1800),
                ("60 min", 3600),
            ] {
                let m = msg(
                    ctx,
                    &format!("commands.{sub}.line"),
                    &[("{time}", label), ("{value}", &logic::average(&hist, secs))],
                );
                ctx.reply(m);
            }
        }
        "specs" => {
            let h = msg(ctx, "commands.specs.header", &[]);
            ctx.reply(h);
            let m = msg(
                ctx,
                "commands.specs.tps",
                &[("{tps}", &logic::dec2(current_tps(ctx)))],
            );
            ctx.reply(m);
            let (cpu, ram) = (lock(&CPU).clone(), lock(&RAM).clone());
            let none = msg(ctx, "commands.specs.no-data", &[]);
            let cv = if cpu.is_empty() {
                none.clone()
            } else {
                format!("{}%", logic::average(&cpu, 60))
            };
            let rv = if ram.is_empty() {
                none
            } else {
                format!("{} MB", logic::average(&ram, 60))
            };
            let m = msg(ctx, "commands.specs.cpu", &[("{value}", &cv)]);
            ctx.reply(m);
            let m = msg(ctx, "commands.specs.ram", &[("{value}", &rv)]);
            ctx.reply(m);
            let up = now_ms().saturating_sub(STARTED_MS.load(Ordering::SeqCst)) / 1000;
            let m = msg(
                ctx,
                "commands.specs.uptime",
                &[("{value}", &logic::format_extended(up as i64, &unit(ctx)))],
            );
            ctx.reply(m);
        }
        "togglemessages" | "togglesound" => {
            if sub == "togglesound" && !cb(&c, "sounds.countdown-enabled", false) {
                let m = pmsg(
                    ctx,
                    "errors.feature-disabled",
                    &[("{feature}", "countdown sounds")],
                );
                ctx.reply(m);
                return Ok(());
            }
            let Some(p) = need_player(ctx) else {
                return Ok(());
            };
            let key = if sub == "togglemessages" {
                "messages-enabled"
            } else {
                "sounds-enabled"
            };
            let now = !pref(ctx, p.uuid, key)
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            set_pref(ctx, p.uuid, key, j!(now));
            let m = pmsg(
                ctx,
                &format!(
                    "commands.{sub}.{}",
                    if now { "enabled" } else { "disabled" }
                ),
                &[],
            );
            ctx.reply(m);
        }
        "togglemessage" => {
            let Some(p) = need_player(ctx) else {
                return Ok(());
            };
            let cur = pref(ctx, p.uuid, "message-location")
                .and_then(|v| v.as_str().map(str::to_uppercase))
                .unwrap_or_else(|| cs(&c, "messages.default-location", "CHAT").to_uppercase());
            let order = ["CHAT", "TITLE", "ACTIONBAR"];
            let next = order[(order.iter().position(|x| *x == cur).unwrap_or(0) + 1) % 3];
            set_pref(ctx, p.uuid, "message-location", j!(next));
            let m = pmsg(
                ctx,
                "commands.togglemessage.changed",
                &[("{location}", next)],
            );
            ctx.reply(m);
        }
        "bossbar" => {
            if need_player(ctx).is_some() {
                ctx.reply("§cBossBar is not available on Horizon (no boss bar API in the engine).");
            }
        }
        "snapshot" => {
            let who = ctx.sender_name();
            snapshot(ctx, &format!("Manually triggered by {who}"));
            let m = pmsg(ctx, "commands.snapshot.success", &[]);
            ctx.reply(m);
        }
        "chunkfinder" => {
            let Some(arg) = a.get(1) else {
                return Ok(usage(ctx, "/clearlag chunkfinder <count>"));
            };
            let Ok(n) = arg.parse::<i64>() else {
                let m = pmsg(ctx, "errors.must-be-number", &[("{value}", arg)]);
                ctx.reply(m);
                return Ok(());
            };
            if n <= 0 {
                let m = pmsg(ctx, "errors.must-be-positive", &[("{value}", arg)]);
                ctx.reply(m);
                return Ok(());
            }
            let ents: Vec<(String, [f64; 3])> = all_entities(ctx)
                .into_iter()
                .filter(|e| e.kind != "minecraft:player")
                .map(|e| (world_name(&e.dim), e.pos))
                .collect();
            let top = logic::top_chunks(&ents, n as usize);
            let h = msg(
                ctx,
                "commands.chunkfinder.header",
                &[("{count}", &top.len().to_string())],
            );
            ctx.reply(h);
            if top.is_empty() {
                let m = msg(ctx, "commands.chunkfinder.no-chunks", &[]);
                ctx.reply(m);
            }
            for (i, (w, x, z, cnt)) in top.iter().enumerate() {
                let m = msg(
                    ctx,
                    "commands.chunkfinder.line",
                    &[
                        ("{rank}", &(i + 1).to_string()),
                        ("{world}", w),
                        ("{x}", &x.to_string()),
                        ("{z}", &z.to_string()),
                        ("{count}", &cnt.to_string()),
                    ],
                );
                ctx.reply(m);
            }
        }
        "unloadchunk" => {
            if a.len() < 4 {
                return Ok(usage(ctx, "/clearlag unloadchunk <world> <x> <z>"));
            }
            let known_world = ctx
                .host
                .levels()
                .iter()
                .any(|d| world_name(d).eq_ignore_ascii_case(a[1]));
            if !known_world {
                let m = pmsg(ctx, "errors.world-not-found", &[("{world}", a[1])]);
                ctx.reply(m);
                return Ok(());
            }
            if a[2].parse::<i32>().is_err() || a[3].parse::<i32>().is_err() {
                let m = pmsg(
                    ctx,
                    "errors.must-be-number",
                    &[("{value}", &format!("{} or {}", a[2], a[3]))],
                );
                ctx.reply(m);
                return Ok(());
            }
            // Horizon unloads chunks itself (ticket levels): a plugin cannot force it
            let m = pmsg(ctx, "commands.unloadchunk.fail", &[]);
            ctx.reply(m);
        }
        "nuke" => {
            let Some(p) = need_player(ctx) else {
                return Ok(());
            };
            let mut radius = 20.0;
            if let Some(r) = a.get(1) {
                match r.parse::<f64>() {
                    Ok(v) if v > 0.0 => radius = v,
                    Ok(_) => {
                        let m = pmsg(ctx, "errors.must-be-positive", &[("{value}", r)]);
                        ctx.reply(m);
                        return Ok(());
                    }
                    Err(_) => {
                        let m = pmsg(ctx, "errors.must-be-number", &[("{value}", r)]);
                        ctx.reply(m);
                        return Ok(());
                    }
                }
            }
            let mut n = 0;
            for e in all_entities(ctx) {
                if e.dim != p.dimension
                    || e.kind == "minecraft:player"
                    || !logic::in_box(p.position, e.pos, radius)
                {
                    continue;
                }
                let protected = matches!(
                    e.kind.as_str(),
                    "minecraft:interaction" | "minecraft:marker" | "minecraft:mannequin"
                ) || e.kind.ends_with("_display");
                if !protected && remove(ctx, &e) {
                    n += 1;
                }
            }
            let m = pmsg(
                ctx,
                "commands.nuke.success",
                &[
                    ("{count}", &n.to_string()),
                    ("{radius}", &format!("{radius:?}")),
                ],
            );
            ctx.reply(m);
        }
        "validate" => {
            let w = validate(&c);
            if w.is_empty() {
                let m = pmsg(ctx, "commands.validate.ok", &[]);
                ctx.reply(m);
            } else {
                let m = pmsg(
                    ctx,
                    "commands.validate.found",
                    &[("{count}", &w.len().to_string())],
                );
                ctx.reply(m);
                for x in &w {
                    ctx.reply(format!("§e- {x}"));
                    ctx.log(format!("config warning: {x}"));
                }
                let m = pmsg(ctx, "commands.validate.console", &[]);
                ctx.reply(m);
            }
        }
        "timerules" => {
            let on = cb(&c, "auto-clear.time-rules.enabled", false);
            let ev = cb(&c, "auto-clear.time-rules.event.enabled", false);
            match a.get(1).map(|s| s.to_lowercase()).as_deref() {
                None | Some("status") => {
                    ctx.reply(format!("§eTime rules: {}", onoff(on)));
                    ctx.reply(format!("§eEvent mode: {}", onoff(ev)));
                }
                Some(x @ ("on" | "off")) => {
                    set_config_path(ctx, "auto-clear.time-rules.enabled", j!(x == "on"))?;
                    ctx.reply(format!("§aTime rules set to {}.", x.to_uppercase()));
                }
                Some(x @ ("eventon" | "eventoff")) => {
                    set_config_path(
                        ctx,
                        "auto-clear.time-rules.event.enabled",
                        j!(x == "eventon"),
                    )?;
                    ctx.reply(format!(
                        "§aTime-rule event mode set to {}.",
                        if x == "eventon" { "ON" } else { "OFF" }
                    ));
                }
                _ => ctx.reply("§cUsage: /clearlag timerules <status|on|off|eventon|eventoff>"),
            }
        }
        "worldprofiles" => {
            let on = cb(&c, "auto-clear.per-world-profiles.enabled", false);
            match a.get(1).map(|s| s.to_lowercase()).as_deref() {
                None | Some("status") => {
                    ctx.reply(format!("§ePer-world profiles: {}", onoff(on)));
                    ctx.reply("§7Usage: /clearlag worldprofiles <on|off|status>");
                    ctx.reply("§7Usage: /clearlag worldprofiles world <world> <on|off|status>");
                }
                Some(x @ ("on" | "off")) => {
                    set_config_path(ctx, "auto-clear.per-world-profiles.enabled", j!(x == "on"))?;
                    ctx.reply(format!("§aPer-world profiles set to {}.", x.to_uppercase()));
                }
                Some("world") => {
                    if a.len() < 4 {
                        ctx.reply("§cUsage: /clearlag worldprofiles world <world> <on|off|status>");
                        return Ok(());
                    }
                    let key = a[2].to_lowercase();
                    let p = format!("auto-clear.per-world-profiles.worlds.{key}.enabled");
                    match a[3].to_lowercase().as_str() {
                        "status" => ctx.reply(format!("§eProfile for {}: {}", a[2], onoff(cb(&c, &p, true)))),
                        x @ ("on" | "off") => {
                            set_config_path(ctx, &p, j!(x == "on"))?;
                            ctx.reply(format!("§aProfile for {} set to {}.", a[2], x.to_uppercase()));
                        }
                        _ => ctx.reply("§cUsage: /clearlag worldprofiles world <world> <on|off|status>"),
                    }
                }
                _ => ctx.reply("§cUsage: /clearlag worldprofiles <status|on|off> | /clearlag worldprofiles world <world> <status|on|off>"),
            }
        }
        _ => {}
    }
    Ok(())
}
/// `/clearlag gui` has no chest menu here: the dashboard's numbers as chat lines.
fn dashboard(ctx: &mut Ctx) {
    let (items, mobs, total) = {
        let ents = all_entities(ctx);
        let items = ents.iter().filter(|e| e.kind == "minecraft:item").count();
        let mobs = ents
            .iter()
            .filter(|e| {
                e.kind != "minecraft:item" && e.kind != "minecraft:player" && is_living(ctx, e.id)
            })
            .count();
        (items, mobs, ents.len())
    };
    ctx.reply(msg(ctx, "gui.title-main", &[]));
    ctx.reply(format!("§aTPS: §f{}", logic::dec2(current_tps(ctx))));
    ctx.reply(format!("§bPlayers: §f{}", ctx.online().len()));
    ctx.reply(format!("§bEntities: §f{total}"));
    ctx.reply(format!("§bDropped items: §f{items}"));
    ctx.reply(format!("§bMobs: §f{mobs}"));
    let left = COUNTDOWN.load(Ordering::SeqCst);
    ctx.reply(format!(
        "§eNext auto-clear: §f{}",
        if left > 0 {
            logic::format_time(left)
        } else {
            "off".into()
        }
    ));
}
fn snapshot(ctx: &mut Ctx, reason: &str) {
    let ents = all_entities(ctx);
    let top = logic::top_chunks(
        &ents
            .iter()
            .map(|e| (world_name(&e.dim), e.pos))
            .collect::<Vec<_>>(),
        5,
    );
    let mut s = format!(
        "Lag snapshot ({reason})\nTPS {}\nEntities {}\nPlayers {}\n",
        logic::dec2(current_tps(ctx)),
        ents.len(),
        ctx.online().len()
    );
    for (w, x, z, n) in top {
        s += &format!("  chunk {w} [{x}, {z}]: {n} entities\n");
    }
    write_log(ctx, &s.replace('\n', " | "));
    LAST_SNAPSHOT.store(now_ms(), Ordering::SeqCst);
}
fn history(ctx: &mut Ctx, c: &Value, window: &str) {
    if !cb(c, "metrics-history.enabled", false) {
        let m = pmsg(ctx, "commands.history.no-data", &[]);
        ctx.reply(m);
        return;
    }
    let secs: u64 = {
        let (n, u) = window.split_at(window.len().saturating_sub(1));
        n.parse::<u64>().unwrap_or(24)
            * match u {
                "m" => 60,
                "h" => 3600,
                "d" => 86400,
                _ => 3600,
            }
    };
    let now = now_ms();
    let h = lock(&HISTORY).clone();
    let s: Vec<_> = h
        .iter()
        .filter(|x| now.saturating_sub(x.0) <= secs * 1000)
        .collect();
    let q = msg(ctx, "commands.history.querying", &[("{window}", window)]);
    ctx.reply(q);
    let head = msg(ctx, "commands.history.header", &[("{window}", window)]);
    ctx.reply(head);
    if s.is_empty() {
        let m = msg(ctx, "commands.history.no-data", &[]);
        ctx.reply(m);
        return;
    }
    let n = s.len() as f64;
    let avg = |f: &dyn Fn(&&(u64, f64, f64, u32, u32)) -> f64| s.iter().map(f).sum::<f64>() / n;
    let min_tps = s.iter().map(|x| x.1).fold(f64::MAX, f64::min);
    let m = msg(
        ctx,
        "commands.history.samples",
        &[
            ("{samples}", &s.len().to_string()),
            ("{from}", &(s[0].0 / 1000).to_string()),
            ("{to}", &(s[s.len() - 1].0 / 1000).to_string()),
        ],
    );
    ctx.reply(m);
    let m = msg(
        ctx,
        "commands.history.tps",
        &[
            ("{avg}", &logic::dec2(avg(&|x| x.1))),
            ("{min}", &logic::dec2(min_tps)),
        ],
    );
    ctx.reply(m);
    let max_ms = s.iter().map(|x| x.2).fold(0.0, f64::max);
    let m = msg(
        ctx,
        "commands.history.mspt",
        &[
            ("{avg}", &logic::dec2(avg(&|x| x.2))),
            ("{max}", &logic::dec2(max_ms)),
        ],
    );
    ctx.reply(m);
    let max_e = s.iter().map(|x| x.3).max().unwrap_or(0);
    let max_i = s.iter().map(|x| x.4).max().unwrap_or(0);
    let m = msg(
        ctx,
        "commands.history.entities",
        &[
            ("{avg}", &logic::dec2(avg(&|x| f64::from(x.3)))),
            ("{max}", &max_e.to_string()),
            ("{items_avg}", &logic::dec2(avg(&|x| f64::from(x.4)))),
            ("{items_max}", &max_i.to_string()),
        ],
    );
    ctx.reply(m);
}
/// `validateConfigAndCollectWarnings` (the checks that matter here).
pub fn validate(c: &Value) -> Vec<String> {
    let mut w = Vec::new();
    if ci(c, "auto-clear.interval-seconds", 300) <= 0 {
        w.push("auto-clear.interval-seconds must be a positive number".to_owned());
    }
    for p in [
        "auto-clear.excluded-items",
        "auto-clear.excluded-entities",
        "countdown-messages-at",
    ] {
        if let Some(v) = path(c, p) {
            if !v.is_array() {
                w.push(format!("{p} must be a list"));
            }
        }
    }
    if let Some(a) = path(c, "countdown-messages-at").and_then(|v| v.as_array()) {
        if a.iter().any(|x| x.as_i64().is_none_or(|n| n <= 0)) {
            w.push("countdown-messages-at must only contain positive numbers".to_owned());
        }
    }
    for p in [
        "optimizations.mob-spawn-limiter.hostile-limit-per-4-chunks",
        "optimizations.mob-spawn-limiter.passive-limit-per-4-chunks",
    ] {
        if ci(c, p, 0) < -1 {
            w.push(format!("{p} must be -1 (off) or higher"));
        }
    }
    if let Some(n) = path(c, "auto-clear.time-rules.day-start-tick").and_then(|v| v.as_i64()) {
        if !(0..24000).contains(&n) {
            w.push("auto-clear.time-rules.day-start-tick must be between 0 and 23999".to_owned());
        }
    }
    let loc = cs(c, "messages.default-location", "CHAT").to_uppercase();
    if !["CHAT", "TITLE", "ACTIONBAR"].contains(&loc.as_str()) {
        w.push("messages.default-location must be CHAT, TITLE or ACTIONBAR".to_owned());
    }
    w
}

pub fn plugin() -> Plugin {
    Plugin::new("clearlagg")
        .command("clearlag [args:text]", 0, run)
        .alias("cl")
        .on_join(|ctx| ensure_imported(ctx))
        .on_death(on_death_record)
        .on_entity_join(|ctx, e| on_item_join(ctx, e) | on_join(ctx, e))
        .every(20, every_second)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn live() -> Value {
        let mut c = defaults(DEFAULT_CONFIG);
        merge(
            &mut c,
            &serde_yaml::from_str::<Value>(include_str!("../testdata/live-config.yml")).unwrap(),
        );
        c
    }
    #[test]
    fn live_config_reads_through_the_helpers() {
        let c = live();
        assert!(cb(&c, "auto-clear.enabled", false));
        assert_eq!(ci(&c, "auto-clear.interval-seconds", 0), 300);
        assert!(
            cl(&c, "auto-clear.excluded-items").contains(&"minecraft:netherite_ingot".to_owned())
        );
        assert!(cl(&c, "auto-clear.excluded-entities").contains(&"minecraft:cow".to_owned()));
        assert!(!cb(&c, "messages.broadcast-enabled", true));
        assert_eq!(
            ci(
                &c,
                "optimizations.mob-spawn-limiter.hostile-limit-per-4-chunks",
                0
            ),
            30
        );
        assert_eq!(
            path(&c, "countdown-messages-at")
                .and_then(|v| v.as_array())
                .map(|a| a.len()),
            Some(13)
        );
    }
    #[test]
    fn default_config_validates_clean_and_bad_values_warn() {
        assert!(validate(&live()).is_empty());
        let mut bad = live();
        merge(
            &mut bad,
            &j!({"auto-clear": {"interval-seconds": 0}, "messages": {"default-location": "SKY"}}),
        );
        assert_eq!(validate(&bad).len(), 2);
    }
    #[test]
    fn messages_resolve_with_prefix_and_replacements() {
        let m = defaults(DEFAULT_MESSAGES);
        assert_eq!(
            m["commands"]["clear"]["success"],
            "&aRemoved {count} entities of type {type}."
        );
        assert_eq!(m["prefix"], "&e[ClearLag] &r");
    }
    #[test]
    fn spawn_limit_counts_the_three_by_three_chunks() {
        let c = live();
        *lock(&MOBS) = Some(HashMap::from([
            (("minecraft:overworld".to_owned(), 0, 0), (29, 0)),
            (("minecraft:overworld".to_owned(), 1, 1), (3, 0)),
        ]));
        let e = |x: f64| EntityJoin {
            dimension: "minecraft:overworld",
            entity: 1,
            kind: "minecraft:zombie",
            pos: [x, 64.0, 0.0],
            loaded_from_disk: false,
        };
        // 32 hostile around chunk (0,0) >= 30
        assert!(spawn_blocked(&c, &e(5.0), true));
        // far away: nothing counted
        assert!(!spawn_blocked(&c, &e(400.0), true));
    }
}
