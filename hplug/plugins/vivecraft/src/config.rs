//! The Vivecraft Spigot Extension's `config.yml`: every key, default, range and enum of `Config.java`, the
//! validation `/vivecraft-server-config` applies, and the importer for the Paper plugin's file.
use hplug::json::{Map, Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Bool,
    Int(i64, i64),
    Double(f64, f64),
    Str,
    Enum(&'static [&'static str]),
    List,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: &'static str,
    pub kind: Kind,
    pub default: Value,
    /// `setNeedsReload`: a change only takes effect after a server reload (we say so, as the Java command does).
    pub needs_reload: bool,
    /// `setClientDefault`: what the client assumes when it hears nothing (`vrChanges` values are only sent when they differ).
    pub client_default: Option<Value>,
}

pub const UPDATE_TYPES: &[&str] = &["RELEASE", "BETA", "ALPHA"];
pub const BLOCKMODES: &[&str] = &["DISABLED", "WHITELIST", "BLACKLIST"];
pub const INDICATORS: &[&str] = &["NONE", "AUDIO", "VISUAL", "BOTH"];

fn e(path: &'static str, kind: Kind, default: Value) -> Entry {
    Entry {
        path,
        kind,
        default,
        needs_reload: false,
        client_default: None,
    }
}

/// All entries, in the Java declaration order (the order `/vivecraft-server-config` and the file use).
pub fn entries() -> Vec<Entry> {
    use Kind::*;
    let reload = |mut x: Entry| {
        x.needs_reload = true;
        x
    };
    let client = |mut x: Entry, v: Value| {
        x.client_default = Some(v);
        x
    };
    vec![
        e("general.checkForUpdate", Bool, json!(true)),
        e(
            "general.checkForUpdateType",
            Enum(UPDATE_TYPES),
            json!("RELEASE"),
        ),
        e("general.vr_only", Bool, json!(false)),
        e("general.vive_only", Bool, json!(false)),
        e("general.minViveVersion", Str, json!("")),
        e("general.allow_op", Bool, json!(true)),
        e("general.messageAndKickDelay", Int(100, 1000), json!(200)),
        e("general.vrFun", Bool, json!(true)),
        e("general.viveCrafting", Bool, json!(true)),
        reload(e("general.requestData", Bool, json!(true))),
        e("general.sendData", Bool, json!(true)),
        e("general.sendDataToOwner", Bool, json!(false)),
        e("general.kickPlayersOnSettingUpdate", Bool, json!(false)),
        reload(e("setSpigotSettings.enabled", Bool, json!(true))),
        reload(e(
            "setSpigotSettings.movedWronglyThreshold",
            Double(0.0, 10000.0),
            json!(15.0),
        )),
        reload(e(
            "setSpigotSettings.movedTooQuickly",
            Double(0.0, 10000.0),
            json!(64.0),
        )),
        e("permissions.groupsEnabled", Bool, json!(true)),
        e("permissions.NonVRgroup", Str, json!("vive.non-vivegroup")),
        e("permissions.VRgroup", Str, json!("vive.vivegroup")),
        e("permissions.climbperm", Str, json!("vive.climbanywhere")),
        e("messages.enabled", Bool, json!(false)),
        e(
            "messages.welcomeVR",
            Str,
            json!("&player has joined with standing VR!"),
        ),
        e(
            "messages.welcomeNonVR",
            Str,
            json!("&player has joined with Non-VR companion!"),
        ),
        e(
            "messages.welcomeSeated",
            Str,
            json!("&player has joined with seated VR!"),
        ),
        e(
            "messages.welcomeVanilla",
            Str,
            json!("&player has joined as a Muggle!"),
        ),
        e(
            "messages.leaveMessage",
            Str,
            json!("&player has disconnected from the server!"),
        ),
        e(
            "messages.deathVR",
            Str,
            json!("&player died in standing VR!"),
        ),
        e(
            "messages.deathNonVR",
            Str,
            json!("&player died in Non-VR companion!"),
        ),
        e(
            "messages.deathSeated",
            Str,
            json!("&player died in seated VR!"),
        ),
        e(
            "messages.deathVanilla",
            Str,
            json!("&player died as a Muggle!"),
        ),
        e(
            "messages.deathByMobVR",
            Str,
            json!("&player was slain by &cause in standing VR!"),
        ),
        e(
            "messages.deathByMobNonVR",
            Str,
            json!("&player was slain by &cause in Non-VR companion!"),
        ),
        e(
            "messages.deathByMobSeated",
            Str,
            json!("&player was slain by &cause in seated VR!"),
        ),
        e(
            "messages.deathByMobVanilla",
            Str,
            json!("&player was slain by &cause as a Muggle!"),
        ),
        e(
            "messages.KickViveOnly",
            Str,
            json!("This server is configured for Vivecraft players only."),
        ),
        e(
            "messages.KickVROnly",
            Str,
            json!("This server is configured for VR players only."),
        ),
        e(
            "messages.KickOutdatedViveVersion",
            Str,
            json!(
                "This server is configured to only allow Vivecraft '&minVersion' and newer. You are using Vivecraft '&userVersion'"
            ),
        ),
        e("messages.papi.mode.VR", Str, json!("VR")),
        e("messages.papi.mode.SeatedVR", Str, json!("Seated VR")),
        e("messages.papi.mode.NonVR", Str, json!("NonVR")),
        e("messages.papi.mode.Vanilla", Str, json!("No Vivecraft")),
        e(
            "vrChanges.creeperSwellDistance",
            Double(0.1, 10.0),
            json!(1.75),
        ),
        e(
            "vrChanges.mobAttackRangeAdjustment",
            Double(-0.7, 0.0),
            json!(-0.4),
        ),
        e("vrChanges.dualWielding", Bool, json!(true)),
        e("vrChanges.bootsArmorDamage", Double(0.0, 5.0), json!(0.0)),
        e(
            "vrChanges.projectileInaccuracyMultiplier",
            Double(0.0, 1.0),
            json!(1.0),
        ),
        e("vrChanges.allowFasterBlockBreaking", Bool, json!(true)),
        e("vrChanges.allowRoomscaleShieldBlocking", Bool, json!(true)),
        e("vrChanges.roomscaleShieldCooldown", Int(0, 1000), json!(0)),
        e(
            "vrChanges.roomscaleShieldCooldownDamageTrigger",
            Double(0.0, 100.0),
            json!(3.0),
        ),
        e("vrChanges.allowAttacksWhileBlocking", Bool, json!(true)),
        client(
            e(
                "vrChanges.bow.standingMultiplier",
                Double(1.0, 10.0),
                json!(1.5),
            ),
            json!(2.0),
        ),
        e(
            "vrChanges.bow.seatedMultiplier",
            Double(1.0, 10.0),
            json!(1.0),
        ),
        client(
            e(
                "vrChanges.bow.standingHeadshotMultiplier",
                Double(1.0, 10.0),
                json!(2.0),
            ),
            json!(3.0),
        ),
        client(
            e(
                "vrChanges.bow.seatedHeadshotMultiplier",
                Double(1.0, 10.0),
                json!(1.5),
            ),
            json!(2.0),
        ),
        e(
            "vrChanges.bow.vanillaHeadshotMultiplier",
            Double(1.0, 10.0),
            json!(1.0),
        ),
        e(
            "vrChanges.bow.headshotIndicator",
            Enum(INDICATORS),
            json!("BOTH"),
        ),
        e("pvp.notifyBlockedDamage", Bool, json!(false)),
        e("pvp.VRvsVR", Bool, json!(true)),
        e("pvp.SEATEDVRvsSEATEDVR", Bool, json!(true)),
        e("pvp.VRvsNONVR", Bool, json!(true)),
        e("pvp.SEATEDVRvsNONVR", Bool, json!(true)),
        e("pvp.VRvsSEATEDVR", Bool, json!(true)),
        e("climbey.enabled", Bool, json!(false)),
        e("climbey.foodExhaustion", Bool, json!(true)),
        e("climbey.blockmode", Enum(BLOCKMODES), json!("DISABLED")),
        e(
            "climbey.blocklist",
            List,
            json!(["white_wool", "dirt", "grass_block"]),
        ),
        e("crawling.enabled", Bool, json!(true)),
        e("teleport.enabled", Bool, json!(true)),
        e("teleport.foodExhaustion", Bool, json!(false)),
        e("teleport.limitedSurvival", Bool, json!(false)),
        e("teleport.upLimit", Int(1, 16), json!(4)),
        e("teleport.downLimit", Int(1, 16), json!(4)),
        e("teleport.horizontalLimit", Int(1, 32), json!(16)),
        e("worldScale.limitRange", Bool, json!(false)),
        e("worldScale.min", Double(0.1, 100.0), json!(0.5)),
        e("worldScale.max", Double(0.1, 100.0), json!(2.0)),
        e("settingOverrides.thirdPersonItems", Bool, json!(false)),
        e(
            "settingOverrides.thirdPersonItemsCustom",
            Bool,
            json!(false),
        ),
        e("vrSwitching.enabled", Bool, json!(true)),
        e("debug.debugLogging", Bool, json!(false)),
        e("debug.particles.enabled", Bool, json!(false)),
        e("debug.particles.opOnly", Bool, json!(true)),
        e("debug.particles.vrDevices", Bool, json!(false)),
        e("debug.particles.vrHead", Bool, json!(false)),
        e("debug.particles.headHitbox", Bool, json!(false)),
    ]
}

#[derive(Clone, Debug, PartialEq)]
pub enum SetError {
    /// `vivecraft.command.number.invalid`
    NotANumber(String),
    /// `vivecraft.command.number.outOfRange`: value, min, max
    OutOfRange(String, String, String),
    /// `vivecraft.command.invalid`: not a valid value of this enum
    Invalid(String),
    /// `vivecraft.command.list.set`
    ListSet,
}

#[derive(Clone, Debug)]
pub struct Config {
    table: Vec<Entry>,
    values: BTreeMap<String, Value>,
}

fn num_text(v: &Value) -> String {
    match v {
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap();
            if f.fract() == 0.0 {
                format!("{f:.1}")
            } else {
                format!("{f}")
            }
        }
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Java's `String.valueOf(Object)` of a config value, as the command prints it.
pub fn display(v: &Value) -> String {
    match v {
        Value::Array(a) => format!("[{}]", a.iter().map(display).collect::<Vec<_>>().join(", ")),
        other => num_text(other),
    }
}

impl Config {
    pub fn defaults() -> Config {
        Config {
            table: entries(),
            values: BTreeMap::new(),
        }
    }

    pub fn entry(&self, path: &str) -> Option<&Entry> {
        self.table.iter().find(|x| x.path == path)
    }
    pub fn entries(&self) -> &[Entry] {
        &self.table
    }
    pub fn get(&self, path: &str) -> Value {
        match (self.values.get(path), self.entry(path)) {
            (Some(v), _) => v.clone(),
            (None, Some(e)) => e.default.clone(),
            _ => Value::Null,
        }
    }
    pub fn is_default(&self, path: &str) -> bool {
        self.entry(path)
            .is_some_and(|e| self.get(path) == e.default)
    }
    /// `isClientDefault`: equal to the client default when there is one, else to the default.
    pub fn is_client_default(&self, path: &str) -> bool {
        match self.entry(path).and_then(|e| e.client_default.clone()) {
            Some(c) => self.get(path) == c,
            None => self.is_default(path),
        }
    }
    pub fn b(&self, path: &str) -> bool {
        self.get(path).as_bool().unwrap_or(false)
    }
    pub fn i(&self, path: &str) -> i64 {
        self.get(path).as_i64().unwrap_or(0)
    }
    pub fn f(&self, path: &str) -> f64 {
        self.get(path).as_f64().unwrap_or(0.0)
    }
    pub fn s(&self, path: &str) -> String {
        self.get(path).as_str().unwrap_or("").to_owned()
    }
    pub fn list(&self, path: &str) -> Vec<String> {
        self.get(path)
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A value of the right shape for the entry, or None.
    fn coerce(entry: &Entry, v: &Value) -> Option<Value> {
        match &entry.kind {
            Kind::Bool => v.as_bool().map(Value::Bool),
            Kind::Int(..) => v.as_i64().map(|n| json!(n)).or_else(|| {
                v.as_f64()
                    .filter(|f| f.fract() == 0.0)
                    .map(|f| json!(f as i64))
            }),
            Kind::Double(..) => v.as_f64().map(|f| json!(f)),
            Kind::Str => v.as_str().map(|s| json!(s)),
            Kind::Enum(vals) => v
                .as_str()
                .and_then(|s| vals.iter().find(|x| x.eq_ignore_ascii_case(s)))
                .map(|s| json!(s)),
            Kind::List => v
                .as_array()
                .map(|a| json!(a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>())),
        }
    }

    /// `ConfigBuilder.checktSingle`: a wrong type or an out-of-range number is replaced by the default (warning text).
    fn valid(entry: &Entry, v: &Value) -> Result<Value, String> {
        let Some(c) = Config::coerce(entry, v) else {
            return Err(format!(
                "'{}' is not a valid value for '{}'.",
                display(v),
                entry.path
            ));
        };
        match &entry.kind {
            Kind::Int(lo, hi) if c.as_i64().is_some_and(|n| n < *lo || n > *hi) => Err(format!(
                "'{}' is out of the valid range [{},{}] for {}.",
                display(&c),
                lo,
                hi,
                entry.path
            )),
            Kind::Double(lo, hi) if c.as_f64().is_some_and(|n| n < *lo || n > *hi) => Err(format!(
                "'{}' is out of the valid range [{},{}] for {}.",
                display(&c),
                num_text(&json!(lo)),
                num_text(&json!(hi)),
                entry.path
            )),
            _ => Ok(c),
        }
    }

    /// Loads `{path: value}` pairs (the store, or a parsed YAML); returns the warnings for what was reset.
    pub fn load(&mut self, pairs: &BTreeMap<String, Value>) -> Vec<String> {
        let mut warnings = vec![];
        self.values.clear();
        for entry in self.table.clone() {
            let Some(v) = pairs.get(entry.path) else {
                continue;
            };
            match Config::valid(&entry, v) {
                Ok(c) => {
                    if c != entry.default {
                        self.values.insert(entry.path.to_owned(), c);
                    }
                }
                Err(w) => warnings.push(w),
            }
        }
        warnings
    }

    pub fn to_pairs(&self) -> BTreeMap<String, Value> {
        self.table
            .iter()
            .map(|e| (e.path.to_owned(), self.get(e.path)))
            .collect()
    }

    pub fn reset(&mut self, path: &str) -> Option<Value> {
        let e = self.entry(path)?.clone();
        self.values.remove(path);
        Some(e.default)
    }

    /// `/vivecraft-server-config <path> set <value>`.
    pub fn set_text(&mut self, path: &str, text: &str) -> Result<Value, SetError> {
        let e = self
            .entry(path)
            .ok_or_else(|| SetError::Invalid(text.to_owned()))?
            .clone();
        let v = match &e.kind {
            Kind::List => return Err(SetError::ListSet),
            Kind::Int(lo, hi) => {
                let d: f64 = text
                    .parse()
                    .map_err(|_| SetError::NotANumber(text.to_owned()))?;
                if d < *lo as f64 || d > *hi as f64 {
                    return Err(SetError::OutOfRange(
                        text.to_owned(),
                        lo.to_string(),
                        hi.to_string(),
                    ));
                }
                // Integer.parseInt on "3.5" throws NumberFormatException: the Java command reports an invalid number
                json!(
                    text.parse::<i64>()
                        .map_err(|_| SetError::NotANumber(text.to_owned()))?
                )
            }
            Kind::Double(lo, hi) => {
                let d: f64 = text
                    .parse()
                    .map_err(|_| SetError::NotANumber(text.to_owned()))?;
                if d < *lo || d > *hi {
                    return Err(SetError::OutOfRange(
                        text.to_owned(),
                        num_text(&json!(lo)),
                        num_text(&json!(hi)),
                    ));
                }
                json!(d)
            }
            Kind::Enum(vals) => match vals.iter().find(|x| x.eq_ignore_ascii_case(text)) {
                Some(v) => json!(v),
                None => return Err(SetError::Invalid(text.to_owned())),
            },
            Kind::Bool => json!(text.eq_ignore_ascii_case("true")),
            Kind::Str => json!(text),
        };
        if v == e.default {
            self.values.remove(path);
        } else {
            self.values.insert(path.to_owned(), v.clone());
        }
        Ok(v)
    }

    /// `add` / `remove` on a string list; false when nothing changed ("already in the list" for an add).
    pub fn list_edit(&mut self, path: &str, add: bool, value: &str) -> Option<bool> {
        let e = self.entry(path)?.clone();
        if e.kind != Kind::List {
            return None;
        }
        let mut list = self.list(path);
        let changed = if add {
            if list.iter().any(|x| x == value) {
                false
            } else {
                list.push(value.to_owned());
                true
            }
        } else {
            let n = list.len();
            list.retain(|x| x != value);
            true || n != list.len()
        };
        let v = json!(list);
        if v == e.default {
            self.values.remove(path);
        } else {
            self.values.insert(path.to_owned(), v);
        }
        Some(changed)
    }

    /// `vrChanges.*` values the client would not assume, for `SERVER_VR_CHANGES`.
    pub fn vr_changes(&self) -> Vec<(String, String)> {
        self.table
            .iter()
            .filter(|e| e.path.starts_with("vrChanges") && !self.is_client_default(e.path))
            .map(|e| (e.path.to_owned(), display(&self.get(e.path))))
            .collect()
    }
}

/// Flattens a Paper `config.yml` into `{path: value}` (nested keys joined by `.`).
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
                    let p = if prefix.is_empty() {
                        key
                    } else {
                        format!("{prefix}.{key}")
                    };
                    walk(&p, v, out);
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

pub fn pairs_to_json(p: &BTreeMap<String, Value>) -> Value {
    let mut m = Map::new();
    for (k, v) in p {
        m.insert(k.clone(), v.clone());
    }
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_live_config_file() {
        // verbatim keys/values of /home/jan/minecraft/plugins/Vivecraft-Spigot-Extension/config.yml (19/11/2026),
        // which still holds every default: the importer must give back exactly the defaults
        let yaml = include_str!("../fixture/live-config.yml");
        let pairs = yaml_pairs(yaml).unwrap();
        let mut c = Config::defaults();
        let warnings = c.load(&pairs);
        assert!(warnings.is_empty(), "{warnings:?}");
        for e in entries() {
            assert!(pairs.contains_key(e.path), "live file lacks {}", e.path);
            if e.path != "climbey.blocklist" {
                assert_eq!(c.get(e.path), e.default, "{}", e.path);
            }
        }
        assert_eq!(
            c.s("messages.KickOutdatedViveVersion"),
            "This server is configured to only allow Vivecraft '&minVersion' and newer. You are using Vivecraft '&userVersion'"
        );
        // the live file carries the pre-1.13 block list; it is kept as written
        assert_eq!(c.list("climbey.blocklist"), ["wool:0", "dirt", "grass"]);
    }

    #[test]
    fn set_validation_follows_the_command() {
        let mut c = Config::defaults();
        assert_eq!(
            c.set_text("teleport.upLimit", "99"),
            Err(SetError::OutOfRange("99".into(), "1".into(), "16".into()))
        );
        assert_eq!(
            c.set_text("teleport.upLimit", "abc"),
            Err(SetError::NotANumber("abc".into()))
        );
        assert_eq!(
            c.set_text("teleport.upLimit", "3.5"),
            Err(SetError::NotANumber("3.5".into()))
        );
        assert_eq!(c.set_text("teleport.upLimit", "7"), Ok(json!(7)));
        assert_eq!(c.i("teleport.upLimit"), 7);
        assert_eq!(c.set_text("worldScale.max", "3"), Ok(json!(3.0)));
        assert_eq!(
            c.set_text("worldScale.max", "0.05"),
            Err(SetError::OutOfRange(
                "0.05".into(),
                "0.1".into(),
                "100.0".into()
            ))
        );
        assert_eq!(
            c.set_text("climbey.blockmode", "whitelist"),
            Ok(json!("WHITELIST"))
        );
        assert_eq!(
            c.set_text("climbey.blockmode", "sometimes"),
            Err(SetError::Invalid("sometimes".into()))
        );
        // Boolean.parseBoolean: anything that is not "true" is false
        assert_eq!(c.set_text("general.vr_only", "yes"), Ok(json!(false)));
        assert_eq!(c.set_text("general.vr_only", "TRUE"), Ok(json!(true)));
        assert_eq!(c.set_text("climbey.blocklist", "x"), Err(SetError::ListSet));
        assert_eq!(c.list_edit("climbey.blocklist", true, "stone"), Some(true));
        assert_eq!(c.list_edit("climbey.blocklist", true, "stone"), Some(false));
        assert_eq!(
            c.list("climbey.blocklist"),
            ["white_wool", "dirt", "grass_block", "stone"]
        );
        assert_eq!(
            c.reset("climbey.blocklist"),
            Some(json!(["white_wool", "dirt", "grass_block"]))
        );
        assert!(c.is_default("climbey.blocklist"));
    }

    #[test]
    fn wrong_values_in_a_file_fall_back_to_the_default() {
        let mut p = BTreeMap::new();
        p.insert("teleport.upLimit".to_owned(), json!(100));
        p.insert("general.vr_only".to_owned(), json!("maybe"));
        p.insert("pvp.VRvsVR".to_owned(), json!(false));
        p.insert("climbey.blockmode".to_owned(), json!("blacklist"));
        let mut c = Config::defaults();
        let w = c.load(&p);
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(c.i("teleport.upLimit"), 4);
        assert!(!c.b("general.vr_only") && !c.b("pvp.VRvsVR"));
        assert_eq!(c.s("climbey.blockmode"), "BLACKLIST");
    }

    #[test]
    fn vr_changes_only_list_what_the_client_would_not_assume() {
        let mut c = Config::defaults();
        let ch = c.vr_changes();
        // defaults: the three bow multipliers differ from the client defaults (2.0, 3.0, 2.0); nothing else does
        let keys: Vec<&str> = ch.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "vrChanges.bow.standingMultiplier",
                "vrChanges.bow.standingHeadshotMultiplier",
                "vrChanges.bow.seatedHeadshotMultiplier"
            ]
        );
        assert_eq!(ch[0].1, "1.5");
        c.set_text("vrChanges.dualWielding", "false").unwrap();
        c.set_text("vrChanges.bow.standingMultiplier", "2").unwrap();
        let ch = c.vr_changes();
        assert!(
            ch.iter()
                .any(|(k, v)| k == "vrChanges.dualWielding" && v == "false")
        );
        assert!(
            !ch.iter()
                .any(|(k, _)| k == "vrChanges.bow.standingMultiplier")
        );
    }
}
