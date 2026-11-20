use std::{collections::BTreeMap, path::Path};
use yaml_rust2::{Yaml, YamlLoader};

/// All original config names/defaults are retained, including per-world overrides.
#[derive(Clone, Debug)]
pub struct Config {
    pub values: BTreeMap<String, Yaml>,
    pub worlds: BTreeMap<String, BTreeMap<String, Yaml>>,
}
impl Default for Config {
    fn default() -> Self {
        Self::parse(include_str!("../config.yml")).expect("bundled config")
    }
}
impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let doc = YamlLoader::load_from_str(text).map_err(|e| e.to_string())?;
        if doc.is_empty() || matches!(doc.first(), Some(Yaml::Null)) {
            return Ok(Self {
                values: BTreeMap::new(),
                worlds: BTreeMap::new(),
            });
        }
        let map = doc
            .first()
            .and_then(Yaml::as_hash)
            .ok_or("config must be a YAML mapping")?;
        let mut values = BTreeMap::new();
        let mut worlds = BTreeMap::new();
        for (key, val) in map {
            let key = key.as_str().ok_or("config keys must be strings")?;
            if key == "worlds" {
                if let Some(w) = val.as_hash() {
                    for (name, settings) in w {
                        if let (Some(name), Some(settings)) = (name.as_str(), settings.as_hash()) {
                            worlds.insert(
                                name.into(),
                                settings
                                    .iter()
                                    .filter_map(|(k, v)| k.as_str().map(|k| (k.into(), v.clone())))
                                    .collect(),
                            );
                        }
                    }
                }
            } else {
                values.insert(key.into(), val.clone());
            }
        }
        let c = Self { values, worlds };
        let p = c.string("table-prefix", "co_");
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("invalid table-prefix".into());
        }
        if c.boolean("use-mysql", false) {
            return Err("MySQL backend is not implemented; keep use-mysql: false".into());
        }
        if let Some(owners) = c.values.get("horizon-owner-uuids") {
            let owners = owners
                .as_hash()
                .ok_or("horizon-owner-uuids must be a mapping")?;
            if owners.len() > 4096 {
                return Err("owner UUID map exceeds 4096 entries".into());
            }
            for (name, _) in owners {
                let name = name.as_str().ok_or("owner name must be a string")?;
                if name.is_empty() || name.len() > 64 {
                    return Err("invalid historical owner name".into());
                }
                c.owner_uuid(name)?;
            }
        }
        Ok(c)
    }
    pub fn owner_uuid(&self, name: &str) -> Result<Option<[i32; 4]>, String> {
        let Some(owners) = self.values.get("horizon-owner-uuids") else {
            return Ok(None);
        };
        let owners = owners
            .as_hash()
            .ok_or("horizon-owner-uuids must be a mapping")?;
        let Some(value) = owners.get(&Yaml::String(name.into())) else {
            return Ok(None);
        };
        let value = value.as_str().ok_or("owner UUID must be a string")?;
        let canonical = value.replace('-', "");
        if canonical.len() != 32 || !canonical.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid reviewed owner UUID".into());
        }
        let uuid =
            u128::from_str_radix(&canonical, 16).map_err(|_| "invalid reviewed owner UUID")?;
        if uuid == 0 {
            return Err("reviewed owner UUID must not be nil".into());
        }
        Ok(Some(std::array::from_fn(|i| {
            (uuid >> (96 - 32 * i)) as i32
        })))
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            std::fs::create_dir_all(path.parent().ok_or("config parent")?)
                .map_err(|e| e.to_string())?;
            std::fs::write(path, include_str!("../config.yml")).map_err(|e| e.to_string())?;
        }
        let mut c = Self::default();
        let custom = Self::parse(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)?;
        c.values.extend(custom.values);
        c.worlds = custom.worlds;
        // CoreProtect loads <world>.yml beside config.yml, inheriting missing values globally.
        // File names identify worlds; language.yml belongs to the message loader.
        let parent = path.parent().ok_or("config parent")?;
        for entry in std::fs::read_dir(parent).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
                continue;
            }
            let file = entry.path();
            if file.extension().and_then(|s| s.to_str()) != Some("yml")
                || file == path
                || file.file_name().and_then(|s| s.to_str()) == Some("language.yml")
            {
                continue;
            }
            if entry.metadata().map_err(|e| e.to_string())?.len() > 1_048_576 {
                return Err("world config exceeds 1 MiB".into());
            }
            let Some(world) = file.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let settings =
                Self::parse(&std::fs::read_to_string(&file).map_err(|e| e.to_string())?)?;
            if c.worlds.len() >= 1024 && !c.worlds.contains_key(world) {
                return Err("too many world configs".into());
            }
            c.worlds
                .entry(world.into())
                .or_default()
                .extend(settings.values);
        }
        Ok(c)
    }
    pub fn boolean(&self, k: &str, d: bool) -> bool {
        self.values.get(k).and_then(Yaml::as_bool).unwrap_or(d)
    }
    pub fn integer(&self, k: &str, d: i64) -> i64 {
        self.values.get(k).and_then(Yaml::as_i64).unwrap_or(d)
    }
    pub fn string(&self, k: &str, d: &str) -> String {
        self.values
            .get(k)
            .and_then(Yaml::as_str)
            .unwrap_or(d)
            .into()
    }
    pub fn enabled(&self, world: &str, key: &str) -> bool {
        self.worlds
            .get(crate::data::world_alias(world))
            .and_then(|w| w.get(key))
            .and_then(Yaml::as_bool)
            .unwrap_or_else(|| self.boolean(key, true))
    }
    /// Environmental housekeeping (leaf distance/redstone state) is not a block break/place.
    pub fn record_block(
        &self,
        world: &str,
        cause: &str,
        player: bool,
        old: &str,
        new: &str,
        metadata_changed: bool,
    ) -> bool {
        let cause = if let Some(cause) = cause.strip_prefix("api:") {
            if !self.boolean("api-enabled", true) {
                return false;
            }
            cause
        } else {
            cause
        };
        if !player && cause.is_empty() && old == new && !metadata_changed {
            return false;
        }
        let key = match cause {
            "explosion" => "explosions",
            "buckets" => "buckets",
            "entity-change" => "entity-change",
            "block-movement" => "block-movement",
            "piston" | "pistons" => "pistons",
            "block-burn" => "block-burn",
            "block-ignite" => "block-ignite",
            "water-flow" => "water-flow",
            "lava-flow" => "lava-flow",
            "worldedit" => "worldedit",
            "tree-growth" => "tree-growth",
            "vine-growth" => "vine-growth",
            "mushroom-growth" => "mushroom-growth",
            "leaf-decay" => "leaf-decay",
            _ => {
                if matches!(old, "minecraft:nether_portal" | "minecraft:end_portal")
                    || matches!(new, "minecraft:nether_portal" | "minecraft:end_portal")
                {
                    "portals"
                } else if player {
                    if matches!(new, "minecraft:air" | "minecraft:cave_air") {
                        "block-break"
                    } else {
                        "block-place"
                    }
                } else if new == "minecraft:water" || old == "minecraft:water" {
                    "water-flow"
                } else if new == "minecraft:lava" || old == "minecraft:lava" {
                    "lava-flow"
                } else if new.contains("fire") {
                    "block-ignite"
                } else if old.contains("leaves") && new.ends_with(":air") {
                    "leaf-decay"
                } else if old.contains("sapling") || new.contains("log") {
                    "tree-growth"
                } else if new.contains("mushroom") {
                    "mushroom-growth"
                } else if new.contains("vine") {
                    "vine-growth"
                } else if new.contains("sculk") {
                    "sculk-spread"
                } else {
                    "natural-break"
                }
            }
        };
        self.enabled(world, key)
    }
    pub fn capacity(&self) -> usize {
        self.integer("horizon-queue-capacity", 65536)
            .clamp(64, 1_000_000) as usize
    }
    pub fn timeout_ms(&self) -> u64 {
        self.integer("horizon-query-timeout-ms", 3000)
            .clamp(10, 30000) as u64
    }
    pub fn max_rows(&self) -> usize {
        self.integer("horizon-max-operation-rows", 100000)
            .clamp(1, 1000000) as usize
    }
}

/// CoreProtect 23.1's normal interaction group, separate from mutable block snapshots.
/// Source material names are canonical registry names, not block-state numeric ids.
pub fn interaction_material(material: &str) -> bool {
    let name = material.strip_prefix("minecraft:").unwrap_or(material);
    name.ends_with("_door")
        || name.ends_with("_trapdoor")
        || name.ends_with("_fence_gate")
        || name.ends_with("_button")
        || name.ends_with("_shulker_box")
        || matches!(
            name,
            "dispenser"
                | "note_block"
                | "chest"
                | "furnace"
                | "lever"
                | "repeater"
                | "brewing_stand"
                | "anvil"
                | "chipped_anvil"
                | "damaged_anvil"
                | "ender_chest"
                | "trapped_chest"
                | "comparator"
                | "hopper"
                | "dropper"
                | "shulker_box"
                | "barrel"
                | "blast_furnace"
                | "grindstone"
                | "loom"
                | "smoker"
                | "crafting_table"
                | "cartography_table"
                | "enchanting_table"
                | "smithing_table"
                | "stonecutter"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn environmental_state_housekeeping_does_not_saturate_block_history() {
        let c = Config::default();
        assert!(!c.record_block(
            "world",
            "",
            false,
            "minecraft:oak_leaves",
            "minecraft:oak_leaves",
            false
        ));
        assert!(c.record_block(
            "world",
            "",
            true,
            "minecraft:oak_leaves",
            "minecraft:oak_leaves",
            false
        ));
        assert!(c.record_block(
            "world",
            "tree-growth",
            false,
            "minecraft:oak_leaves",
            "minecraft:oak_leaves",
            false
        ));
        assert!(c.record_block(
            "world",
            "",
            false,
            "minecraft:stone",
            "minecraft:air",
            false
        ));
        assert!(!c.record_block(
            "world",
            "water-flow",
            false,
            "minecraft:air",
            "minecraft:water",
            false
        ));
    }
    #[test]
    fn source_specific_flags_gate_api_buckets_and_entity_changes() {
        let c = Config::parse(
            "api-enabled: false\nbuckets: false\nentity-change: false\nportals: false\n",
        )
        .unwrap();
        assert!(!c.record_block(
            "world",
            "api:worldedit",
            true,
            "minecraft:air",
            "minecraft:stone",
            false
        ));
        assert!(c.record_block(
            "world",
            "worldedit",
            true,
            "minecraft:air",
            "minecraft:stone",
            false
        ));
        assert!(!c.record_block(
            "world",
            "buckets",
            true,
            "minecraft:air",
            "minecraft:water",
            false
        ));
        assert!(c.record_block("world", "", true, "minecraft:air", "minecraft:water", false));
        assert!(!c.record_block(
            "world",
            "entity-change",
            false,
            "minecraft:stone",
            "minecraft:air",
            false
        ));
        assert!(!c.record_block(
            "world",
            "",
            false,
            "minecraft:air",
            "minecraft:nether_portal",
            false
        ));
    }
    #[test]
    fn world_files_inherit_global_settings_and_reload_without_reading_language() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("co-config-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("config.yml");
        std::fs::write(
            &path,
            "block-break: true\nplayer-messages: false\nworlds:\n  world:\n    block-break: true\n",
        )
        .unwrap();
        std::fs::write(root.join("world.yml"), "block-break: false\n").unwrap();
        std::fs::write(root.join("world_nether.yml"), "player-messages: true\n").unwrap();
        std::fs::write(root.join("language.yml"), "[ intentionally not valid YAML").unwrap();
        std::fs::write(root.join("world_the_end.yml"), "# all values inherited\n").unwrap();
        let config = Config::load(&path).unwrap();
        assert!(!config.enabled("minecraft:overworld", "block-break"));
        assert!(!config.enabled("minecraft:overworld", "player-messages"));
        assert!(config.enabled("minecraft:the_nether", "block-break"));
        assert!(config.enabled("minecraft:the_nether", "player-messages"));
        assert!(config.enabled("minecraft:the_end", "block-break"));
        std::fs::write(root.join("world.yml"), "block-break: true\n").unwrap();
        assert!(Config::load(&path).unwrap().enabled("world", "block-break"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
