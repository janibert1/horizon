//! Port of AntiSeedCracker 3.5.0.2 (me.sunsetrqsv.antiseedcracker, SunsetRQ7_): keeps the world seed from leaking.
//! What the jar does and how it is covered here (details and evidence in docs/lanes/antiseedcracker.md):
//!
//! | jar | Horizon |
//! |---|---|
//! | JOIN_GAME / RESPAWN packets carry a fake hashed seed per player, rotated every `interval_seconds` | engine hook `lan::hashed_seed` (login, respawn and level-change packets share `Hub::spawn_info`), `set_hashed_seed_provider` |
//! | `/seed`, `/getseed`, `/worldseed`, `extra_blocked_commands`, also inside `/execute ... run`, namespaced | `on_command_line` (players); the console is not filtered |
//! | `/locate` answers a fake place (fake stronghold; other structures `max_offset/4 .. max_offset` away) | `on_command_line` |
//! | eyes of ender fly to a per-player fake stronghold (`fake_stronghold_min/max_distance`) | engine hook `hashed_seed::eye_target` in `throw_ender_eye` (no 8 degree jitter) |
//! | End spike caps moved, End city magenta glass -> purpur | `every` on the End level, `chunk_load(new)` + `edit_blocks` |
//! | seed integrity monitor, command probing monitor, audit database | `every`, `on_command_line`, `events.jsonl` instead of SQLite |
//! | slime chunk obfuscation (off in the live config), structure recon monitor, treasure map scrambling | not ported (no hook); see the doc |
//! | `/asc reload|toggle|status|stats|info|help`, permissions `antiseedcracker.admin(.status|.manage)` | `/asc` (op level 2) |
mod yaml;

use hplug::json::{self, Map, Value, json as j};
use hplug::{Args, CmdResult, Ctx, Plugin, now_ms};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

const DEFAULT_CONFIG: &str = include_str!("../defaults/config.yml");

// ---------------- pure helpers ----------------
/// `CommandUtil.normalizeRoot`: no slash, no `namespace:` prefix of the first word, lowercase.
pub fn normalize_root(s: &str) -> String {
    let mut t = s.trim();
    if let Some(r) = t.strip_prefix('/') {
        t = r;
    }
    let sp = t.find(' ');
    let co = t.find(':');
    let t = match (co, sp) {
        (Some(c), None) => &t[c + 1..],
        (Some(c), Some(s)) if c < s => &t[c + 1..],
        _ => t,
    };
    t.trim().to_lowercase()
}
fn starts_with_word(s: &str, w: &str) -> bool {
    s.starts_with(w)
        && (s.len() == w.len() || s[w.len()..].chars().next().is_some_and(char::is_whitespace))
}
/// Index of a top-level `run` word (outside `[...]` and `{...}`).
fn find_top_level_run(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 0i32;
    for i in 0..b.len() {
        match b[i] {
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth = (depth - 1).max(0),
            b'r' if depth == 0 && s[i..].starts_with("run") => {
                let before = i == 0 || b[i - 1].is_ascii_whitespace();
                let after = i + 3 == b.len() || b[i + 3].is_ascii_whitespace();
                if before && after {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}
/// `CommandUtil.resolveExecuteTarget`: the command an `/execute ... run <cmd>` chain ends in (up to 16 deep).
pub fn resolve_execute_target(s: &str) -> Option<String> {
    let mut cur = s.to_owned();
    for i in 0..16 {
        if !starts_with_word(&cur, "execute") {
            return if i == 0 { None } else { Some(cur) };
        }
        let Some(r) = find_top_level_run(&cur) else {
            return if i == 0 { None } else { Some(cur) };
        };
        cur = normalize_root(&cur[r + 3..]);
    }
    Some(cur)
}
fn is_seed_root(s: &str) -> bool {
    ["seed", "getseed", "worldseed"]
        .iter()
        .any(|c| s == *c || s.starts_with(&format!("{c} ")))
}
/// `CommandProtectionListener.isBlocked`.
pub fn is_blocked(line: &str, extra: &[String]) -> bool {
    let root = normalize_root(line);
    let extra_root =
        |r: &str| extra.contains(&r.split_whitespace().next().unwrap_or("").to_owned());
    if is_seed_root(&root) || extra_root(&root) {
        return true;
    }
    if starts_with_word(&root, "execute")
        && let Some(t) = resolve_execute_target(&root)
    {
        return is_seed_root(&t) || extra_root(&t);
    }
    false
}
/// `PlayerSessionListener.resolveLocateCommand`: the locate command line itself or the one an `/execute` ends in.
pub fn resolve_locate(root: &str) -> Option<String> {
    let is_locate = |s: &str| {
        let mut w = s.split_whitespace();
        let ok_name = w.next().is_some_and(|f| {
            f.eq_ignore_ascii_case("locate") || f.eq_ignore_ascii_case("minecraft:locate")
        });
        // `^/?(?:minecraft:)?locate(?:\s+(\w+))?(?:\s+([\w:]+))?\s*$`: at most two argument words
        let rest: Vec<&str> = w.collect();
        ok_name
            && rest.len() <= 2
            && rest.iter().enumerate().all(|(i, a)| {
                a.chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || (i == 1 && c == ':'))
            })
    };
    if is_locate(root) {
        return Some(root.to_owned());
    }
    if starts_with_word(root, "execute")
        && let Some(t) = resolve_execute_target(root)
        && is_locate(&t)
    {
        return Some(t);
    }
    None
}
/// `extractStructureArg`.
pub fn locate_arg(cmd: &str) -> String {
    let parts: Vec<&str> = cmd.trim_start_matches('/').split_whitespace().collect();
    let mut n = 1;
    if parts.len() > n && matches!(parts[n].to_lowercase().as_str(), "structure" | "biome") {
        n = 2;
    }
    parts
        .get(n)
        .map(|s| s.to_lowercase())
        .unwrap_or_else(|| "minecraft:stronghold".into())
}
/// `formatStructureName`: `minecraft:ocean_monument` -> `Ocean Monument`.
pub fn format_structure(id: &str) -> String {
    let name = id.split_once(':').map(|x| x.1).unwrap_or(id);
    name.split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}
/// The End spike caps' new heights: the vanilla heights shuffled (Fisher-Yates, `next(n)` is the dice).
pub fn shuffled_heights(mut next: impl FnMut(usize) -> usize) -> [i32; 10] {
    let mut h = [76, 79, 82, 85, 88, 91, 94, 97, 100, 103];
    for i in (1..h.len()).rev() {
        h.swap(i, next(i + 1));
    }
    h
}
/// Where spike `i`'s cap is: `(round(42 cos a), round(42 sin a))`, `a = i * 2 pi / 10`, Java `Math.round`.
pub fn pillar_xz(i: usize) -> (i32, i32) {
    let a = i as f64 * 0.6283185307179586;
    let r = |v: f64| (v + 0.5).floor() as i32;
    (r(42.0 * a.cos()), r(42.0 * a.sin()))
}

// ---------------- randomness ----------------
fn rand_u64() -> u64 {
    let mut b = [0u8; 8];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom")
        && f.read_exact(&mut b).is_ok()
    {
        return u64::from_le_bytes(b);
    }
    // no urandom: clock, address of a stack variable and a counter, mixed
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let mut x = now_ms().wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ N.fetch_add(0x1234_5678_9abc_def1, Relaxed)
        ^ (&b as *const _ as u64);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}
fn rand_below(n: usize) -> usize {
    (rand_u64() % n.max(1) as u64) as usize
}
fn rand_f64() -> f64 {
    (rand_u64() >> 11) as f64 / (1u64 << 53) as f64
}

// ---------------- state ----------------
#[derive(Default)]
struct Players {
    seeds: HashMap<u128, i64>,
    stronghold: HashMap<u128, [i32; 3]>,
    structures: HashMap<u128, HashMap<String, [i32; 2]>>,
    probing: HashMap<u128, VecDeque<u64>>,
}
static PLAYERS: Mutex<Option<Players>> = Mutex::new(None);
fn players<R>(f: impl FnOnce(&mut Players) -> R) -> R {
    f(PLAYERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Players::default))
}
static INTERCEPT: AtomicBool = AtomicBool::new(true);
static EYE: AtomicBool = AtomicBool::new(true);
static MIN_MAX: Mutex<(i32, i32)> = Mutex::new((800, 4000));
static ENDCITY_QUEUE: Mutex<VecDeque<([i32; 2], u32)>> = Mutex::new(VecDeque::new());
static FIRST_SEEN_SEED: OnceLock<Mutex<Option<i64>>> = OnceLock::new();

fn fake_seed(uuid: u128) -> i64 {
    players(|p| *p.seeds.entry(uuid).or_insert_with(|| rand_u64() as i64))
}
fn fake_stronghold(uuid: u128) -> [i32; 3] {
    let (lo, hi) = *MIN_MAX.lock().unwrap_or_else(|e| e.into_inner());
    players(|p| {
        *p.stronghold.entry(uuid).or_insert_with(|| {
            let a = rand_f64() * 2.0 * std::f64::consts::PI;
            let d = lo + rand_below((hi - lo + 1).max(1) as usize) as i32;
            // y between the Overworld floor + 8 and 72 above it, as the jar draws it
            let y = -64 + 8 + rand_below(72) as i32;
            [
                (a.cos() * d as f64).round() as i32,
                y,
                (a.sin() * d as f64).round() as i32,
            ]
        })
    })
}

// ---------------- config ----------------
fn ensure_imported(ctx: &mut Ctx) {
    if ctx.get("config").is_some() {
        return;
    }
    let live = ctx.server_dir().and_then(|d| {
        std::fs::read_to_string(d.join("plugins").join("AntiSeedCracker").join("config.yml")).ok()
    });
    let from_live = live.is_some();
    let cfg = yaml::parse(&live.unwrap_or_else(|| DEFAULT_CONFIG.to_owned()));
    let _ = ctx.set("config", cfg);
    ctx.log(format!(
        "first start: configuration {}",
        if from_live {
            "imported from plugins/AntiSeedCracker/config.yml"
        } else {
            "created from the defaults"
        }
    ));
}
fn config(ctx: &Ctx) -> Value {
    ctx.get("config")
        .unwrap_or_else(|| yaml::parse(DEFAULT_CONFIG))
}
fn at<'a>(c: &'a Value, path: &str) -> &'a Value {
    path.split('.').fold(c, |v, k| &v[k])
}
fn flag(c: &Value, path: &str, default: bool) -> bool {
    at(c, path).as_bool().unwrap_or(default)
}
fn int(c: &Value, path: &str, default: i64) -> i64 {
    at(c, path).as_i64().unwrap_or(default)
}
fn strings(c: &Value, path: &str) -> Vec<String> {
    at(c, path)
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
fn extra_blocked(c: &Value) -> Vec<String> {
    strings(c, "extra_blocked_commands")
        .into_iter()
        .map(|s| s.to_lowercase())
        .collect()
}
fn legacy(s: &str) -> String {
    s.replace('&', "§")
}
fn refresh(ctx: &Ctx) {
    let c = config(ctx);
    INTERCEPT.store(
        flag(&c, "seed_obfuscation.intercept_login", true)
            || flag(&c, "seed_obfuscation.intercept_respawn", true),
        Relaxed,
    );
    EYE.store(flag(&c, "eye_of_ender_protection.enabled", true), Relaxed);
    let lo = int(
        &c,
        "eye_of_ender_protection.fake_stronghold_min_distance",
        800,
    )
    .max(100) as i32;
    let hi = (int(
        &c,
        "eye_of_ender_protection.fake_stronghold_max_distance",
        4000,
    ) as i32)
        .max(lo + 100);
    *MIN_MAX.lock().unwrap_or_else(|e| e.into_inner()) = (lo, hi);
}

// ---------------- audit log ----------------
fn log_path(ctx: &Ctx) -> Option<std::path::PathBuf> {
    Some(
        ctx.host
            .config_dir()
            .ok()?
            .join("hplug")
            .join("antiseedcracker")
            .join("events.jsonl"),
    )
}
fn log_event(ctx: &Ctx, kind: &str, uuid: u128, name: &str, world: &str, detail: &str) {
    let c = config(ctx);
    if !flag(&c, "database.enabled", true) || !flag(&c, "database.log_events", true) {
        return;
    }
    let Some(p) = log_path(ctx) else { return };
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let line = j!({"ts": now_ms(), "type": kind, "uuid": hplug::uuid_dashed(uuid), "name": name, "world": world, "detail": detail}).to_string();
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = writeln!(f, "{line}");
    }
}
/// `pruneOldEvents`: drop lines older than `days`.
fn prune(ctx: &Ctx, days: i64) {
    let Some(p) = log_path(ctx) else { return };
    let Ok(t) = std::fs::read_to_string(&p) else {
        return;
    };
    let cutoff = now_ms() as i64 - days * 86_400_000;
    let kept: Vec<&str> = t
        .lines()
        .filter(|l| {
            json::from_str::<Value>(l)
                .ok()
                .and_then(|v| v["ts"].as_i64())
                .is_none_or(|ts| ts >= cutoff)
        })
        .collect();
    if kept.len() != t.lines().count() {
        let _ = std::fs::write(
            &p,
            kept.join("\n") + if kept.is_empty() { "" } else { "\n" },
        );
    }
}
fn stats(ctx: &Ctx) -> Vec<(String, u64)> {
    let Some(p) = log_path(ctx) else {
        return vec![];
    };
    let Ok(t) = std::fs::read_to_string(p) else {
        return vec![];
    };
    let mut m: std::collections::BTreeMap<String, u64> = Default::default();
    for l in t.lines() {
        if let Some(k) = json::from_str::<Value>(l)
            .ok()
            .and_then(|v| v["type"].as_str().map(str::to_owned))
        {
            *m.entry(k).or_default() += 1;
        }
    }
    m.into_iter().collect()
}

// ---------------- command filter ----------------
fn on_line(ctx: &mut Ctx, name: &str, line: &str) -> Option<String> {
    let uuid = ctx.player_uuid()?;
    let c = config(ctx);
    let world = ctx
        .try_player()
        .map(|p| p.dimension.clone())
        .unwrap_or_default();
    if is_blocked(line, &extra_blocked(&c)) {
        log_event(ctx, "SEED_COMMAND_BLOCKED", uuid, name, &world, line.trim());
        ctx.log(format!(
            "[AntiSeedCracker] Seed command blocked for player {name}: {}",
            line.trim()
        ));
        record_probing(ctx, &c, uuid, name, &world);
        return Some(legacy(
            at(&c, "messages.seed_blocked_player")
                .as_str()
                .unwrap_or("&c[AntiSeedCracker] Access to world seed information is restricted."),
        ));
    }
    if flag(
        &c,
        "structure_protection.spoof_locate_command.enabled",
        true,
    ) && let Some(cmd) = resolve_locate(&normalize_root(line))
    {
        let arg = locate_arg(&cmd);
        let short = arg
            .split_once(':')
            .map(|x| x.1.to_owned())
            .unwrap_or_else(|| arg.clone());
        let me = ctx.try_player()?.position;
        let [x, z] = if short == "stronghold" {
            let s = fake_stronghold(uuid);
            [s[0], s[2]]
        } else {
            let max = int(
                &c,
                "structure_protection.spoof_locate_command.max_offset",
                2000,
            )
            .max(100) as i32;
            players(|p| {
                *p.structures
                    .entry(uuid)
                    .or_default()
                    .entry(short.clone())
                    .or_insert_with(|| {
                        let a = rand_f64() * 2.0 * std::f64::consts::PI;
                        let d = max / 4 + rand_below((max - max / 4 + 1).max(1) as usize) as i32;
                        let bx = ((me[0] as i32 + (a.cos() * d as f64).round() as i32) >> 4) << 4;
                        let bz = ((me[2] as i32 + (a.sin() * d as f64).round() as i32) >> 4) << 4;
                        [bx, bz]
                    })
            })
        };
        let dist = (((x as f64 - me[0]).powi(2) + (z as f64 - me[2]).powi(2)).sqrt()) as i64;
        return Some(format!(
            "§fThe nearest {} is at §a[{x}, ~, {z}]§f (approximately §a{dist}§f blocks away)",
            format_structure(&arg)
        ));
    }
    None
}
fn record_probing(ctx: &Ctx, c: &Value, uuid: u128, name: &str, world: &str) {
    if !flag(c, "command_probing_monitor.enabled", true) {
        return;
    }
    let window = int(c, "command_probing_monitor.window_seconds", 30).max(5) as u64;
    let threshold = int(c, "command_probing_monitor.threshold", 5).max(2) as usize;
    let now = now_ms();
    let tripped = players(|p| {
        let q = p.probing.entry(uuid).or_default();
        q.push_back(now);
        while q
            .front()
            .is_some_and(|t| *t < now.saturating_sub(window * 1000))
        {
            q.pop_front();
        }
        let hit = q.len() >= threshold;
        if hit {
            q.clear();
        }
        hit
    });
    if tripped {
        ctx.log(format!("[AntiSeedCracker] Command-probing pattern detected for {name} - triggered {threshold}+ blocked seed commands within {window}s. This does not block the player."));
        log_event(
            ctx,
            "COMMAND_PROBING_FLAGGED",
            uuid,
            name,
            world,
            "Rapid repeated blocked seed commands",
        );
    }
}

// ---------------- End protections ----------------
fn end_spikes(ctx: &mut Ctx) {
    let c = config(ctx);
    if !flag(&c, "structure_protection.end_spikes.enabled", true)
        || !flag(&c, "structure_protection.end_spikes.modify_world", true)
    {
        return;
    }
    if ctx
        .get("spikes_done")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return;
    }
    let Some(level) = ctx.host.level("minecraft:the_end") else {
        return;
    };
    let pillars: Vec<(i32, i32)> = (0..10).map(pillar_xz).collect();
    if !pillars
        .iter()
        .all(|&(x, z)| level.is_loaded(ctx.host, [x, 100, z]))
    {
        return;
    }
    let heights = shuffled_heights(rand_below);
    let mut runs = vec![];
    for (i, &(x, z)) in pillars.iter().enumerate() {
        let cap = (65..=120)
            .rev()
            .find(|&y| level.block(ctx.host, [x, y, z]).as_deref() == Some("minecraft:bedrock"));
        let Some(y) = cap else { continue };
        runs.push(hplug::NativeBlockRun {
            x,
            z,
            y,
            height: 1,
            surface: None,
            block: 0,
            only: None,
        });
        runs.push(hplug::NativeBlockRun {
            x,
            z,
            y: heights[i],
            height: 1,
            surface: None,
            block: 1,
            only: None,
        });
    }
    let edit = hplug::NativeBlockEdit {
        palette: vec!["minecraft:obsidian".into(), "minecraft:bedrock".into()],
        runs,
        ..Default::default()
    };
    match ctx.host.edit_blocks("minecraft:the_end", &edit) {
        Ok(n) => {
            let _ = ctx.set("spikes_done", j!(true));
            ctx.log(format!("End spike caps moved ({n} blocks changed)"));
        }
        Err(e) => ctx.log(format!("End spike modification failed: {e}")),
    }
}
fn end_cities(ctx: &mut Ctx) {
    let c = config(ctx);
    if !flag(&c, "structure_protection.end_cities.enabled", true)
        || !flag(&c, "structure_protection.end_cities.modify_world", true)
    {
        ENDCITY_QUEUE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        return;
    }
    let Some((chunk, tries)) = ENDCITY_QUEUE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop_front()
    else {
        return;
    };
    let dim = "minecraft:the_end";
    let cols: Vec<(i32, i32)> = (0..16)
        .flat_map(|x| (0..16).map(move |z| (chunk[0] * 16 + x, chunk[1] * 16 + z)))
        .collect();
    let Ok(r) = ctx
        .host
        .read_columns(dim, &cols, hplug::Heightmap::WorldSurface, (190, 60))
    else {
        return;
    };
    if r.bases.iter().all(|b| b.is_none()) {
        if tries < 40 {
            ENDCITY_QUEUE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_back((chunk, tries + 1));
        }
        return;
    }
    let Some(glass) = r
        .palette
        .iter()
        .position(|n| n == "minecraft:magenta_stained_glass")
    else {
        return;
    };
    let span = 250usize;
    let mut runs = vec![];
    for (ci, base) in r.bases.iter().enumerate() {
        let Some(h) = base else { continue };
        for k in 0..span {
            if r.blocks[ci * span + k] as usize == glass {
                runs.push(hplug::NativeBlockRun {
                    x: cols[ci].0,
                    z: cols[ci].1,
                    y: h - 190 + k as i32,
                    height: 1,
                    surface: None,
                    block: 0,
                    only: None,
                });
            }
        }
    }
    if runs.is_empty() {
        return;
    }
    let n = runs.len();
    let edit = hplug::NativeBlockEdit {
        palette: vec!["minecraft:purpur_block".into()],
        runs,
        ..Default::default()
    };
    match ctx.host.edit_blocks(dim, &edit) {
        Ok(_) => log_event(
            ctx,
            "END_CITY_MODIFIED",
            0,
            "",
            dim,
            &format!(
                "{n} magenta glass blocks -> purpur at chunk {},{}",
                chunk[0], chunk[1]
            ),
        ),
        Err(e) => ctx.log(format!("EndCityProtector error at chunk {chunk:?}: {e}")),
    }
}

// ---------------- /asc ----------------
const TOGGLES: [(&str, &str); 12] = [
    ("login", "seed_obfuscation.intercept_login"),
    ("respawn", "seed_obfuscation.intercept_respawn"),
    ("rotation", "seed_rotation.enabled"),
    ("endspikes", "structure_protection.end_spikes.enabled"),
    ("endcities", "structure_protection.end_cities.enabled"),
    (
        "locate",
        "structure_protection.spoof_locate_command.enabled",
    ),
    ("integrity", "seed_integrity_monitor.enabled"),
    ("slime", "slime_chunk_obfuscation.enabled"),
    ("recon", "structure_recon_monitor.enabled"),
    ("treasuremap", "treasure_map_protection.enabled"),
    ("database", "database.enabled"),
    ("probing", "command_probing_monitor.enabled"),
];
fn set_path(c: &mut Value, path: &str, v: Value) {
    let mut cur = c;
    let parts: Vec<&str> = path.split('.').collect();
    for (i, k) in parts.iter().enumerate() {
        if !cur.is_object() {
            *cur = Value::Object(Map::new());
        }
        if i + 1 == parts.len() {
            cur[*k] = v;
            return;
        }
        cur = &mut cur[*k];
    }
}
const PREFIX: &str = "§8[§bASC§8] ";
fn asc(ctx: &mut Ctx, args: &Args) -> CmdResult {
    ensure_imported(ctx);
    let sub = args.get(0).map(|s| s.to_lowercase()).unwrap_or_default();
    let allowed = |ctx: &Ctx, node: &str| -> bool {
        match (ctx.is_player(), ctx.player_uuid()) {
            (true, Some(u)) => {
                let n = ctx.try_player().map(|p| p.name.clone()).unwrap_or_default();
                ctx.has_perm(u, &n, "antiseedcracker.admin") || ctx.has_perm(u, &n, node)
            }
            _ => true,
        }
    };
    let say = |ctx: &mut Ctx, s: String| ctx.reply(format!("{PREFIX}{s}"));
    let status_perm = "antiseedcracker.admin.status";
    let manage_perm = "antiseedcracker.admin.manage";
    match sub.as_str() {
        "reload" | "toggle" if !allowed(ctx, manage_perm) => say(
            ctx,
            "§cYou do not have permission to use this command.".into(),
        ),
        "status" | "stats" | "info" | "help" if !allowed(ctx, status_perm) => say(
            ctx,
            "§cYou do not have permission to use this command.".into(),
        ),
        "reload" => {
            say(ctx, "§eReloading AntiSeedCracker\u{2026}".into());
            reload(ctx);
            say(ctx, "§aReload successful.".into());
        }
        "toggle" => {
            let names: Vec<&str> = TOGGLES.iter().map(|t| t.0).collect();
            let Some(f) = args.get(1).map(|s| s.to_lowercase()) else {
                say(ctx, "§eUsage: §f/asc toggle <feature> [true|false]".into());
                say(ctx, format!("§7Features: §f{}", names.join(", ")));
                return Ok(());
            };
            let Some((_, path)) = TOGGLES.iter().find(|t| t.0 == f) else {
                say(
                    ctx,
                    format!("§cUnknown feature '{f}'. Valid: §f{}", names.join(", ")),
                );
                return Ok(());
            };
            let mut c = config(ctx);
            let value = match args.get(2).map(|s| s.to_lowercase()) {
                Some(v) if v == "true" || v == "false" => v == "true",
                Some(_) => {
                    say(ctx, "§cValue must be 'true' or 'false'.".into());
                    return Ok(());
                }
                None => !flag(&c, path, true),
            };
            set_path(&mut c, path, Value::Bool(value));
            let _ = ctx.set("config", c);
            reload(ctx);
            say(
                ctx,
                format!("§b{f} §7set to §{}{value}", if value { "a" } else { "c" }),
            );
        }
        "status" => {
            let c = config(ctx);
            ctx.reply("");
            ctx.reply(format!("{PREFIX}§6\u{2501}\u{2501} AntiSeedCracker v3.5.0.2 (Horizon port) by SunsetRQ7_ \u{2501}\u{2501}"));
            let line = |name: &str, on: bool| {
                format!(
                    "  §7{name}§8: {}",
                    if on {
                        "§a\u{2714} enabled"
                    } else {
                        "§c\u{2718} disabled"
                    }
                )
            };
            let rows = [
                (
                    "Login Packet Intercept",
                    flag(&c, "seed_obfuscation.intercept_login", true),
                ),
                (
                    "Respawn Packet Intercept",
                    flag(&c, "seed_obfuscation.intercept_respawn", true),
                ),
                ("Seed Rotation", flag(&c, "seed_rotation.enabled", true)),
                (
                    "End Spike Protection",
                    flag(&c, "structure_protection.end_spikes.enabled", true),
                ),
                (
                    "End City Protection",
                    flag(&c, "structure_protection.end_cities.enabled", true),
                ),
                (
                    "Eye of Ender Redirect",
                    flag(&c, "eye_of_ender_protection.enabled", true),
                ),
                (
                    "/locate Spoof",
                    flag(
                        &c,
                        "structure_protection.spoof_locate_command.enabled",
                        true,
                    ),
                ),
                (
                    "Seed Integrity Monitor",
                    flag(&c, "seed_integrity_monitor.enabled", true),
                ),
                (
                    "Slime Chunk Obfuscation",
                    flag(&c, "slime_chunk_obfuscation.enabled", false),
                ),
                (
                    "Structure Recon Monitor",
                    flag(&c, "structure_recon_monitor.enabled", true),
                ),
                (
                    "Command Probing Monitor",
                    flag(&c, "command_probing_monitor.enabled", true),
                ),
                (
                    "Treasure Map Scramble",
                    flag(&c, "treasure_map_protection.enabled", true),
                ),
                ("Database / Audit Log", flag(&c, "database.enabled", true)),
            ];
            for (n, on) in rows {
                ctx.reply(line(n, on));
            }
            let tracked = players(|p| p.seeds.len());
            ctx.reply(format!("{PREFIX}§bTracked players: §f{tracked}"));
            ctx.reply("");
        }
        "stats" => {
            if !flag(&config(ctx), "database.enabled", true) {
                say(
                    ctx,
                    "§cDatabase is disabled or failed to initialise.".into(),
                );
                return Ok(());
            }
            ctx.reply("");
            ctx.reply(format!(
                "{PREFIX}§6\u{2501}\u{2501} Protection Statistics \u{2501}\u{2501}"
            ));
            let s = stats(ctx);
            if s.is_empty() {
                say(ctx, "§7No events recorded yet.".into());
            }
            for (k, n) in s {
                let t = k.replace('_', " ").to_lowercase();
                let t = t[..1].to_uppercase() + &t[1..];
                ctx.reply(format!("§8  §7{t}: §f{n}"));
            }
            ctx.reply("");
        }
        "info" => {
            ctx.reply("");
            ctx.reply(format!(
                "{PREFIX}§6\u{2501}\u{2501} AntiSeedCracker Info \u{2501}\u{2501}"
            ));
            ctx.reply(format!("{PREFIX}§7Version:  §f3.5.0.2 (Horizon port)"));
            ctx.reply(format!("{PREFIX}§7Author:   §bSunsetRQ7_"));
            ctx.reply(format!("{PREFIX}§7Platform: §fHorizon (hplug)"));
            ctx.reply("");
        }
        _ => {
            ctx.reply("");
            ctx.reply(format!(
                "{PREFIX}§6\u{2501}\u{2501} AntiSeedCracker Commands \u{2501}\u{2501}"
            ));
            if allowed(ctx, status_perm) {
                for (c, d) in [
                    ("/asc status", "Show which protection layers are active"),
                    ("/asc stats", "Show audit log event counts"),
                    ("/asc info", "Show version, platform, and update status"),
                ] {
                    ctx.reply(format!("  §f{c} §7\u{2014} {d}"));
                }
            }
            if allowed(ctx, manage_perm) {
                ctx.reply(
                    "  §f/asc reload §7\u{2014} Reload config and restart all protection tasks",
                );
                ctx.reply("  §f/asc toggle <feature> [true|false] §7\u{2014} Flip (or set) one feature live, persisted to config");
            }
            ctx.reply("");
        }
    }
    Ok(())
}
fn reload(ctx: &mut Ctx) {
    if let Ok(dir) = ctx.host.config_dir()
        && let Ok(t) = std::fs::read_to_string(dir.join("hplug").join("antiseedcracker.json"))
        && let Ok(Value::Object(o)) = json::from_str::<Value>(&t)
    {
        for (k, v) in o {
            let _ = ctx.set(&k, v);
        }
    }
    refresh(ctx);
    ctx.log("[AntiSeedCracker] Reloaded successfully.");
}

pub fn plugin() -> Plugin {
    // the packets: every login / respawn / level change tells this player their own fake hashed seed
    hplug::set_hashed_seed_provider(|uuid| INTERCEPT.load(Relaxed).then(|| fake_seed(uuid)));
    hplug::set_eye_target_provider(|uuid, _real| {
        EYE.load(Relaxed).then(|| {
            let s = fake_stronghold(uuid);
            [s[0] as f64 + 0.5, s[1] as f64, s[2] as f64 + 0.5]
        })
    });
    Plugin::new("antiseedcracker")
        .command("asc [sub:word] [a:word] [b:word]", 2, asc)
        .alias("antiseedcracker")
        .on_command_line(|ctx, name, line| on_line(ctx, name, line))
        .on_join(|ctx| {
            ensure_imported(ctx);
            refresh(ctx);
            if let Some(u) = ctx.player_uuid() {
                players(|p| {
                    p.seeds.insert(u, rand_u64() as i64);
                });
                fake_stronghold(u);
            }
        })
        .on_quit(|ctx| {
            if let Some(u) = ctx.player_uuid() {
                players(|p| {
                    p.seeds.remove(&u);
                    p.stronghold.remove(&u);
                    p.structures.remove(&u);
                    p.probing.remove(&u);
                });
            }
        })
        .on_chunk_load(|ctx, dim, chunk, new| {
            if new && dim == "minecraft:the_end" {
                let _ = ctx;
                ENDCITY_QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back((chunk, 0));
            }
        })
        // seed rotation: new fake seeds for everyone every interval (what the next login / respawn packet carries)
        .every(20, |ctx| {
            ensure_imported(ctx);
            let c = config(ctx);
            let interval = (int(&c, "seed_rotation.interval_seconds", 60).max(30) as u64) * 20;
            if flag(&c, "seed_rotation.enabled", true) && ctx.tick() % interval < 20 && ctx.tick() >= 20 {
                let n = players(|p| {
                    for v in p.seeds.values_mut() {
                        *v = rand_u64() as i64;
                    }
                    p.seeds.len()
                });
                if n > 0 {
                    ctx.log(format!("[AntiSeedCracker] Rotated fake seeds for {n} player(s)."));
                }
            }
            // `SeedBroadcastTask`: every player has a seed; the integrity monitor watches the world's real one
            for p in ctx.online() {
                fake_seed(p.uuid);
            }
            if flag(&c, "seed_integrity_monitor.enabled", true)
                && let Some(seed) = ctx.host.world_seed()
            {
                let cell = FIRST_SEEN_SEED.get_or_init(|| Mutex::new(None));
                let mut g = cell.lock().unwrap_or_else(|e| e.into_inner());
                match *g {
                    None => *g = Some(seed),
                    Some(first) if first != seed => {
                        ctx.log("[AntiSeedCracker] Seed integrity check FAILED - the generation seed changed after the server started. This plugin never modifies it; another plugin or mod did.");
                        *g = Some(seed);
                    }
                    _ => {}
                }
            }
            if ctx.tick() % 12_000 < 20 {
                prune(ctx, int(&c, "database.max_event_age_days", 30).max(1));
            }
        })
        .every(100, end_spikes)
        .every(2, end_cities)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_are_normalised_like_the_jar() {
        assert_eq!(normalize_root("/Minecraft:Seed"), "seed");
        assert_eq!(normalize_root("  /seed  "), "seed");
        assert_eq!(normalize_root("/say hi: there"), "say hi: there"); // a colon after the first space is an argument
        assert_eq!(normalize_root("/paper:getseed x"), "getseed x");
    }
    #[test]
    fn seed_commands_are_blocked_also_inside_execute() {
        let extra = vec!["seedcracker".to_owned(), "seedfind".to_owned()];
        for yes in [
            "/seed",
            "seed",
            "/minecraft:seed",
            "/getseed",
            "/worldseed x",
            "/seedcracker",
            "/seedfind foo",
            "/execute as @a run seed",
            "/execute as @a[tag=x] run minecraft:seed",
            "/execute as @a run execute at @s run seed",
            "/execute if entity @e[type=pig,nbt={run:1b}] run getseed",
        ] {
            assert!(is_blocked(yes, &extra), "{yes}");
        }
        for no in [
            "/say seed",
            "/seeded",
            "/execute as @a run say seed",
            "/execute run say hi",
            "/tp seed",
            "/list",
            "/execute as @a run",
        ] {
            assert!(!is_blocked(no, &extra), "{no}");
        }
    }
    #[test]
    fn execute_chains_resolve_to_the_last_command() {
        assert_eq!(
            resolve_execute_target("execute as @a run seed").as_deref(),
            Some("seed")
        );
        assert_eq!(
            resolve_execute_target("execute run execute run locate structure x").as_deref(),
            Some("locate structure x")
        );
        assert_eq!(resolve_execute_target("seed"), None);
        assert_eq!(resolve_execute_target("execute as @a"), None);
    }
    #[test]
    fn locate_forms_and_names() {
        assert_eq!(
            resolve_locate("locate structure minecraft:village").as_deref(),
            Some("locate structure minecraft:village")
        );
        assert_eq!(resolve_locate("locate").as_deref(), Some("locate"));
        assert!(resolve_locate("locate a b c").is_none()); // three arguments: the jar's regex has two groups
        assert!(resolve_locate("locator").is_none());
        assert_eq!(
            resolve_locate("execute as @a run locate biome plains").as_deref(),
            Some("locate biome plains")
        );
        assert_eq!(
            locate_arg("locate structure minecraft:village"),
            "minecraft:village"
        );
        assert_eq!(locate_arg("locate biome plains"), "plains");
        assert_eq!(locate_arg("locate"), "minecraft:stronghold");
        assert_eq!(locate_arg("locate village"), "village");
        assert_eq!(
            format_structure("minecraft:ocean_monument"),
            "Ocean Monument"
        );
        assert_eq!(format_structure("stronghold"), "Stronghold");
    }
    #[test]
    fn spikes_are_a_permutation_on_a_circle() {
        let mut k = 0;
        let h = shuffled_heights(|n| {
            k += 1;
            (k * 7) % n
        });
        let mut s = h.to_vec();
        s.sort();
        assert_eq!(s, vec![76, 79, 82, 85, 88, 91, 94, 97, 100, 103]);
        assert_eq!(pillar_xz(0), (42, 0));
        assert_eq!(pillar_xz(5), (-42, 0)); // 5 * 36 degrees = 180
        let (x, z) = pillar_xz(2);
        assert_eq!((x, z), (13, 40)); // 42 cos 72 = 12.98, 42 sin 72 = 39.94
    }
    #[test]
    fn config_paths() {
        let c = yaml::parse(DEFAULT_CONFIG);
        assert!(flag(&c, "seed_obfuscation.intercept_login", false));
        assert_eq!(
            int(
                &c,
                "structure_protection.spoof_locate_command.max_offset",
                0
            ),
            2000
        );
        assert_eq!(
            strings(&c, "structure_protection.end_spikes.worlds"),
            vec!["world_the_end"]
        );
        assert_eq!(
            extra_blocked(&c),
            vec!["seedcracker", "seedfind", "worldseedinfo"]
        );
        let mut c = c;
        set_path(
            &mut c,
            "structure_protection.end_cities.enabled",
            Value::Bool(false),
        );
        assert!(!flag(&c, "structure_protection.end_cities.enabled", true));
        assert!(flag(&c, "structure_protection.end_spikes.enabled", false)); // siblings untouched
    }
}
