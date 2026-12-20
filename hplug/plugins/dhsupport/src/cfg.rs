//! DHSupport's `config.yml`: every key with the default of the Java plugin, per-world overrides
//! (`worlds.<name>.<key>`), the material map, and a flat store that `/dhs config set|get|unset` edits.
use hplug::json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default)]
pub struct Cfg {
    /// flat: `render_distance`, `worlds.world.builder_type`, `material_map.bamboo`, `update_events` (array)...
    pub map: BTreeMap<String, Value>,
}

/// The documented defaults (the `Default:` lines of the shipped config.yml).
pub fn default_of(key: &str) -> Option<Value> {
    Some(match key {
        "database_path" => json!("{datadir}/data.sqlite"),
        "render_distance" => json!(1024),
        "distant_generation_enabled" => json!(true),
        "full_data_request_concurrency_limit" => json!(20),
        "real_time_updates_enabled" => json!(true),
        "real_time_update_radius" => json!(128),
        "login_data_sync_enabled" => json!(true),
        "login_data_sync_radius" => json!(128),
        "login_data_sync_rc_limit" => json!(50),
        "max_data_transfer_speed" => json!(0),
        "generate_new_chunks" => json!(true),
        "generate_new_chunks_warning" => json!(true),
        "lod_refresh_interval" => json!(15),
        "builder_type" => json!("FullBuilder"),
        "trust_height_map" => json!(true),
        "builder_resolution" => json!(2),
        "include_non-colliding_top_layer" => json!(true),
        "use_vanilla_world_border" => json!(true),
        "vanilla_world_border_expansion" => json!("auto"),
        "scheduler_threads" => json!(4),
        "enable_dh_command_help_text" => json!(true),
        "check_for_updates" => json!(true),
        "debug" => json!(false),
        "perform_underglow_hack" => json!(false),
        "sample_biomes_3d" => json!(false),
        "scan_to_sea_level" => json!(false),
        "fast_underfill" => json!(true),
        "server_key" => json!(""),
        _ => return None,
    })
}

/// `DhsConfig` default `material_map`: hide bamboo, seagrass, kelp, and iron + diamond ores.
pub fn default_material_map() -> Vec<(&'static str, &'static str)> {
    vec![
        ("bamboo", "air"),
        ("seagrass", "water"),
        ("tall_seagrass", "water"),
        ("kelp", "water"),
        ("kelp_plant", "water"),
        ("iron_ore", "stone"),
        ("diamond_ore", "stone"),
    ]
}

impl Cfg {
    pub fn from_pairs(map: BTreeMap<String, Value>) -> Cfg {
        Cfg { map }
    }

    /// The raw value for `key` in the world named `world` (`worlds.<world>.<key>` first), else the global one, else
    /// the default.
    pub fn raw(&self, world: Option<&str>, key: &str) -> Option<Value> {
        if let Some(w) = world {
            if let Some(v) = self.map.get(&format!("worlds.{w}.{key}")) {
                return Some(v.clone());
            }
        }
        self.map.get(key).cloned().or_else(|| default_of(key))
    }
    pub fn bool(&self, world: Option<&str>, key: &str) -> bool {
        match self.raw(world, key) {
            Some(Value::Bool(b)) => b,
            Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
            _ => false,
        }
    }
    pub fn int(&self, world: Option<&str>, key: &str) -> Option<i64> {
        match self.raw(world, key)? {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }
    }
    pub fn int_or(&self, world: Option<&str>, key: &str, d: i64) -> i64 {
        self.int(world, key).unwrap_or(d)
    }
    pub fn string(&self, world: Option<&str>, key: &str) -> Option<String> {
        match self.raw(world, key)? {
            Value::String(s) => Some(s),
            Value::Null => None,
            other => Some(other.to_string()),
        }
    }
    pub fn list(&self, key: &str) -> Vec<String> {
        self.map
            .get(key)
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }
    /// `material_map.<block>` (global map; defaults when the file has no `material_map` at all).
    pub fn mapped_material(&self, block: &str) -> Option<String> {
        let has_map = self.map.keys().any(|k| k.starts_with("material_map."));
        if has_map {
            self.map
                .get(&format!("material_map.{block}"))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        } else {
            default_material_map()
                .into_iter()
                .find(|(k, _)| *k == block)
                .map(|(_, v)| v.to_owned())
        }
    }
    pub fn set(&mut self, key: &str, v: &str) {
        self.map.insert(key.to_owned(), json!(v));
    }
    pub fn unset(&mut self, key: &str) {
        self.map.remove(key);
    }
}

/// Flattens a YAML document into the store's keys.
pub fn yaml_pairs(text: &str) -> Result<BTreeMap<String, Value>, String> {
    use yaml_rust2::{Yaml, YamlLoader};
    fn conv(y: &Yaml) -> Value {
        match y {
            Yaml::Boolean(b) => json!(b),
            Yaml::Integer(i) => json!(i),
            Yaml::Real(r) => r.parse::<f64>().map(|f| json!(f)).unwrap_or(Value::Null),
            Yaml::String(s) => json!(s),
            Yaml::Array(a) => Value::Array(a.iter().map(conv).collect()),
            _ => Value::Null,
        }
    }
    fn walk(prefix: &str, y: &Yaml, out: &mut BTreeMap<String, Value>) {
        match y {
            Yaml::Hash(h) => {
                for (k, v) in h {
                    let key = k
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| k.as_i64().map(|i| i.to_string()))
                        .unwrap_or_default();
                    walk(
                        &if prefix.is_empty() {
                            key
                        } else {
                            format!("{prefix}.{key}")
                        },
                        v,
                        out,
                    );
                }
            }
            other => {
                out.insert(prefix.to_owned(), conv(other));
            }
        }
    }
    let docs = YamlLoader::load_from_str(text).map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    if let Some(d) = docs.first() {
        walk("", d, &mut out);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_live_config_gives_the_live_values() {
        // /home/jan/minecraft/plugins/DHSupport/config.yml of 19/11/2026
        let p = yaml_pairs(include_str!("../fixture/live-config.yml")).unwrap();
        let c = Cfg::from_pairs(p);
        assert_eq!(c.int(None, "render_distance"), Some(256));
        assert_eq!(c.int(None, "full_data_request_concurrency_limit"), Some(3));
        assert_eq!(c.int(None, "real_time_update_radius"), Some(64));
        assert_eq!(c.int(None, "login_data_sync_rc_limit"), Some(5));
        assert_eq!(c.int(None, "lod_refresh_interval"), Some(60));
        assert!(!c.bool(None, "generate_new_chunks"));
        assert!(c.bool(None, "distant_generation_enabled"));
        // per-world: overworld uses the fast builder, the nether a shorter render distance
        assert_eq!(
            c.string(Some("world"), "builder_type").as_deref(),
            Some("FastOverworldBuilder")
        );
        assert_eq!(
            c.string(Some("world_nether"), "builder_type").as_deref(),
            Some("FullBuilder")
        );
        assert_eq!(c.int(Some("world_nether"), "render_distance"), Some(64));
        assert_eq!(c.int(Some("world"), "render_distance"), Some(256));
        assert_eq!(c.mapped_material("iron_ore").as_deref(), Some("stone"));
        assert_eq!(c.mapped_material("dirt"), None);
        assert_eq!(c.list("update_events").len(), 7);
        assert_eq!(c.int(None, "scheduler_threads"), Some(2));
    }

    #[test]
    fn defaults_and_editing() {
        let mut c = Cfg::default();
        assert_eq!(c.int(None, "render_distance"), Some(1024));
        assert_eq!(c.mapped_material("bamboo").as_deref(), Some("air"));
        assert_eq!(c.mapped_material("seagrass").as_deref(), Some("water"));
        assert!(c.bool(None, "generate_new_chunks"));
        c.set("render_distance", "128");
        assert_eq!(c.int(None, "render_distance"), Some(128));
        c.set("worlds.world.render_distance", "32");
        assert_eq!(c.int(Some("world"), "render_distance"), Some(32));
        assert_eq!(c.int(Some("other"), "render_distance"), Some(128));
        c.unset("render_distance");
        assert_eq!(c.int(None, "render_distance"), Some(1024));
        c.set("generate_new_chunks", "false");
        assert!(!c.bool(None, "generate_new_chunks"));
    }
}
