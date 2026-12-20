//! Pure rules of Veinminer 2.13: settings with per-group overrides, the BFS of `NormalStrategy` + `Veinmining`,
//! tool tiers and the "correct tool" test (`Block#getDrops(tool).isEmpty()`), durability.
use hplug::json::Value;
use std::collections::{BTreeSet, HashSet, VecDeque};

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub cooldown: i64,
    pub must_sneak: bool,
    pub delay: i64,
    pub max_chain: i64,
    pub need_correct_tool: bool,
    pub search_radius: i64,
    pub permission_restricted: bool,
    pub merge_item_drops: bool,
    pub decrease_durability: bool,
    pub hunger_per_block: f64,
    pub mining_speed_modifier: f64,
    pub separate_group_mining: bool,
    pub min_enchant_level: i64,
    pub debug: bool,
}
pub const KEYS: [&str; 14] = [
    "cooldown",
    "mustSneak",
    "delay",
    "maxChain",
    "needCorrectTool",
    "searchRadius",
    "permissionRestricted",
    "mergeItemDrops",
    "decreaseDurability",
    "hungerPerBlock",
    "miningSpeedModifier",
    "separateGroupMining",
    "minEnchantLevel",
    "debug",
];
fn num(v: &Value, k: &str) -> Option<i64> {
    v.get(k)
        .and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)))
}
fn flt(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}
fn boo(v: &Value, k: &str) -> Option<bool> {
    v.get(k).and_then(|x| x.as_bool())
}
impl Settings {
    /// `settings.json` (missing keys: the values of the live file) then the group's `override` (non-null keys win).
    pub fn from(base: &Value, over: Option<&Value>) -> Settings {
        let pick_n = |k: &str, d: i64| {
            over.and_then(|o| num(o, k))
                .or_else(|| num(base, k))
                .unwrap_or(d)
        };
        let pick_f = |k: &str, d: f64| {
            over.and_then(|o| flt(o, k))
                .or_else(|| flt(base, k))
                .unwrap_or(d)
        };
        let pick_b = |k: &str, d: bool| {
            over.and_then(|o| boo(o, k))
                .or_else(|| boo(base, k))
                .unwrap_or(d)
        };
        Settings {
            cooldown: pick_n("cooldown", 20),
            must_sneak: pick_b("mustSneak", false),
            delay: pick_n("delay", 0),
            max_chain: pick_n("maxChain", 100),
            need_correct_tool: pick_b("needCorrectTool", true),
            search_radius: pick_n("searchRadius", 1),
            permission_restricted: pick_b("permissionRestricted", false),
            merge_item_drops: pick_b("mergeItemDrops", false),
            decrease_durability: pick_b("decreaseDurability", true),
            hunger_per_block: pick_f("hungerPerBlock", 0.0),
            mining_speed_modifier: pick_f("miningSpeedModifier", 0.0),
            separate_group_mining: pick_b("separateGroupMining", false),
            min_enchant_level: pick_n("minEnchantLevel", 1),
            debug: pick_b("debug", false),
        }
    }
    /// `ShapeStrategyKt.saveSearchRadius`
    pub fn radius(&self) -> i32 {
        self.search_radius.clamp(1, 5) as i32
    }
}

/// The blocks to break: `(position, layer)`, the origin first (layer 0). `is_target` says whether the block at a
/// position is one of the veinmine types; `eligible` whether it may be broken (mature crops). `NormalStrategy`
/// walks the cube of `radius` around every found block, layer by layer; `Veinmining` stops at `max_chain` blocks.
pub fn collect(
    origin: [i32; 3],
    radius: i32,
    max_chain: usize,
    is_target: &mut dyn FnMut([i32; 3]) -> bool,
    eligible: &mut dyn FnMut([i32; 3]) -> bool,
) -> Vec<([i32; 3], usize)> {
    let mut visited: HashSet<[i32; 3]> = HashSet::new();
    let mut queue: VecDeque<([i32; 3], usize)> = VecDeque::new();
    let mut out = Vec::new();
    queue.push_back((origin, 0));
    while visited.len() < max_chain {
        let Some((pos, dist)) = queue.pop_front() else {
            break;
        };
        if !visited.insert(pos) {
            continue;
        }
        if pos == origin || eligible(pos) {
            out.push((pos, dist));
        }
        for x in -radius..=radius {
            for y in -radius..=radius {
                for z in -radius..=radius {
                    if x == 0 && y == 0 && z == 0 {
                        continue;
                    }
                    let n = [pos[0] + x, pos[1] + y, pos[2] + z];
                    if !visited.contains(&n) && is_target(n) {
                        queue.push_back((n, dist + 1));
                    }
                }
            }
        }
    }
    out
}

pub const TIERS: [(&str, &str, i64); 7] = [
    ("wooden", "wooden", 59),
    ("stone", "stone", 131),
    ("copper", "copper", 190),
    ("golden", "gold", 32),
    ("iron", "iron", 250),
    ("diamond", "diamond", 1561),
    ("netherite", "netherite", 2031),
];
/// `minecraft:iron_pickaxe` -> ("pickaxe", "iron", 250): kind, the `incorrect_for_<x>_tool` tag name, max damage.
pub fn tool_info(item: &str) -> Option<(&'static str, &'static str, i64)> {
    let name = item.strip_prefix("minecraft:")?;
    for (prefix, tag, max) in TIERS {
        if let Some(kind) = name.strip_prefix(prefix).and_then(|r| r.strip_prefix('_')) {
            let kind = match kind {
                "pickaxe" => "pickaxe",
                "axe" => "axe",
                "shovel" => "shovel",
                "hoe" => "hoe",
                "sword" => "sword",
                _ => continue,
            };
            return Some((kind, tag, max));
        }
    }
    None
}
/// Durability left of a held item (`i64::MAX` for something that does not wear).
pub fn remaining(item: &str, damage: u32) -> i64 {
    let max = if item == "minecraft:shears" {
        238
    } else if let Some((_, _, m)) = tool_info(item) {
        m
    } else {
        return i64::MAX;
    };
    max - i64::from(damage)
}
/// Whether breaking `block` with `item` yields nothing, as `getDrops(item).isEmpty()` does for the blocks that need
/// a tool: pickaxe-mineable blocks need a pickaxe of a tier the block is not `incorrect_for`. `mineable_pickaxe` is
/// the block tag `mineable/pickaxe`, `incorrect` the tag `incorrect_for_<tier>_tool` of the held tool's tier.
pub fn drops_empty(
    block: &str,
    item: &str,
    mineable_pickaxe: &BTreeSet<String>,
    incorrect: &dyn Fn(&str) -> BTreeSet<String>,
) -> bool {
    if !mineable_pickaxe.contains(block) {
        return false;
    }
    match tool_info(item) {
        Some(("pickaxe", tier, _)) => incorrect(tier).contains(block),
        _ => true,
    }
}
/// `BlockStateEligibilityKt.isMatureAgeTarget`: a block with an `age` property counts only when full grown.
pub fn mature(block: &str, age: Option<i32>) -> bool {
    let Some(age) = age else { return true };
    let max = match block.trim_start_matches("minecraft:") {
        "beetroots" | "nether_wart" | "sweet_berry_bush" | "frosted_ice" => 3,
        "cocoa" => 2,
        "torchflower_crop" => 1,
        "pitcher_crop" => 4,
        "kelp" | "kelp_plant" | "twisting_vines" | "weeping_vines" | "cactus" | "sugar_cane"
        | "bamboo" | "chorus_flower" | "fire" | "scaffolding" => return true,
        _ => 7,
    };
    age >= max
}

#[cfg(test)]
mod tests {
    use super::*;
    use hplug::json::json;

    fn grid(blocks: &[[i32; 3]]) -> impl FnMut([i32; 3]) -> bool {
        let set: HashSet<[i32; 3]> = blocks.iter().copied().collect();
        move |p| set.contains(&p)
    }
    #[test]
    fn settings_take_overrides_and_live_defaults() {
        let base: Value = hplug::json::from_str(include_str!("../testdata/settings.json")).unwrap();
        let s = Settings::from(&base, None);
        assert_eq!(
            (s.cooldown, s.max_chain, s.search_radius, s.delay),
            (20, 100, 1, 0)
        );
        assert!(!s.must_sneak && s.need_correct_tool && s.decrease_durability);
        let o = json!({"maxChain": 50, "searchRadius": 3, "mustSneak": null});
        let g = Settings::from(&base, Some(&o));
        assert_eq!((g.max_chain, g.search_radius, g.must_sneak), (50, 3, false));
        assert_eq!(
            Settings::from(&json!({"searchRadius": 99}), None).radius(),
            5
        );
    }
    #[test]
    fn vein_is_connected_in_26_neighbourhood_and_layered() {
        // a diagonal chain: (0,0,0) (1,1,1) (2,2,2) is one vein at radius 1; (4,4,4) is not
        let blocks = [[0, 0, 0], [1, 1, 1], [2, 2, 2], [4, 4, 4]];
        let mut t = grid(&blocks);
        let hits = collect([0, 0, 0], 1, 100, &mut t, &mut |_| true);
        assert_eq!(hits, vec![([0, 0, 0], 0), ([1, 1, 1], 1), ([2, 2, 2], 2)]);
        // radius 2 bridges the gap of one
        let mut t = grid(&[[0, 0, 0], [2, 0, 0], [4, 0, 0]]);
        assert_eq!(collect([0, 0, 0], 2, 100, &mut t, &mut |_| true).len(), 3);
    }
    #[test]
    fn max_chain_counts_the_origin() {
        let line: Vec<[i32; 3]> = (0..10).map(|x| [x, 0, 0]).collect();
        let mut t = grid(&line);
        let hits = collect([0, 0, 0], 1, 4, &mut t, &mut |_| true);
        assert_eq!(hits.len(), 4);
        assert_eq!(hits[3].0, [3, 0, 0]);
    }
    #[test]
    fn immature_blocks_are_walked_but_not_hit() {
        let mut t = grid(&[[0, 0, 0], [1, 0, 0], [2, 0, 0]]);
        let hits = collect([0, 0, 0], 1, 100, &mut t, &mut |p| p != [1, 0, 0]);
        assert_eq!(
            hits.iter().map(|h| h.0).collect::<Vec<_>>(),
            vec![[0, 0, 0], [2, 0, 0]]
        );
    }
    #[test]
    fn tools_and_durability() {
        assert_eq!(
            tool_info("minecraft:golden_pickaxe"),
            Some(("pickaxe", "gold", 32))
        );
        assert_eq!(tool_info("minecraft:stick"), None);
        assert_eq!(remaining("minecraft:iron_pickaxe", 249), 1);
        assert_eq!(remaining("minecraft:stone", 0), i64::MAX);
        assert_eq!(remaining("minecraft:shears", 38), 200);
    }
    #[test]
    fn correct_tool_rule() {
        let pick: BTreeSet<String> = ["minecraft:diamond_ore", "minecraft:stone"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let inc = |tier: &str| -> BTreeSet<String> {
            if tier == "stone" {
                ["minecraft:diamond_ore".to_string()].into()
            } else {
                BTreeSet::new()
            }
        };
        assert!(
            drops_empty(
                "minecraft:diamond_ore",
                "minecraft:stone_pickaxe",
                &pick,
                &inc
            ),
            "tier too low"
        );
        assert!(!drops_empty(
            "minecraft:diamond_ore",
            "minecraft:iron_pickaxe",
            &pick,
            &inc
        ));
        assert!(
            drops_empty("minecraft:stone", "minecraft:air", &pick, &inc),
            "bare hand"
        );
        assert!(
            !drops_empty("minecraft:dirt", "minecraft:air", &pick, &inc),
            "not a pickaxe block"
        );
    }
    #[test]
    fn crops_must_be_ripe() {
        assert!(!mature("minecraft:wheat", Some(6)));
        assert!(mature("minecraft:wheat", Some(7)));
        assert!(mature("minecraft:nether_wart", Some(3)));
        assert!(mature("minecraft:stone", None));
    }
}
