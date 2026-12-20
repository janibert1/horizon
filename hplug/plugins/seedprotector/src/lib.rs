//! Port of SeedProtector 1.0 (seedprotector.*, bunchy7s): makes the world's seed harder to recover from what a player
//! can see. Two things, both keyed by a secret salt in `config.json`:
//!
//! * `StructureListener` (`AsyncStructureSpawnEvent`): a structure whose start chunk is not exempt (default
//!   `minecraft:stronghold`) and, when `included_structures` is not empty, is listed, is cancelled with probability
//!   `obscure_percentage` (default 0.15), decided by `Random(salt ^ (cx << 32) ^ cz ^ structureHash)`.
//! * `ScramblePopulator` (a world populator on every new chunk): with `Random(salt ^ (cx << 32) ^ cz ^ worldSeed)`,
//!   walk the chunk x, z, y; an `*_ORE` block moves one step (-1..1 in each axis) into plain stone with probability
//!   0.1 (the two swap), and tall grass, poppy, dandelion and sugar cane vanish with probability 0.2.
//!
//! Horizon: structures go through the engine's `chunk_generate` hook (`retain_structures`, an additive engine patch),
//! the populator runs inside `chunk_load(new)` (retried from the next ticks if that fails) through `read_columns` /
//! `edit_blocks`. Config:
//! `config/hplug/seedprotector.json` (same keys as config.json), imported from `plugins/SeedProtector/config.json`;
//! without either a random salt is made and saved. See docs/lanes/seedprotector.md for the differences.
use horizon_core::random::{LegacyRandom, RandomSource};
use hplug::{Ctx, Plugin, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq)]
pub struct Cfg {
    pub salt: i64,
    pub percent: f64,
    pub exempt: Vec<String>,
    pub included: Vec<String>,
}
impl Cfg {
    fn from_json(v: &json::Value) -> Option<Cfg> {
        Some(Cfg {
            salt: v.get("secret_salt")?.as_i64()?,
            percent: v
                .get("obscure_percentage")
                .and_then(|x| x.as_f64())
                .unwrap_or(0.15),
            exempt: strings(v.get("exempt_structures")),
            included: strings(v.get("included_structures")),
        })
    }
}
fn strings(v: Option<&json::Value>) -> Vec<String> {
    v.and_then(|a| a.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
fn cfg_paths() -> (PathBuf, PathBuf) {
    (
        PathBuf::from("config/hplug/seedprotector.json"),
        PathBuf::from("plugins/SeedProtector/config.json"),
    )
}
static CFG: OnceLock<Cfg> = OnceLock::new();
/// The configuration, loaded once (the generation hook has no `Ctx`, so this reads the server folder, the process's
/// working directory, directly).
pub fn cfg() -> &'static Cfg {
    CFG.get_or_init(|| {
        let (own, legacy) = cfg_paths();
        for (p, imported) in [(&own, false), (&legacy, true)] {
            if let Ok(t) = std::fs::read_to_string(p)
                && let Ok(v) = json::from_str::<json::Value>(&t)
                && let Some(c) = Cfg::from_json(&v)
            {
                println!("[seedprotector] config {}{} ({} exempt, {} included)", p.display(), if imported { " (imported)" } else { "" }, c.exempt.len(), c.included.len());
                if imported {
                    let _ = std::fs::create_dir_all(own.parent().unwrap());
                    let _ = std::fs::write(&own, t);
                }
                return c;
            }
        }
        // no config: a salt nobody chose, saved so it stays the same next time
        let mut x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        x ^= (std::process::id() as u64) << 32;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        let c = Cfg { salt: (x ^ (x >> 31)) as i64, percent: 0.15, exempt: vec!["minecraft:stronghold".into()], included: vec![] };
        let v = json::json!({"secret_salt": c.salt, "obscure_percentage": c.percent, "exempt_structures": c.exempt, "included_structures": c.included});
        let _ = std::fs::create_dir_all(own.parent().unwrap());
        let _ = std::fs::write(&own, json::to_string_pretty(&v).unwrap_or_default());
        println!("[seedprotector] no config found: generated a random salt in {}", own.display());
        c
    })
}

/// Java `String.hashCode`.
pub fn java_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32))
}
/// `StructureListener`: true when the structure starting in chunk (`sx`, `sz`) is to be cancelled.
pub fn obscure(c: &Cfg, id: &str, sx: i32, sz: i32) -> bool {
    if c.exempt.iter().any(|e| e == id) {
        return false;
    }
    if !c.included.is_empty() && !c.included.iter().any(|e| e == id) {
        return false;
    }
    let combined = c.salt ^ ((sx as i64) << 32) ^ (sz as i64) ^ (java_hash(id) as i64);
    LegacyRandom::new(combined).next_double() < c.percent
}

// ---- the populator, over plain arrays ----
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Air,
    Stone,
    Ore,
    Vegetation,
    Other,
}
pub fn kind_of(name: &str) -> Kind {
    match name {
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air" => Kind::Air,
        "minecraft:stone" => Kind::Stone,
        "minecraft:tall_grass"
        | "minecraft:poppy"
        | "minecraft:dandelion"
        | "minecraft:sugar_cane" => Kind::Vegetation,
        n if n.ends_with("_ore") => Kind::Ore,
        _ => Kind::Other,
    }
}
/// `ScramblePopulator.populate` on one chunk. `blocks[(x * 16 + z) * height + (y - min_y)]` are palette ids,
/// `kinds[id]` their kind. Moves stay inside the chunk (the Paper region reaches the neighbours). Returns the changes
/// `(x, y, z, new id)` in order, the last one per position being what stands.
pub fn scramble(
    salt: i64,
    seed: i64,
    cx: i32,
    cz: i32,
    min_y: i32,
    height: i32,
    blocks: &mut [u16],
    kinds: &[Kind],
    stone: u16,
    air: u16,
) -> Vec<(i32, i32, i32, u16)> {
    let mut rnd = LegacyRandom::new(salt ^ ((cx as i64) << 32) ^ (cz as i64) ^ seed);
    let at = |x: i32, y: i32, z: i32| ((x * 16 + z) * height + (y - min_y)) as usize;
    let mut changes = vec![];
    for x in 0..16 {
        for z in 0..16 {
            for y in min_y..min_y + height {
                let ty = blocks[at(x, y, z)];
                let kind = kinds[ty as usize];
                if kind == Kind::Ore && rnd.next_double() < 0.1 {
                    let ox = rnd.next_int_bound(3).unwrap() - 1;
                    let oy = rnd.next_int_bound(3).unwrap() - 1;
                    let oz = rnd.next_int_bound(3).unwrap() - 1;
                    let (tx, ty2, tz) = (x + ox, y + oy, z + oz);
                    if (0..16).contains(&tx)
                        && (0..16).contains(&tz)
                        && (min_y..min_y + height).contains(&ty2)
                        && blocks[at(tx, ty2, tz)] == stone
                    {
                        blocks[at(x, y, z)] = stone;
                        blocks[at(tx, ty2, tz)] = ty;
                        changes.push((x, y, z, stone));
                        changes.push((tx, ty2, tz, ty));
                    }
                }
                if kind == Kind::Vegetation && rnd.next_double() < 0.2 {
                    blocks[at(x, y, z)] = air;
                    changes.push((x, y, z, air));
                }
            }
        }
    }
    changes
}

// ---- Horizon glue ----
static CHUNKS: AtomicU64 = AtomicU64::new(0);
static CHANGES: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static SKIPPED: std::sync::Mutex<std::collections::BTreeSet<(String, String)>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());
static QUEUE: Mutex<VecDeque<(String, [i32; 2], u32)>> = Mutex::new(VecDeque::new());
/// New chunks seen loading since the last tick.
static LOADED: AtomicU64 = AtomicU64::new(0);
/// How many of them are scrambled as they load (about 1.5 ms each); in a bigger burst the rest wait in the queue.
const AT_LOAD_PER_TICK: u64 = 4;
fn level_range(dim: &str) -> (i32, i32) {
    if dim == "minecraft:overworld" {
        (-64, 384)
    } else {
        (0, 256)
    }
}
const BELOW_CAP: u32 = 368;

fn populate(ctx: &mut Ctx, dim: &str, chunk: [i32; 2]) -> Result<usize, String> {
    let Some(seed) = ctx.host.world_seed() else {
        return Err("no world seed".into());
    };
    let (min_y, height) = level_range(dim);
    let cols: Vec<(i32, i32)> = (0..16)
        .flat_map(|x| (0..16).map(move |z| (chunk[0] * 16 + x, chunk[1] * 16 + z)))
        .collect();
    let below = (height as u32 - 16).min(BELOW_CAP);
    let above = 16;
    let r = ctx
        .host
        .read_columns(dim, &cols, hplug::Heightmap::WorldSurface, (below, above))?;
    if r.bases.iter().all(|b| b.is_none()) {
        return Err("chunk not loaded".into());
    }
    let span = (below + above) as i32;
    let mut palette = r.palette.clone();
    let id_of = |name: &str, p: &mut Vec<String>| -> u16 {
        p.iter().position(|n| n == name).unwrap_or_else(|| {
            p.push(name.to_owned());
            p.len() - 1
        }) as u16
    };
    let (stone, air) = (
        id_of("minecraft:stone", &mut palette),
        id_of("minecraft:air", &mut palette),
    );
    let kinds: Vec<Kind> = palette.iter().map(|n| kind_of(n)).collect();
    // lay the window out on the full height: unread rows are air
    let mut blocks = vec![air; (16 * 16 * height) as usize];
    for (ci, base) in r.bases.iter().enumerate() {
        let Some(h) = base else { continue };
        let x = (ci / 16) as i32;
        let z = (ci % 16) as i32;
        for k in 0..span {
            let y = h - below as i32 + k;
            if (min_y..min_y + height).contains(&y) {
                blocks[((x * 16 + z) * height + (y - min_y)) as usize] =
                    r.blocks[ci * span as usize + k as usize];
            }
        }
    }
    let changes = scramble(
        cfg().salt,
        seed,
        chunk[0],
        chunk[1],
        min_y,
        height,
        &mut blocks,
        &kinds,
        stone,
        air,
    );
    CHUNKS.fetch_add(1, Relaxed);
    CHANGES.fetch_add(changes.len() as u64, Relaxed);
    if changes.is_empty() {
        return Ok(0);
    }
    // the final state of every changed position, one run each
    let mut last: std::collections::BTreeMap<(i32, i32, i32), u16> = Default::default();
    for (x, y, z, id) in changes {
        last.insert((x, y, z), id);
    }
    let runs = last
        .iter()
        .map(|(&(x, y, z), &id)| hplug::NativeBlockRun {
            x: chunk[0] * 16 + x,
            z: chunk[1] * 16 + z,
            y,
            height: 1,
            surface: None,
            block: id as u32,
            only: None,
        })
        .collect();
    let edit = hplug::NativeBlockEdit {
        palette,
        runs,
        ..Default::default()
    };
    ctx.host.edit_blocks(dim, &edit).map(|n| n as usize)
}

pub fn plugin() -> Plugin {
    Plugin::new("seedprotector")
        // not in the jar: what this run did (admin / test)
        .command("seedprotector [sub:word]", 2, |ctx, _a| {
            let (c, ch, d) = (CHUNKS.load(Relaxed), CHANGES.load(Relaxed), DROPPED.load(Relaxed));
            ctx.reply(format!(
                "SeedProtector: {c} chunks scrambled ({ch} block changes), {d} structures obscured (own chunk), active: {}",
                if c > 0 { "yes" } else { "no" }
            ));
            Ok(())
        })
        .on_chunk_generate(|g| {
            let c = cfg();
            let [cx, cz] = g.chunk;
            let mut logged = vec![];
            let dropped = g.chunk_out.retain_structures(|id, [sx, sz]| {
                let kill = obscure(c, id, sx, sz);
                if kill && [sx, sz] == [cx, cz] {
                    logged.push(format!("[SeedProtector] Obscured {id} at {sx},{sz}"));
                }
                !kill
            });
            DROPPED.fetch_add(logged.len() as u64, Relaxed);
            let _ = dropped;
            for l in logged {
                println!("{l}");
            }
        })
        // Scrambled right here, before any player has been sent the chunk: an edit from a later tick makes the
        // engine send the whole chunk again to everyone watching it (and showed them the unscrambled ores first).
        // Only blocks are changed, which the chunk already has; its light is computed again either way. What cannot
        // be done now, or is over the tick's share, goes to the queue.
        .on_chunk_load(|ctx, dim, chunk, new| {
            if new && (LOADED.fetch_add(1, Relaxed) >= AT_LOAD_PER_TICK || populate(ctx, dim, chunk).is_err()) {
                QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back((dim.to_owned(), chunk, 0));
            }
        })
        .every(1, |ctx| {
            LOADED.store(0, Relaxed);
            let next = QUEUE.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
            let Some((dim, chunk, tries)) = next else { return };
            match populate(ctx, &dim, chunk) {
                Ok(_) => {}
                Err(e) if tries < 40 && e == "chunk not loaded" => {
                    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back((dim, chunk, tries + 1));
                }
                // once per dimension and reason: a world it cannot edit fails on every chunk
                Err(e) => {
                    if SKIPPED.lock().unwrap_or_else(|e| e.into_inner()).insert((dim.clone(), e.to_string())) {
                        ctx.log(format!("scramble of {dim} {chunk:?} skipped: {e} (further chunks not logged)"));
                    }
                }
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic chunk shared with lanes/mp/mp-small1/oracle/Scramble.java (java.util.Random in the jar's order).
    fn run(salt: i64, seed: i64, cx: i32, cz: i32) -> (usize, i64) {
        let (min_y, height): (i32, i32) = (-64, 384);
        let mut b = vec![0u16; 16 * 16 * 384];
        for x in 0..16i32 {
            for z in 0..16i32 {
                for y in min_y..min_y + height {
                    let h = ((x.wrapping_mul(73856093))
                        ^ (y.wrapping_mul(19349663))
                        ^ (z.wrapping_mul(83492791)))
                        & 0xffff;
                    let mut k = 0;
                    if y < 64 {
                        k = 1;
                    }
                    if h % 97 == 0 && y < 64 {
                        k = 2;
                    }
                    if (60..70).contains(&y) && h % 5 == 0 && y >= 64 {
                        k = 3;
                    }
                    if h % 11 == 0 && y > 100 && y < 110 {
                        k = 4;
                    }
                    b[((x * 16 + z) * height + (y - min_y)) as usize] = k;
                }
            }
        }
        let kinds = [
            Kind::Air,
            Kind::Stone,
            Kind::Ore,
            Kind::Vegetation,
            Kind::Other,
        ];
        let changes = scramble(salt, seed, cx, cz, min_y, height, &mut b, &kinds, 1, 0);
        let sum = b
            .iter()
            .fold(0i64, |s, &v| s.wrapping_mul(31).wrapping_add(v as i64));
        (changes.len(), sum)
    }
    #[test]
    fn scramble_matches_the_java_random_oracle() {
        assert_eq!(run(12345, -987654321, 3, -7), (136, -636690466442373127));
        assert_eq!(
            run(-4506756111041169, 777, 0, 0),
            (128, -7410548598632452979)
        );
    }
    #[test]
    fn kinds() {
        assert_eq!(kind_of("minecraft:deepslate_diamond_ore"), Kind::Ore);
        assert_eq!(kind_of("minecraft:nether_quartz_ore"), Kind::Ore);
        assert_eq!(kind_of("minecraft:ancient_debris"), Kind::Other);
        assert_eq!(kind_of("minecraft:short_grass"), Kind::Other);
        assert_eq!(kind_of("minecraft:tall_grass"), Kind::Vegetation);
        assert_eq!(kind_of("minecraft:sugar_cane"), Kind::Vegetation);
        assert_eq!(kind_of("minecraft:stone"), Kind::Stone);
        assert_eq!(kind_of("minecraft:andesite"), Kind::Other);
    }
    #[test]
    fn java_string_hash() {
        assert_eq!(
            java_hash("minecraft:stronghold"),
            "minecraft:stronghold"
                .chars()
                .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32))
        );
        assert_eq!(java_hash("a"), 97);
        assert_eq!(java_hash("hello"), 99162322);
    }
    #[test]
    fn structures_are_obscured_by_share_exempt_and_included() {
        let mut c = Cfg {
            salt: 99,
            percent: 0.15,
            exempt: vec!["minecraft:stronghold".into()],
            included: vec![],
        };
        let hit = (0..4000)
            .filter(|i| obscure(&c, "minecraft:village_plains", i % 64, i / 64))
            .count();
        assert!((480..720).contains(&hit), "15% of 4000 is 600, got {hit}"); // binomial sd about 23
        assert!((0..4000).all(|i| !obscure(&c, "minecraft:stronghold", i % 64, i / 64)));
        // decided by (salt, chunk, id) only: asking twice gives the same answer
        assert_eq!(
            obscure(&c, "minecraft:mansion", 5, 9),
            obscure(&c, "minecraft:mansion", 5, 9)
        );
        c.included = vec!["minecraft:mansion".into()];
        assert!((0..4000).all(|i| !obscure(&c, "minecraft:village_plains", i % 64, i / 64)));
        assert!((0..4000).any(|i| obscure(&c, "minecraft:mansion", i % 64, i / 64)));
        c.percent = 0.0;
        assert!((0..4000).all(|i| !obscure(&c, "minecraft:mansion", i % 64, i / 64)));
    }
}
