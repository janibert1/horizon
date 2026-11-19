use hplug_plugin_worldedit::geometry::{Pos, Region};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Domain {
    #[serde(default, rename = "unique-ids")]
    pub uuids: BTreeSet<String>,
    #[serde(default)]
    pub players: BTreeSet<String>,
    #[serde(default)]
    pub groups: BTreeSet<String>,
}
fn uuid_key(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}
impl Domain {
    pub fn contains(&self, s: &Subject) -> bool {
        self.uuids.iter().any(|u| uuid_key(u) == uuid_key(&s.uuid))
            || self.players.iter().any(|n| n.eq_ignore_ascii_case(&s.name))
            || self
                .groups
                .iter()
                .any(|g| s.groups.iter().any(|n| n.eq_ignore_ascii_case(g)))
    }
    pub fn add(&mut self, s: &str) {
        if let Some(g) = s.strip_prefix("g:") {
            self.groups.insert(g.to_lowercase());
        } else if s.chars().filter(|c| *c != '-').count() == 32
            && s.chars()
                .filter(|c| *c != '-')
                .all(|c| c.is_ascii_hexdigit())
        {
            self.uuids.insert(uuid_key(s));
        } else {
            self.players.insert(s.to_lowercase());
        }
    }
    pub fn remove(&mut self, s: &str) {
        if let Some(g) = s.strip_prefix("g:") {
            self.groups.retain(|x| !x.eq_ignore_ascii_case(g));
        } else {
            self.uuids.retain(|x| uuid_key(x) != uuid_key(s));
            self.players.retain(|x| !x.eq_ignore_ascii_case(s));
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Subject {
    pub uuid: String,
    pub name: String,
    pub groups: Vec<String>,
    pub bypass: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ProtectedRegion {
    pub id: String,
    pub shape: Region,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub members: Domain,
    #[serde(default)]
    pub owners: Domain,
    #[serde(default)]
    pub flags: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct World {
    #[serde(default)]
    pub regions: BTreeMap<String, ProtectedRegion>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Store {
    #[serde(default)]
    pub worlds: BTreeMap<String, World>,
}
impl Store {
    pub fn world(&self, dimension: &str) -> Option<&World> {
        self.worlds.get(dimension)
    }
    pub fn world_mut(&mut self, dimension: &str) -> &mut World {
        self.worlds.entry(dimension.into()).or_default()
    }
}
/// The installed heal/feed handlers cap each change to the flag's bounds;
/// a zero delay immediately selects the corresponding bound.
pub fn vital_change(current: f64, amount: f64, min: f64, max: f64, immediate: bool) -> f64 {
    if amount == 0.0 || min > max {
        return current;
    }
    if amount > 0.0 {
        if current >= max {
            current
        } else if immediate {
            max
        } else {
            (current + amount).min(max)
        }
    } else if current <= min {
        current
    } else if immediate {
        min
    } else {
        (current + amount).max(min)
    }
}
/// Permission patterns used by the installed WorldGuard RegionPermissionModel.
/// Owners may also use the member permission; outsiders use the unqualified node.
pub fn permission_nodes(action: &str, id: &str, member: bool, owner: bool) -> Vec<String> {
    if owner {
        vec![
            format!("worldguard.region.{action}.own.{id}"),
            format!("worldguard.region.{action}.member.{id}"),
        ]
    } else if member {
        vec![format!("worldguard.region.{action}.member.{id}")]
    } else {
        vec![format!("worldguard.region.{action}.{id}")]
    }
}
impl World {
    pub fn validate(&self) -> Result<(), String> {
        for (id, r) in &self.regions {
            if id != &r.id {
                return Err("Region key mismatch".into());
            }
            let mut seen = BTreeSet::new();
            let mut cur = Some(id.as_str());
            while let Some(id) = cur {
                if !seen.insert(id) {
                    return Err(format!("Region parent cycle: {id}"));
                }
                let r = self
                    .regions
                    .get(id)
                    .ok_or_else(|| format!("Missing parent region {id}"))?;
                cur = r.parent.as_deref();
            }
        }
        Ok(())
    }
    pub fn association(&self, r: &ProtectedRegion, s: &Subject) -> (bool, bool) {
        let mut member = false;
        let mut owner = false;
        let mut cur = Some(r);
        let mut seen = BTreeSet::new();
        while let Some(r) = cur {
            if !seen.insert(&r.id) {
                break;
            }
            owner |= r.owners.contains(s);
            member |= r.members.contains(s);
            cur = r.parent.as_ref().and_then(|id| self.regions.get(id));
        }
        (member || owner, owner)
    }
    fn inherited<'a>(
        &'a self,
        r: &'a ProtectedRegion,
        flag: &str,
    ) -> Option<(&'a Value, &'a ProtectedRegion)> {
        let mut cur = Some(r);
        let mut seen = BTreeSet::new();
        while let Some(r) = cur {
            if !seen.insert(&r.id) {
                break;
            }
            if let Some(v) = r.flags.get(flag) {
                return Some((v, r));
            }
            cur = r.parent.as_ref().and_then(|id| self.regions.get(id));
        }
        None
    }
    fn group_applies(
        &self,
        r: &ProtectedRegion,
        source: &ProtectedRegion,
        flag: &str,
        s: &Subject,
    ) -> bool {
        let (m, o) = self.association(r, s);
        let default = if matches!(flag, "entry" | "exit") {
            "non_members"
        } else {
            "all"
        };
        let g = source
            .flags
            .get(&format!("{flag}-group"))
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_lowercase()
            .replace('-', "_");
        match g.as_str() {
            "all" | "everyone" => true,
            "members" => m,
            "owners" => o,
            "nonmembers" | "non_members" => !m,
            "nonowners" | "non_owners" => !o,
            _ => false,
        }
    }
    pub fn applicable(&self, p: Pos) -> Vec<&ProtectedRegion> {
        let mut v: Vec<_> = self
            .regions
            .values()
            .filter(|r| r.shape.contains(p))
            .collect();
        let ancestor = |a: &ProtectedRegion, b: &ProtectedRegion| {
            let mut cur = b.parent.as_deref();
            let mut seen = BTreeSet::new();
            while let Some(id) = cur {
                if id == a.id {
                    return true;
                }
                if !seen.insert(id) {
                    break;
                }
                cur = self.regions.get(id).and_then(|r| r.parent.as_deref());
            }
            false
        };
        v.sort_by(|a, b| {
            b.priority.cmp(&a.priority).then_with(|| {
                if ancestor(a, b) {
                    std::cmp::Ordering::Greater
                } else if ancestor(b, a) {
                    std::cmp::Ordering::Less
                } else {
                    a.id.cmp(&b.id)
                }
            })
        });
        v
    }
    /// Explicit values: child value before parent; highest defined priority; deny wins a state tie.
    /// __global__ is consulted only when no local region supplies that flag.
    pub fn value(&self, p: Pos, s: &Subject, flag: &str) -> Option<Value> {
        let applicable = self.applicable(p);
        let mut priority = None;
        let mut found = None;
        let mut parents = BTreeSet::new();
        for r in applicable
            .iter()
            .copied()
            .filter(|r| !matches!(r.shape, Region::Global))
        {
            if priority.is_some_and(|n| r.priority < n) {
                break;
            }
            if parents.contains(&r.id) {
                continue;
            }
            if let Some((v, source)) = self.inherited(r, flag)
                && self.group_applies(r, source, flag, s)
            {
                priority = Some(r.priority);
                if v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("deny")) {
                    return Some(Value::String("deny".into()));
                }
                found.get_or_insert_with(|| v.clone());
            }
            let mut cur = r.parent.as_deref();
            while let Some(id) = cur {
                if !parents.insert(id.to_owned()) {
                    break;
                }
                cur = self.regions.get(id).and_then(|r| r.parent.as_deref());
            }
            if flag == "build"
                && !self.inherited(r, "passthrough").is_some_and(|(v, source)| {
                    v.as_str() == Some("allow") && self.group_applies(r, source, "passthrough", s)
                })
            {
                priority = Some(r.priority);
            }
        }
        if found.is_none()
            && priority.is_none()
            && let Some(r) = self.regions.get("__global__")
            && let Some((v, source)) = self.inherited(r, flag)
            && self.group_applies(r, source, flag, s)
            && !(flag == "build" && v.as_str() == Some("allow"))
        {
            found = Some(v.clone());
        }
        found
    }
    pub fn allowed(&self, p: Pos, s: &Subject, flag: &str) -> bool {
        if s.bypass {
            return true;
        }
        if let Some(v) = self.value(p, s, flag) {
            return !v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("deny"));
        }
        if matches!(
            flag,
            "block-break"
                | "block-place"
                | "use"
                | "interact"
                | "chest-access"
                | "damage-animals"
                | "vehicle-place"
                | "vehicle-destroy"
        ) {
            return self.allowed(p, s, "build");
        }
        if flag != "build" {
            return true;
        }
        let mut parents = BTreeSet::new();
        let mut top = None;
        for r in self
            .applicable(p)
            .into_iter()
            .filter(|r| !matches!(r.shape, Region::Global))
        {
            if top.is_some_and(|priority| r.priority < priority) {
                break;
            }
            if parents.contains(&r.id)
                || self.inherited(r, "passthrough").is_some_and(|(v, source)| {
                    v.as_str() == Some("allow") && self.group_applies(r, source, "passthrough", s)
                })
            {
                continue;
            }
            top = Some(r.priority);
            if !self.association(r, s).0 {
                return false;
            }
            let mut cur = r.parent.as_deref();
            while let Some(id) = cur {
                if !parents.insert(id.to_owned()) {
                    break;
                }
                cur = self.regions.get(id).and_then(|r| r.parent.as_deref());
            }
        }
        if top.is_none()
            && let Some(global) = self.regions.get("__global__")
        {
            let domains = [&global.members, &global.owners];
            let has_members = domains
                .iter()
                .any(|d| !d.uuids.is_empty() || !d.players.is_empty() || !d.groups.is_empty());
            let pass = global.flags.get("passthrough").and_then(Value::as_str);
            if pass == Some("deny") || has_members && pass != Some("allow") {
                return self.association(global, s).0;
            }
        }
        true
    }

    pub fn denied_message(&self, p: Pos, s: &Subject) -> String {
        self.value(p, s, "deny-message")
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "You don't have permission for this area.".into())
    }
}
#[derive(Deserialize)]
struct RawFile {
    #[serde(default)]
    regions: BTreeMap<String, RawRegion>,
}
#[derive(Deserialize)]
struct RawRegion {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    min: Option<RawPos>,
    #[serde(default)]
    max: Option<RawPos>,
    #[serde(default)]
    points: Vec<RawPoint>,
    #[serde(default, rename = "min-y")]
    min_y: Option<i32>,
    #[serde(default, rename = "max-y")]
    max_y: Option<i32>,
    #[serde(default)]
    priority: i32,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    members: Domain,
    #[serde(default)]
    owners: Domain,
    #[serde(default)]
    flags: BTreeMap<String, Value>,
}
#[derive(Deserialize)]
struct RawPos {
    x: i32,
    y: i32,
    z: i32,
}
#[derive(Deserialize)]
struct RawPoint {
    x: i32,
    z: i32,
}
pub fn import_yaml(text: &str) -> Result<World, String> {
    if text.len() > 16 * 1024 * 1024 {
        return Err("Region file too large".into());
    }
    let raw: RawFile = serde_yaml::from_str(text).map_err(|e| e.to_string())?;
    let mut w = World::default();
    for (id, r) in raw.regions {
        if !valid_id(&id) {
            return Err(format!("Invalid region ID {id}"));
        }
        let shape = match r.kind.as_str() {
            "global" => Region::Global,
            "cuboid" => {
                let a = r.min.ok_or("Missing region min")?;
                let b = r.max.ok_or("Missing region max")?;
                Region::cuboid([a.x, a.y, a.z], [b.x, b.y, b.z])
            }
            "poly2d" => {
                if r.points.len() < 3 {
                    return Err("Polygon needs 3 points".into());
                }
                let min_y = r.min_y.ok_or("Missing polygon min-y")?;
                let max_y = r.max_y.ok_or("Missing polygon max-y")?;
                if min_y > max_y {
                    return Err("Polygon min-y exceeds max-y".into());
                }
                Region::Polygon {
                    points: r.points.into_iter().map(|p| [p.x, p.z]).collect(),
                    min_y,
                    max_y,
                }
            }
            _ => return Err(format!("Unsupported region type {}", r.kind)),
        };
        w.regions.insert(
            id.clone(),
            ProtectedRegion {
                id,
                shape,
                priority: r.priority,
                parent: r.parent,
                members: r.members,
                owners: r.owners,
                flags: r.flags,
            },
        );
    }
    w.validate()?;
    Ok(w)
}
pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
}
pub fn dimension(s: &str) -> String {
    match s {
        "world" | "overworld" => "minecraft:overworld".into(),
        "world_nether" | "nether" => "minecraft:the_nether".into(),
        "world_the_end" | "end" => "minecraft:the_end".into(),
        s if s.contains(':') => s.into(),
        s => format!("worlds:{s}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_live_layout_and_enforce_priority_inheritance_groups() {
        let mut w = import_yaml(include_str!(
            "../fixture/config/hplug/worldguard/import/world/regions.yml"
        ))
        .unwrap();
        let stranger = Subject {
            uuid: "00000000000000000000000000000042".into(),
            name: "Visitor".into(),
            ..Default::default()
        };
        assert!(!w.allowed([-1640, 60, 1060], &stranger, "block-break"));
        assert!(!w.allowed([-1640, 60, 1060], &stranger, "pvp"));
        assert!(w.allowed([0, 60, 0], &stranger, "block-break"));
        w.regions.insert(
            "plot".into(),
            ProtectedRegion {
                id: "plot".into(),
                shape: Region::cuboid([-1650, 0, 1050], [-1630, 100, 1080]),
                priority: 10,
                parent: Some("spawn".into()),
                members: Domain::default(),
                owners: Domain::default(),
                flags: BTreeMap::from([
                    ("build".into(), Value::String("allow".into())),
                    ("block-break".into(), Value::String("allow".into())),
                ]),
            },
        );
        assert!(w.allowed([-1640, 60, 1060], &stranger, "block-break"));
        assert!(!w.allowed([-1640, 60, 1060], &stranger, "pvp"));
        w.regions.get_mut("plot").unwrap().flags.extend([
            ("entry".into(), Value::String("deny".into())),
            ("entry-group".into(), Value::String("NON_MEMBERS".into())),
        ]);
        assert!(!w.allowed([-1640, 60, 1060], &stranger, "entry"));
        w.regions.get_mut("plot").unwrap().members.add("Visitor");
        assert!(w.allowed([-1640, 60, 1060], &stranger, "entry"));
        w.regions.get_mut("spawn").unwrap().parent = Some("plot".into());
        assert!(w.validate().is_err());
        let c = import_yaml(include_str!(
            "../fixture/config/hplug/worldguard/import/contest/regions.yml"
        ))
        .unwrap();
        assert_eq!(c.regions.len(), 10);
        assert!(c.allowed([-100, 60, -100], &stranger, "build"));
        assert!(!c.allowed([200, 60, 200], &stranger, "build"));
    }
}

/// Read all Paper world folders without touching the source files.
pub fn import_directory(root: &std::path::Path) -> Result<Store, String> {
    let mut store = Store::default();
    for e in std::fs::read_dir(root).map_err(|e| e.to_string())? {
        let e = e.map_err(|e| e.to_string())?;
        if !e.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        let path = e.path().join("regions.yml");
        if !path.exists() {
            continue;
        }
        let world = e.file_name().to_string_lossy().into_owned();
        let mapped = dimension(&world);
        let parsed = import_yaml(&std::fs::read_to_string(&path).map_err(|e| e.to_string())?)
            .map_err(|e| format!("{world}: {e}"))?;
        if store.worlds.insert(mapped, parsed).is_some() {
            return Err("Worlds map to the same dimension".into());
        }
    }
    if store.worlds.is_empty() {
        return Err("No regions.yml files found".into());
    }
    Ok(store)
}
#[cfg(test)]
mod migration_tests {
    #[test]
    fn imports_all_four_worlds_including_contest_plots() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixture/config/hplug/worldguard/import");
        let s = super::import_directory(&root).unwrap();
        assert_eq!(s.worlds.len(), 4);
        assert_eq!(
            s.worlds.values().map(|w| w.regions.len()).sum::<usize>(),
            13
        );
        assert!(s.worlds["minecraft:the_nether"].regions.is_empty());
        assert!(
            s.worlds["minecraft:the_end"]
                .regions
                .contains_key("__global__")
        );
        assert!(s.worlds["worlds:contest"].regions.contains_key("plot9"));
    }
}

#[cfg(test)]
mod policy_oracle_tests {
    use super::*;
    fn region(id: &str, priority: i32) -> ProtectedRegion {
        ProtectedRegion {
            id: id.into(),
            shape: Region::cuboid([0; 3], [10; 3]),
            priority,
            parent: None,
            members: Domain::default(),
            owners: Domain::default(),
            flags: BTreeMap::new(),
        }
    }
    /// Expected outcomes were obtained from the installed 7.0.19 jar using
    /// RegionResultSet.testState(subject, Flags.BUILD), 2026-11-19.
    #[test]
    fn build_membership_priority_and_parent_match_installed_worldguard() {
        let stranger = Subject {
            name: "Visitor".into(),
            ..Default::default()
        };
        let mut global = region("__global__", 0);
        global.shape = Region::Global;
        global
            .flags
            .insert("build".into(), Value::String("deny".into()));
        let mut local = region("local", 0);
        local.members.add("Visitor");
        let mut w = World {
            regions: BTreeMap::from([("__global__".into(), global), ("local".into(), local)]),
        };
        assert!(w.allowed([1; 3], &stranger, "build"));
        w.regions.get_mut("local").unwrap().members = Domain::default();
        assert!(!w.allowed([1; 3], &stranger, "build"));
        w.regions
            .get_mut("__global__")
            .unwrap()
            .flags
            .insert("build".into(), Value::String("allow".into()));
        assert!(!w.allowed([1; 3], &stranger, "build"));
        assert!(w.allowed([50; 3], &stranger, "build"));
        let mut low = region("low", 0);
        low.flags
            .insert("build".into(), Value::String("allow".into()));
        let high = region("high", 10);
        w.regions = BTreeMap::from([("low".into(), low), ("high".into(), high)]);
        assert!(!w.allowed([1; 3], &stranger, "build"));
        w.regions.get_mut("high").unwrap().members.add("Visitor");
        assert!(w.allowed([1; 3], &stranger, "build"));
        let parent = region("aparent", 0);
        let mut child = region("zchild", 0);
        child.parent = Some("aparent".into());
        child.members.add("Visitor");
        w.regions = BTreeMap::from([("aparent".into(), parent), ("zchild".into(), child)]);
        assert!(w.allowed([1; 3], &stranger, "build"));
    }
    #[test]
    fn scoped_permission_and_vital_bounds() {
        assert_eq!(
            permission_nodes("addmember", "spawn", true, true),
            vec![
                "worldguard.region.addmember.own.spawn",
                "worldguard.region.addmember.member.spawn"
            ]
        );
        assert_eq!(vital_change(17.0, 5.0, 0.0, 20.0, false), 20.0);
        assert_eq!(vital_change(6.0, -9.0, 2.0, 20.0, false), 2.0);
        assert_eq!(vital_change(6.0, 1.0, 0.0, 18.0, true), 18.0);
        assert_eq!(vital_change(20.0, 1.0, 0.0, 18.0, false), 20.0);
    }
}
