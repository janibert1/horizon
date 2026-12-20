//! Tag resolution (`#minecraft:logs`, `#c:ores`): the game's own `data/<ns>/tags/<block|item>/<path>.json` files
//! (read with `Host::data`) and the data pack Veinminer ships for the `c` namespace (`defaults/c_ores.json`).
use hplug::json::Value;
use std::collections::BTreeSet;

pub const C_ORES: &str = include_str!("../defaults/c_ores.json");

/// `minecraft:logs` -> `data/minecraft/tags/block/logs.json`
pub fn tag_path(kind: &str, tag: &str) -> String {
    let (ns, path) = tag.split_once(':').unwrap_or(("minecraft", tag));
    format!("data/{ns}/tags/{kind}/{path}.json")
}
/// `kind` is `block` or `item`; `load` returns the text of a data file. Cycles and depth are cut at 16.
pub fn resolve(kind: &str, tag: &str, load: &dyn Fn(&str) -> Option<String>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    walk(kind, tag.trim_start_matches('#'), load, &mut out, 0);
    out
}
fn walk(
    kind: &str,
    tag: &str,
    load: &dyn Fn(&str) -> Option<String>,
    out: &mut BTreeSet<String>,
    depth: u32,
) {
    if depth > 16 {
        return;
    }
    let tag = if tag.contains(':') {
        tag.to_owned()
    } else {
        format!("minecraft:{tag}")
    };
    let text = if tag == "c:ores" && kind == "block" {
        Some(C_ORES.to_owned())
    } else {
        load(&tag_path(kind, &tag))
    };
    let Some(v) = text.and_then(|t| hplug::json::from_str::<Value>(&t).ok()) else {
        return;
    };
    for e in v["values"].as_array().into_iter().flatten() {
        let s = e.as_str().or_else(|| e["id"].as_str());
        let Some(s) = s else { continue };
        if let Some(inner) = s.strip_prefix('#') {
            walk(kind, inner, load, out, depth + 1);
        } else {
            out.insert(if s.contains(':') {
                s.to_owned()
            } else {
                format!("minecraft:{s}")
            });
        }
    }
}
/// Plain ids stay, `#tags` expand.
#[allow(dead_code)]
pub fn expand(
    kind: &str,
    entries: &[String],
    load: &dyn Fn(&str) -> Option<String>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for e in entries {
        if e.starts_with('#') {
            out.extend(resolve(kind, e, load));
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

#[cfg(test)]
mod tests {
    use super::*;
    fn files(path: &str) -> Option<String> {
        match path {
            "data/minecraft/tags/block/logs.json" => {
                Some(r##"{"values":["minecraft:oak_log","#minecraft:birch_logs"]}"##.into())
            }
            "data/minecraft/tags/block/birch_logs.json" => {
                Some(r##"{"values":["minecraft:birch_log","#minecraft:logs"]}"##.into())
            }
            _ => None,
        }
    }
    #[test]
    fn nested_tags_expand_and_cycles_stop() {
        let s = resolve("block", "#minecraft:logs", &files);
        assert_eq!(
            s.into_iter().collect::<Vec<_>>(),
            vec!["minecraft:birch_log", "minecraft:oak_log"]
        );
    }
    #[test]
    fn c_ores_is_the_shipped_pack() {
        let s = resolve("block", "#c:ores", &|_| None);
        assert!(
            s.contains("minecraft:deepslate_diamond_ore")
                && s.contains("minecraft:ancient_debris")
                && s.len() == 19
        );
    }
    #[test]
    fn plain_ids_and_unknown_tags() {
        let e = expand(
            "item",
            &[
                "minecraft:shears".into(),
                "#minecraft:nothing".into(),
                "stick".into(),
            ],
            &|_| None,
        );
        assert_eq!(
            e.into_iter().collect::<Vec<_>>(),
            vec!["minecraft:shears", "minecraft:stick"]
        );
        assert_eq!(
            tag_path("item", "minecraft:pickaxes"),
            "data/minecraft/tags/item/pickaxes.json"
        );
    }
}
