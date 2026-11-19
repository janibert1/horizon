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
        Ok(c)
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
