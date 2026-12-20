//! Port of nl.jdries.loadguard.LoadGuardPlugin (Paper 1.21, the live jar `LoadGuard.jar` 1.0): item clean-up outside
//! player range, a soft cap on breeding per species and on chest/hopper minecarts around a spawn. Its fourth feature,
//! the death grave (`death-chest.*`), is NOT here: the `deathchest` plugin of this port already is the grave
//! (and `state.yml` of the live plugin is empty). No commands, no permissions (the Java plugin has none).
//!
//! * `item-cleanup`: every dropped item that was SPAWNED (not loaded back with its chunk) is tagged with the
//!   scoreboard tag `loadguard_t<unix ms>` (Paper: a PersistentDataContainer value; the tag persists in the entity the
//!   same way). Every `interval-seconds`, items older than `min-item-age-seconds` with no player of the same
//!   dimension within `player-range-blocks` are removed. Items without the tag are never removed.
//! * `animal-limits`: a breeding of a `limited-types` species is undone (the baby removed) when `soft-cap-per-species`
//!   or more animals of that species stand within `radius-blocks` (box, named ones exempt with `exempt-named`); the
//!   nearest player gets "Breeding blocked here: too many nearby cow." at most every 10 s.
//! * `minecart-limits`: a chest/hopper minecart that would spawn with `soft-cap` or more of its kind within
//!   `radius-blocks` is kept out of the level.
//! Config: `plugins/LoadGuard/config.yml` of the live server is imported into `config/hplug/loadguard.json` on the first
//! start (the jar's default config otherwise); keys keep their names and defaults.
use hplug::json::{self, Value};
use hplug::{Ctx, EntityJoin, ItemStack, Plugin, now_ms};
use std::collections::HashMap;
use std::sync::Mutex;

const DEFAULT_CONFIG: &str = include_str!("../defaults/config.yml");
const TAG_PREFIX: &str = "loadguard_t";
const BREED_WARN_MS: u64 = 10_000;

// ---------------- pure helpers ----------------
/// `EntityType.valueOf("COW")` -> `minecraft:cow` (lower case); anything unknown stays out like Java's ignored
/// `IllegalArgumentException` would only for a non-entity name, here every word is kept (never matches a kind).
pub fn type_id(name: &str) -> String {
    format!("minecraft:{}", name.trim().to_lowercase())
}
pub fn type_set(list: &Value) -> Vec<String> {
    list.as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str()).map(type_id).collect())
        .unwrap_or_default()
}
/// The spawn time of an item from its scoreboard tags.
pub fn spawn_time(tags: &[String]) -> Option<u64> {
    tags.iter()
        .filter_map(|t| t.strip_prefix(TAG_PREFIX))
        .find_map(|n| n.parse().ok())
}
/// `cleanupItems`: spawned long enough ago and nobody near.
pub fn item_expired(now: u64, spawned: Option<u64>, min_age_ms: u64, player_near: bool) -> bool {
    match spawned {
        Some(t) => now.saturating_sub(t) >= min_age_ms && !player_near,
        None => false,
    }
}
/// Inside the `getNearbyEntities(r, r, r)` box (centre +- r on every axis).
pub fn in_box(centre: [f64; 3], other: [f64; 3], r: f64) -> bool {
    (0..3).all(|i| (other[i] - centre[i]).abs() <= r)
}
fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

// ---------------- config ----------------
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
fn defaults() -> Value {
    serde_yaml::from_str(DEFAULT_CONFIG).unwrap_or(Value::Null)
}
/// The effective config: the jar defaults under the stored (imported or edited) config.
pub fn config(ctx: &Ctx) -> Value {
    let mut c = defaults();
    if let Some(stored) = ctx.get("config") {
        merge(&mut c, &stored);
    }
    c
}
fn ensure_imported(ctx: &mut Ctx) {
    if ctx.get("imported").is_some() {
        return;
    }
    let live = ctx
        .server_dir()
        .map(|d| d.join("plugins").join("LoadGuard").join("config.yml"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_yaml::from_str::<Value>(&t).ok());
    let from_live = live.is_some();
    let _ = ctx.set("config", live.unwrap_or_else(defaults));
    let _ = ctx.set(
        "imported",
        json::json!(if from_live {
            "plugins/LoadGuard"
        } else {
            "defaults"
        }),
    );
    ctx.log(format!(
        "first start: configuration {}",
        if from_live {
            "imported from plugins/LoadGuard/config.yml"
        } else {
            "created from the jar defaults"
        }
    ));
}
fn b(c: &Value, path: &[&str], d: bool) -> bool {
    path.iter()
        .try_fold(c, |v, k| v.get(*k))
        .and_then(|v| v.as_bool())
        .unwrap_or(d)
}
fn n(c: &Value, path: &[&str], d: i64) -> i64 {
    path.iter()
        .try_fold(c, |v, k| v.get(*k))
        .and_then(|v| v.as_i64())
        .unwrap_or(d)
}

// ---------------- behaviour ----------------
static LAST_CLEANUP: Mutex<u64> = Mutex::new(0);
static BREED_WARNED: Mutex<Option<HashMap<u128, u64>>> = Mutex::new(None);

fn entity_tags(ctx: &Ctx, id: u32) -> Vec<String> {
    ctx.host
        .entity(id)
        .and_then(|e| ctx.host.entity_tags(e))
        .unwrap_or_default()
}
fn is_named(ctx: &mut Ctx, dim: &str, id: u32) -> bool {
    hplug::entity_info(ctx, dim, id).is_some_and(|i| i.named)
}

/// `onEntitySpawn` for a dropped item: remember when it appeared.
fn tag_item(ctx: &mut Ctx, id: u32) {
    if let Some(e) = ctx.host.entity(id) {
        ctx.host
            .entity_add_tag(e, &format!("{TAG_PREFIX}{}", now_ms()));
    }
}

/// The animals/minecarts of `kind` near `centre` in `dim`, except `except`, that count towards a cap.
fn nearby_of_kind(
    ctx: &mut Ctx,
    dim: &str,
    kind: &str,
    centre: [f64; 3],
    r: f64,
    except: u32,
    skip_named: bool,
) -> usize {
    let same: Vec<u32> = ctx
        .host
        .level_entities(dim)
        .into_iter()
        .filter(|(id, k, at)| *id != except && k == kind && in_box(centre, *at, r))
        .map(|(id, _, _)| id)
        .collect();
    same.into_iter()
        .filter(|id| !(skip_named && is_named(ctx, dim, *id)))
        .count()
}

fn cleanup_items(ctx: &mut Ctx) {
    let c = config(ctx);
    if !b(&c, &["item-cleanup", "enabled"], true) {
        return;
    }
    let interval = n(&c, &["item-cleanup", "interval-seconds"], 120).max(1) as u64 * 1000;
    let now = now_ms();
    {
        let mut last = LAST_CLEANUP.lock().unwrap_or_else(|e| e.into_inner());
        if *last == 0 {
            *last = now;
            return;
        }
        if now - *last < interval.max(1000) {
            return;
        }
        *last = now;
    }
    let min_age = n(&c, &["item-cleanup", "min-item-age-seconds"], 180).max(0) as u64 * 1000;
    let range = n(&c, &["item-cleanup", "player-range-blocks"], 96) as f64;
    let players = ctx.online();
    let mut removed = 0;
    for dim in ctx.host.levels() {
        let items: Vec<(u32, [f64; 3])> = ctx
            .host
            .level_entities(&dim)
            .into_iter()
            .filter(|(_, k, _)| k == "minecraft:item")
            .map(|(id, _, at)| (id, at))
            .collect();
        for (id, at) in items {
            let spawned = spawn_time(&entity_tags(ctx, id));
            let near = players
                .iter()
                .any(|p| p.dimension == dim && dist2(p.position, at) <= range * range);
            if !item_expired(now, spawned, min_age, near) {
                continue;
            }
            // count 0 removes the item entity (`ItemEntity.setItem(EMPTY)` + discard)
            let gone = ItemStack {
                item: "minecraft:air".into(),
                count: 0,
                damage: 0,
                extra: None,
            };
            if ctx.host.set_item_entity(&dim, id, gone) {
                removed += 1;
            }
        }
    }
    if removed > 0 {
        ctx.log(format!(
            "Removed {removed} aged dropped items outside player range."
        ));
    }
}

fn on_join(ctx: &mut Ctx, e: &EntityJoin) -> bool {
    if e.loaded_from_disk {
        return false; // Paper's EntitySpawnEvent is not fired for entities that come back with their chunk
    }
    if e.kind == "minecraft:item" {
        tag_item(ctx, e.entity);
        return false;
    }
    let c = config(ctx);
    if !b(&c, &["minecart-limits", "enabled"], true) {
        return false;
    }
    if !type_set(&c["minecart-limits"]["limit-types"])
        .iter()
        .any(|t| t == e.kind)
    {
        return false;
    }
    let r = n(&c, &["minecart-limits", "radius-blocks"], 24) as f64;
    let cap = n(&c, &["minecart-limits", "soft-cap"], 48);
    let nearby = nearby_of_kind(ctx, e.dimension, e.kind, e.pos, r, e.entity, false) as i64;
    nearby >= cap
}

fn on_breed(ctx: &mut Ctx, parent: u32, _partner: u32, child: Option<u32>) {
    let Some(child) = child else { return };
    let c = config(ctx);
    if !b(&c, &["animal-limits", "enabled"], true) {
        return;
    }
    // the baby: find it (and its level) among the levels' entities
    let mut found = None;
    for dim in ctx.host.levels() {
        if let Some((_, kind, at)) = ctx
            .host
            .level_entities(&dim)
            .into_iter()
            .find(|(id, _, _)| *id == child)
        {
            found = Some((dim, kind, at));
            break;
        }
    }
    let Some((dim, kind, at)) = found else { return };
    if !type_set(&c["animal-limits"]["limited-types"]).contains(&kind) {
        return;
    }
    let r = n(&c, &["animal-limits", "radius-blocks"], 32) as f64;
    let cap = n(&c, &["animal-limits", "soft-cap-per-species"], 24);
    let exempt = b(&c, &["animal-limits", "exempt-named"], true);
    let nearby = nearby_of_kind(ctx, &dim, &kind, at, r, child, exempt) as i64;
    if nearby < cap {
        return;
    }
    ctx.host.remove_mob(&dim, child);
    // Paper tells the breeder; the event here has none, so the nearest player of that level within 8 blocks of the parents
    let parent_at = ctx
        .host
        .level_entities(&dim)
        .into_iter()
        .find(|(id, _, _)| *id == parent)
        .map(|(_, _, p)| p)
        .unwrap_or(at);
    let who = ctx
        .online()
        .into_iter()
        .filter(|p| p.dimension == dim && dist2(p.position, parent_at) <= 64.0)
        .min_by(|a, b| dist2(a.position, parent_at).total_cmp(&dist2(b.position, parent_at)));
    if let Some(p) = who {
        let now = now_ms();
        let mut g = BREED_WARNED.lock().unwrap_or_else(|e| e.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        if now.saturating_sub(m.get(&p.uuid).copied().unwrap_or(0)) > BREED_WARN_MS {
            m.insert(p.uuid, now);
            drop(g);
            ctx.tell(
                p.uuid,
                format!(
                    "Breeding blocked here: too many nearby {}.",
                    kind.trim_start_matches("minecraft:")
                ),
            );
        }
    }
}

pub fn plugin() -> Plugin {
    Plugin::new("loadguard")
        .on_entity_join(on_join)
        .on_entity_breed(on_breed)
        .on_join(|ctx| ensure_imported(ctx))
        // Java: runTaskTimer(cleanupItems, interval, interval); checked every second here, the interval is the config's
        .every(20, |ctx| {
            ensure_imported(ctx);
            cleanup_items(ctx)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_config_parses_with_the_live_caps() {
        let live: Value =
            serde_yaml::from_str(include_str!("../testdata/live-config.yml")).unwrap();
        assert_eq!(live["animal-limits"]["soft-cap-per-species"], 64);
        assert_eq!(
            type_set(&live["minecart-limits"]["limit-types"]),
            vec!["minecraft:chest_minecart", "minecraft:hopper_minecart"]
        );
        assert_eq!(type_set(&live["animal-limits"]["limited-types"]).len(), 5);
    }
    #[test]
    fn jar_defaults_hold_the_java_fallbacks() {
        let d = defaults();
        assert_eq!(d["item-cleanup"]["interval-seconds"], 120);
        assert_eq!(d["item-cleanup"]["min-item-age-seconds"], 180);
        assert_eq!(d["death-chest"]["max-chests"], 8);
    }
    #[test]
    fn merge_lets_the_stored_config_win_key_by_key() {
        let mut base = defaults();
        merge(
            &mut base,
            &json::json!({"animal-limits": {"soft-cap-per-species": 2}}),
        );
        assert_eq!(n(&base, &["animal-limits", "soft-cap-per-species"], 0), 2);
        assert_eq!(n(&base, &["animal-limits", "radius-blocks"], 0), 32);
    }
    #[test]
    fn spawn_time_reads_the_tag() {
        let tags = vec!["other".to_string(), "loadguard_t1700000000123".to_string()];
        assert_eq!(spawn_time(&tags), Some(1_700_000_000_123));
        assert_eq!(spawn_time(&["loadguard_tx".to_string()]), None);
    }
    #[test]
    fn items_go_only_when_old_tagged_and_alone() {
        let min = 180_000;
        assert!(item_expired(
            1_000_000,
            Some(1_000_000 - 180_000),
            min,
            false
        ));
        assert!(
            !item_expired(1_000_000, Some(1_000_000 - 179_999), min, false),
            "too young"
        );
        assert!(
            !item_expired(1_000_000, Some(0), min, true),
            "a player is near"
        );
        assert!(
            !item_expired(1_000_000, None, min, false),
            "untagged items are left alone"
        );
    }
    #[test]
    fn the_box_is_inclusive_on_each_axis() {
        assert!(in_box([0.0; 3], [32.0, -32.0, 32.0], 32.0));
        assert!(!in_box([0.0; 3], [32.1, 0.0, 0.0], 32.0));
    }
}
