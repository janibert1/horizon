// Budgeted WorldEdit server adapter (commands below).
use crate::{
    geometry::{Pos, Region, Scan},
    schematic::{self, Clipboard},
    syntax::{self, Expr, Mask, Pattern, View},
};
use hplug::{Action, Args, Ctx, NativeBlockEdit, NativeBlockRun, Plugin};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::Instant,
};

#[derive(Clone)]
struct Session {
    dimension: String,
    kind: String,
    first: Option<Pos>,
    second: Option<Pos>,
    points: Vec<[i32; 2]>,
    region: Option<Region>,
    clipboard: Option<Arc<Clipboard>>,
    undo: VecDeque<History>,
    redo: VecDeque<History>,
    mask: Mask,
    gmask: Mask,
    limit: usize,
    fast: bool,
    brushes: HashMap<String, Brush>,
    tools: HashMap<String, Tool>,
    rng: u64,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            dimension: String::new(),
            kind: "cuboid".into(),
            first: None,
            second: None,
            points: vec![],
            region: None,
            clipboard: None,
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            mask: Mask::Any,
            gmask: Mask::Any,
            limit: schematic::MAX_BLOCKS,
            fast: false,
            brushes: HashMap::new(),
            tools: HashMap::new(),
            rng: 0x953dee0419d9f19b,
        }
    }
}
#[derive(Clone)]
enum Tool {
    FarWand,
    Info,
    Replacer(Pattern),
    Navigation,
}
fn held_item(ctx: &Ctx) -> Result<String, String> {
    let u = ctx.player_uuid().ok_or("Player required")?;
    let item = ctx
        .main_hand_item(u)
        .map(|s| s.item.to_string())
        .unwrap_or_default();
    if item.is_empty() || item == "minecraft:air" {
        Err("Hold an item to bind this tool".into())
    } else {
        Ok(item)
    }
}
#[derive(Clone)]
struct Brush {
    kind: String,
    pattern: Pattern,
    radius: i32,
    height: i32,
}
#[derive(Clone)]
struct Snapshot {
    state: String,
    nbt: Option<String>,
}
#[derive(Clone)]
struct Change {
    pos: Pos,
    before: Snapshot,
    after: Snapshot,
}
#[derive(Clone)]
struct History {
    dimension: String,
    changes: Vec<Change>,
}
#[derive(Clone)]
enum Operation {
    Set(Pattern),
    Replace(Mask, Pattern),
    Walls(Pattern, bool),
    Overlay(Pattern),
    Naturalize,
    Hollow(i32, Pattern),
    Line(Pattern, i32, Pos, Pos),
    Shell(Pattern),
    Generate(Pattern, Expr),
    Drain,
    Snow,
    Thaw,
    Green,
    Fix(String),
    Smooth(i32),
    Gravity,
    Flood {
        pattern: Pattern,
        recursive: bool,
    },
    Pyramid(Pattern, bool),
    Copy {
        cut: bool,
        origin: Pos,
    },
    Paste {
        clip: Arc<Clipboard>,
        origin: Pos,
        air: bool,
    },
    History {
        changes: Vec<Change>,
        reverse: bool,
    },
    Count(Option<Mask>),
}
struct Transfer {
    clip: Option<Arc<Clipboard>>,
    source: Region,
    origin: Pos,
    delta: Pos,
    repeats: i32,
    remove: bool,
    step: i32,
}
struct Job {
    pending: Option<Pos>,
    held_chunk: Option<[i32; 2]>,
    chunk_wait_since: Option<Instant>,
    after_capture: Option<Operation>,
    heights: HashMap<[i32; 2], i32>,
    frontier: Option<VecDeque<Pos>>,
    visited: HashSet<Pos>,
    transfer: Option<Transfer>,
    uuid: u128,
    name: String,
    dimension: String,
    region: Region,
    scan: Scan,
    op: Operation,
    mask: Mask,
    gmask: Mask,
    limit: usize,
    changes: Vec<Change>,
    read: usize,
    skipped: usize,
    counts: BTreeMap<String, u64>,
    clip: Option<Clipboard>,
    pattern_clip: Option<Arc<Clipboard>>,
    fast: bool,
    rng: u64,
    started: Instant,
    history_kind: u8,
}
static SESSIONS: OnceLock<Mutex<HashMap<u128, Session>>> = OnceLock::new();
static JOBS: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());
fn sessions() -> std::sync::MutexGuard<'static, HashMap<u128, Session>> {
    SESSIONS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
pub fn selection(uuid: u128) -> Option<(String, Region)> {
    sessions()
        .get(&uuid)
        .and_then(|s| s.region.clone().map(|r| (s.dimension.clone(), r)))
}
pub fn set_selection(uuid: u128, dim: &str, region: Region) {
    let mut ss = sessions();
    let s = ss.entry(uuid).or_default();
    let (a, b) = region.bounds();
    s.dimension = dim.into();
    s.first = Some(a);
    s.second = Some(b);
    s.region = Some(region);
}
fn format_state(name: String, props: Vec<(String, String)>) -> String {
    if props.is_empty() {
        name
    } else {
        format!(
            "{name}[{}]",
            props
                .into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(",")
        )
    }
}
fn upgrade_state(state: &str, version: i32) -> String {
    use horizon_world::nbt::Tag;
    let (name, props) = state.split_once('[').unwrap_or((state, ""));
    let props = props
        .trim_end_matches(']')
        .split(',')
        .filter_map(|s| s.split_once('='))
        .map(|(k, v)| (k.into(), Tag::String(v.into())))
        .collect();
    let mut tag = Tag::compound([
        ("Name", Tag::String(name.into())),
        ("Properties", Tag::Compound(props)),
    ]);
    horizon_world::datafix::update(
        horizon_world::datafix::schema::Ty::BlockState,
        &mut tag,
        version,
        horizon_world::datafix::CURRENT,
    );
    let name = tag
        .get("Name")
        .and_then(|v| {
            if let Tag::String(s) = v {
                Some(s.to_string_lossy())
            } else {
                None
            }
        })
        .unwrap_or_else(|| name.into());
    let props = if let Some(Tag::Compound(m)) = tag.get("Properties") {
        m.iter()
            .filter_map(|(k, v)| {
                if let Tag::String(s) = v {
                    Some((k.to_string_lossy(), s.to_string_lossy()))
                } else {
                    None
                }
            })
            .collect()
    } else {
        vec![]
    };
    format_state(name, props)
}
fn point(p: &hplug::Player) -> Pos {
    p.position.map(|n| n.floor() as i32)
}
fn err(e: impl ToString) -> String {
    e.to_string()
}
fn permission(ctx: &Ctx, node: &str) -> Result<(), String> {
    if let Some(p) = ctx.try_player() {
        if !ctx.has_perm(p.uuid, &p.name, node) {
            return Err(format!("Missing permission: {node}"));
        }
    }
    Ok(())
}
fn config_path(ctx: &Ctx) -> Result<PathBuf, String> {
    Ok(ctx.host.config_dir()?.join("hplug/worldedit"))
}
fn config(ctx: &Ctx) -> serde_yaml::Value {
    config_path(ctx)
        .ok()
        .and_then(|p| std::fs::read_to_string(p.join("config.yml")).ok())
        .and_then(|s| serde_yaml::from_str(&s).ok())
        .unwrap_or_default()
}
fn cfg_i(ctx: &Ctx, path: &[&str], default: i64) -> i64 {
    let v = config(ctx);
    path.iter()
        .fold(&v, |v, k| &v[*k])
        .as_i64()
        .unwrap_or(default)
}
fn wand(ctx: &Ctx) -> String {
    config(ctx)["wand-item"]
        .as_str()
        .unwrap_or("minecraft:wooden_axe")
        .into()
}
fn corner(ctx: &mut Ctx, p: Pos, second: bool) -> Result<(), String> {
    let player = ctx.try_player().ok_or("Player required")?.clone();
    permission(ctx, "worldedit.selection.pos")?;
    let mut ss = sessions();
    let s = ss.entry(player.uuid).or_default();
    if s.dimension != player.dimension {
        s.first = None;
        s.second = None;
        s.points.clear();
        s.region = None;
    }
    s.dimension = player.dimension;
    if s.kind == "poly" {
        if !second {
            s.points = vec![[p[0], p[2]]];
            s.first = Some(p);
            s.second = Some(p);
        } else {
            if s.points.len() >= 1000 {
                return Err("Polygon point limit".into());
            }
            s.points.push([p[0], p[2]]);
            s.second = Some(p);
        }
        if s.points.len() >= 3 {
            let a = s.first.unwrap();
            let b = s.second.unwrap();
            s.region = Some(Region::Polygon {
                points: s.points.clone(),
                min_y: a[1].min(b[1]),
                max_y: a[1].max(b[1]),
            });
        }
    } else {
        if second {
            s.second = Some(p);
        } else {
            s.first = Some(p);
        }
        if let (Some(a), Some(b)) = (s.first, s.second) {
            s.region = Some(match s.kind.as_str() {
                "sphere" => {
                    let r = (0..3)
                        .map(|i| (f64::from(a[i]) - f64::from(b[i])).powi(2))
                        .sum::<f64>()
                        .sqrt();
                    Region::Ellipsoid {
                        center: a,
                        radius: [r; 3],
                    }
                }
                "cyl" => Region::Cylinder {
                    center: [a[0], a[2]],
                    radius: [
                        f64::from(a[0].abs_diff(b[0])),
                        f64::from(a[2].abs_diff(b[2])),
                    ],
                    min_y: a[1].min(b[1]),
                    max_y: a[1].max(b[1]),
                },
                _ => Region::cuboid(a, b),
            });
        }
    }
    ctx.reply(format!(
        "{} position set to {}, {}, {}.",
        if second { "Second" } else { "First" },
        p[0],
        p[1],
        p[2]
    ));
    Ok(())
}
fn coordinates(ctx: &Ctx, args: &Args) -> Result<Pos, String> {
    if args.is_empty() {
        return Ok(point(ctx.try_player().ok_or("Player required")?));
    }
    if args.len() == 1 {
        let v: Vec<_> = args
            .get(0)
            .unwrap()
            .split(',')
            .map(str::parse::<i32>)
            .collect();
        if v.len() == 3 {
            return Ok([
                v[0].clone().map_err(err)?,
                v[1].clone().map_err(err)?,
                v[2].clone().map_err(err)?,
            ]);
        }
    }
    if args.len() >= 3 {
        return Ok([
            args.int(0)? as i32,
            args.int(1)? as i32,
            args.int(2)? as i32,
        ]);
    }
    Err("Coordinates: x,y,z or x y z".into())
}
fn selected(ctx: &Ctx) -> Result<Region, String> {
    let p = ctx.try_player().ok_or("Player required")?;
    selection(p.uuid)
        .filter(|(d, _)| d == &p.dimension)
        .map(|x| x.1)
        .ok_or("Select a region first (//pos1, //pos2)".into())
}
fn busy(uuid: u128) -> bool {
    JOBS.lock().unwrap().iter().any(|j| j.uuid == uuid)
}
fn queue(ctx: &mut Ctx, region: Region, op: Operation, history_kind: u8) -> Result<(), String> {
    let p = ctx.try_player().ok_or("Player required")?.clone();
    if busy(p.uuid) {
        return Err("An edit is already running; //cancel first".into());
    }
    let size = region
        .bounding_volume()
        .ok_or("Selection volume overflow")?;
    if size > schematic::MAX_BLOCKS as u64 {
        return Err("Selection scan exceeds 8,000,000 blocks; split the region".into());
    }
    let s = {
        let mut ss = sessions();
        let old = ss.entry(p.uuid).or_default();
        Session {
            mask: old.mask.clone(),
            gmask: old.gmask.clone(),
            limit: old.limit,
            clipboard: old.clipboard.clone(),
            fast: old.fast,
            rng: old.rng,
            ..Session::default()
        }
    };
    let maximum = cfg_i(ctx, &["limits", "max-blocks-changed", "maximum"], -1);
    let default = cfg_i(ctx, &["limits", "max-blocks-changed", "default"], -1);
    let limit = s
        .limit
        .min(if maximum < 0 {
            usize::MAX
        } else {
            maximum as usize
        })
        .min(if default < 0 {
            usize::MAX
        } else {
            default as usize
        });
    let clip = if let Operation::Copy { origin, .. } = op {
        let (lo, hi) = region.bounds();
        let size = std::array::from_fn(|i| (i64::from(hi[i]) - i64::from(lo[i]) + 1) as u32);
        Some(Clipboard {
            size,
            offset: std::array::from_fn(|i| lo[i] - origin[i]),
            palette: vec!["minecraft:air".into()],
            blocks: vec![0; size.iter().map(|n| *n as usize).product()],
            block_entities: BTreeMap::new(),
            entities: vec![],
            biomes: None,
            data_version: 0,
        })
    } else {
        None
    };
    JOBS.lock().unwrap().push_back(Job {
        pending: None,
        held_chunk: None,
        chunk_wait_since: None,
        after_capture: None,
        heights: HashMap::new(),
        frontier: None,
        visited: HashSet::new(),
        transfer: None,
        uuid: p.uuid,
        name: p.name,
        dimension: p.dimension,
        scan: Scan::new(&region),
        region,
        op,
        mask: Mask::Any,
        gmask: s.gmask,
        limit,
        changes: vec![],
        read: 0,
        skipped: 0,
        counts: BTreeMap::new(),
        clip,
        pattern_clip: s.clipboard,
        fast: s.fast,
        rng: s.rng,
        started: Instant::now(),
        history_kind,
    });
    ctx.reply("Edit queued.");
    Ok(())
}
struct WorldView<'a, 'b> {
    ctx: &'a Ctx<'b>,
    dimension: &'a str,
}
impl View for WorldView<'_, '_> {
    fn block(&self, p: Pos) -> Option<String> {
        self.ctx
            .host
            .level(&self.dimension)
            .and_then(|l| self.ctx.host.level_block_state(l, p))
    }
    fn in_tag(&self, s: &str, t: &str) -> bool {
        self.ctx
            .host
            .block_name_in_tag(s.split('[').next().unwrap_or(s), t)
            .unwrap_or(false)
    }
}
fn rand(rng: &mut u64) -> f64 {
    *rng ^= *rng << 13;
    *rng ^= *rng >> 7;
    *rng ^= *rng << 17;
    (*rng >> 11) as f64 / ((1u64 << 53) as f64)
}
fn snapshot(ctx: &mut Ctx, dim: &str, p: Pos) -> Option<Snapshot> {
    let l = ctx.host.level(dim)?;
    let state = ctx.host.level_block_state(l, p)?;
    let nbt = ctx.host.block_entity_nbt(dim, p);
    Some(Snapshot { state, nbt })
}

/// Region plugin extension used in addition to claims and the engine's native can_build hook.
pub type BuildCheck = fn(&Ctx, u128, &str, &str, Pos, &str) -> bool;
static BUILD_CHECK: OnceLock<BuildCheck> = OnceLock::new();
pub fn install_build_check(check: BuildCheck) {
    let _ = BUILD_CHECK.set(check);
}
fn may_edit(ctx: &Ctx, j: &Job, p: Pos, action: &str) -> bool {
    hplug_plugin_claims::may_build(ctx, j.uuid, &j.dimension, p)
        && ctx.host.may_build(j.uuid, &j.name, &j.dimension, p, action)
        && BUILD_CHECK
            .get()
            .is_none_or(|f| f(ctx, j.uuid, &j.name, &j.dimension, p, action))
}
fn desired(ctx: &Ctx, j: &Job, p: Pos, old: &Snapshot, r: f64, hand: &str) -> Option<Snapshot> {
    let view = WorldView {
        ctx,
        dimension: &j.dimension,
    };
    let (lo, hi) = j.region.bounds();
    let pattern = |pattern: &Pattern| {
        pattern
            .choose(r, hand, || {
                let clip = j.pattern_clip.as_ref()?;
                let q = std::array::from_fn(|i| (p[i] - lo[i]).rem_euclid(clip.size[i] as i32));
                clip.state(q).map(str::to_owned)
            })
            .map(|state| Snapshot { state, nbt: None })
    };
    let air = || {
        Some(Snapshot {
            state: "minecraft:air".into(),
            nbt: None,
        })
    };
    match &j.op {
        Operation::Set(pat) => pattern(pat),
        Operation::Replace(mask, pat) => {
            if mask.matches(&view, p, r) {
                pattern(pat)
            } else {
                None
            }
        }
        Operation::Walls(pat, outline) => {
            if syntax::NEIGHBORS
                .iter()
                .filter(|d| *outline || d[1] == 0)
                .any(|d| !j.region.contains(std::array::from_fn(|i| p[i] + d[i])))
            {
                pattern(pat)
            } else {
                None
            }
        }
        Operation::Shell(pat) => {
            if syntax::NEIGHBORS
                .iter()
                .any(|d| !j.region.contains(std::array::from_fn(|i| p[i] + d[i])))
            {
                pattern(pat)
            } else {
                None
            }
        }
        Operation::Overlay(pat) => {
            if j.heights.get(&[p[0], p[2]]).is_some_and(|y| p[1] == y + 1) {
                pattern(pat)
            } else {
                None
            }
        }
        Operation::Naturalize => {
            if syntax::is_air(&old.state) {
                return None;
            }
            let mut depth = 4;
            for d in 1..=4 {
                if view
                    .block([p[0], p[1] + d, p[2]])
                    .is_some_and(|s| syntax::is_air(&s))
                {
                    depth = d - 1;
                    break;
                }
            }
            Some(Snapshot {
                state: format!(
                    "minecraft:{}",
                    if depth == 0 {
                        "grass_block"
                    } else if depth < 3 {
                        "dirt"
                    } else {
                        "stone"
                    }
                ),
                nbt: None,
            })
        }
        Operation::Hollow(thickness, pat) => {
            if (0..3).all(|i| {
                i64::from(p[i]) - i64::from(lo[i]) >= i64::from(*thickness)
                    && i64::from(hi[i]) - i64::from(p[i]) >= i64::from(*thickness)
            }) {
                pattern(pat)
            } else {
                None
            }
        }
        Operation::Line(pat, width, first, second) => {
            let a = first.map(f64::from);
            let b = second.map(f64::from);
            let delta = std::array::from_fn::<_, 3, _>(|i| b[i] - a[i]);
            let len = delta.iter().map(|n| n * n).sum::<f64>();
            let t = if len == 0.0 {
                0.0
            } else {
                (0..3)
                    .map(|i| (f64::from(p[i]) - a[i]) * delta[i])
                    .sum::<f64>()
                    / len
            }
            .clamp(0.0, 1.0);
            let dist = (0..3)
                .map(|i| (f64::from(p[i]) - a[i] - delta[i] * t).powi(2))
                .sum::<f64>();
            if dist <= (f64::from(*width).max(1.0) * 0.5).powi(2) {
                pattern(pat)
            } else {
                None
            }
        }
        Operation::Generate(pat, e) => {
            let q = std::array::from_fn(|i| {
                if hi[i] == lo[i] {
                    0.0
                } else {
                    2.0 * (f64::from(p[i]) - f64::from(lo[i]))
                        / (f64::from(hi[i]) - f64::from(lo[i]))
                        - 1.0
                }
            });
            let val = e.eval(q);
            if val.is_finite() && val != 0.0 {
                pattern(pat)
            } else {
                None
            }
        }
        Operation::Drain => {
            if old.state.starts_with("minecraft:water") || old.state.starts_with("minecraft:lava") {
                air()
            } else {
                None
            }
        }
        Operation::Snow => {
            if syntax::is_air(&old.state)
                && view
                    .block([p[0], p[1] - 1, p[2]])
                    .is_some_and(|s| view.solid(&s))
            {
                Some(Snapshot {
                    state: "minecraft:snow[layers=1]".into(),
                    nbt: None,
                })
            } else if old.state.starts_with("minecraft:water") {
                Some(Snapshot {
                    state: "minecraft:ice".into(),
                    nbt: None,
                })
            } else {
                None
            }
        }
        Operation::Thaw => {
            if old.state.starts_with("minecraft:snow") {
                air()
            } else if old.state == "minecraft:ice" {
                Some(Snapshot {
                    state: "minecraft:water[level=0]".into(),
                    nbt: None,
                })
            } else {
                None
            }
        }
        Operation::Green => {
            if matches!(
                old.state.as_str(),
                "minecraft:dirt" | "minecraft:coarse_dirt"
            ) && view
                .block([p[0], p[1] + 1, p[2]])
                .is_some_and(|s| syntax::is_air(&s))
            {
                Some(Snapshot {
                    state: "minecraft:grass_block".into(),
                    nbt: None,
                })
            } else {
                None
            }
        }
        Operation::Fix(fluid) => {
            if old.state.split('[').next() == Some(fluid.as_str()) {
                Some(Snapshot {
                    state: format!("{fluid}[level=0]"),
                    nbt: None,
                })
            } else {
                None
            }
        }
        Operation::Smooth(iterations) => {
            let c = j.pattern_clip.as_ref()?;
            let q: Pos = std::array::from_fn(|i| p[i] - lo[i]);
            let top = *j.heights.get(&[p[0], p[2]]).unwrap_or(&(lo[1] - 1));
            let mut sum = 0i64;
            let mut count = 0;
            let radius = (*iterations).clamp(1, 8);
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let x = (p[0] + dx).clamp(lo[0], hi[0]);
                    let z = (p[2] + dz).clamp(lo[2], hi[2]);
                    sum += i64::from(*j.heights.get(&[x, z]).unwrap_or(&(lo[1] - 1)));
                    count += 1;
                }
            }
            let new_top = (sum as f64 / f64::from(count)).round() as i32;
            if p[1] > new_top {
                return air();
            }
            let src_y = (p[1] - (new_top - top)).clamp(lo[1], hi[1]) - lo[1];
            let src = [q[0], src_y, q[2]];
            let state = c.state(src)?;
            Some(Snapshot {
                state: state.into(),
                nbt: c.block_entities.get(&src).map(|t| t.snbt()),
            })
        }
        Operation::Gravity => {
            let c = j.pattern_clip.as_ref()?;
            let q: Pos = std::array::from_fn(|i| p[i] - lo[i]);
            let mut ordinal = 0;
            for y in 0..c.size[1] as i32 {
                let src = [q[0], y, q[2]];
                let state = c.state(src)?;
                if !syntax::is_air(state) {
                    if ordinal == q[1] {
                        return Some(Snapshot {
                            state: state.into(),
                            nbt: c.block_entities.get(&src).map(|t| t.snbt()),
                        });
                    }
                    ordinal += 1;
                }
            }
            air()
        }
        Operation::Flood { pattern: pat, .. } => {
            if syntax::is_air(&old.state) {
                pattern(pat)
            } else {
                None
            }
        }
        Operation::Pyramid(pat, hollow) => {
            let y = p[1] - lo[1];
            let cx = (f64::from(lo[0]) + f64::from(hi[0])) / 2.0;
            let cz = (f64::from(lo[2]) + f64::from(hi[2])) / 2.0;
            let radius = (f64::from(hi[0]) - f64::from(lo[0])) / 2.0 - f64::from(y);
            let x = (f64::from(p[0]) - cx).abs();
            let z = (f64::from(p[2]) - cz).abs();
            if x <= radius && z <= radius && (!*hollow || x >= radius - 1.0 || z >= radius - 1.0) {
                pattern(pat)
            } else {
                None
            }
        }
        Operation::Copy { cut, .. } => {
            if *cut {
                air()
            } else {
                None
            }
        }
        Operation::Paste { clip, origin, air } => {
            let q = std::array::from_fn(|i| p[i] - origin[i] - clip.offset[i]);
            let state = clip.state(q)?;
            if !*air && syntax::is_air(state) {
                return None;
            }
            let nbt = clip.block_entities.get(&q).map(|t| {
                let mut t = t.clone();
                if let crate::nbt::Nbt::Compound(m) = &mut t {
                    for (i, k) in ["x", "y", "z"].iter().enumerate() {
                        m.insert((*k).into(), crate::nbt::Nbt::Int(p[i]));
                    }
                }
                t.snbt()
            });
            Some(Snapshot {
                state: state.into(),
                nbt,
            })
        }
        Operation::History { .. } | Operation::Count(_) => None,
    }
}
fn after_capture(j: &mut Job) -> bool {
    let Some(op) = j.after_capture.take() else {
        return false;
    };
    j.pattern_clip = j.clip.take().map(Arc::new);
    j.op = op;
    if matches!(j.op, Operation::Overlay(_)) {
        let (lo, mut hi) = j.region.bounds();
        hi[1] = hi[1].saturating_add(1);
        j.region = Region::cuboid(lo, hi);
    }
    j.scan = Scan::new(&j.region);
    j.pending = None;
    true
}
fn queue_terrain(ctx: &mut Ctx, region: Region, op: Operation) -> Result<(), String> {
    let p = ctx.try_player().ok_or("Player required")?.clone();
    queue(
        ctx,
        region,
        Operation::Copy {
            cut: false,
            origin: point(&p),
        },
        0,
    )?;
    JOBS.lock()
        .unwrap()
        .iter_mut()
        .find(|j| j.uuid == p.uuid)
        .unwrap()
        .after_capture = Some(op);
    Ok(())
}
fn next_transfer(j: &mut Job) -> bool {
    let Some(t) = &mut j.transfer else {
        return false;
    };
    if t.clip.is_none() {
        t.clip = j.clip.take().map(Arc::new);
    }
    if t.remove && t.step == 0 {
        j.op = Operation::Set(Pattern::Block("minecraft:air".into()));
        j.region = t.source.clone();
        t.step += 1;
    } else {
        let rep = if t.remove { t.step } else { t.step + 1 };
        if rep > t.repeats {
            return false;
        }
        let Some(clip) = &t.clip else {
            return false;
        };
        let origin = std::array::from_fn(|i| t.origin[i] + t.delta[i] * rep);
        let lo = std::array::from_fn(|i| origin[i] + clip.offset[i]);
        let hi = std::array::from_fn(|i| lo[i] + clip.size[i] as i32 - 1);
        j.region = Region::cuboid(lo, hi);
        j.op = Operation::Paste {
            clip: clip.clone(),
            origin,
            air: true,
        };
        t.step += 1;
    }
    j.scan = Scan::new(&j.region);
    j.pending = None;
    true
}
fn finish(ctx: &mut Ctx, j: Job, reason: Option<String>) {
    if let Some(chunk) = j.held_chunk {
        ctx.host
            .chunk_load_release(&format!("worldedit:{:032x}", j.uuid), &j.dimension, chunk);
    }

    let mut ss = sessions();
    let s = ss.entry(j.uuid).or_default();
    s.rng = j.rng;
    let count = j.changes.len();
    let copied = j.clip.as_ref().map(|c| c.blocks.len());
    if let Some(c) = j.clip {
        s.clipboard = Some(Arc::new(c));
    }
    if !j.changes.is_empty() {
        let h = History {
            dimension: j.dimension.clone(),
            changes: j.changes,
        };
        if j.history_kind == 1 {
            s.redo.push_back(h);
        } else {
            s.undo.push_back(h);
            if j.history_kind == 0 {
                s.redo.clear();
            }
        }
        let size = cfg_i(ctx, &["history", "size"], 15).clamp(0, 1000) as usize;
        let max_blocks = cfg_i(ctx, &["history", "max-blocks"], 1_000_000).max(0) as usize;
        while s.undo.iter().map(|h| h.changes.len()).sum::<usize>() > max_blocks {
            s.undo.pop_front();
        }
        while s.redo.iter().map(|h| h.changes.len()).sum::<usize>() > max_blocks {
            s.redo.pop_front();
        }
        while s.undo.len() > size {
            s.undo.pop_front();
        }
        while s.redo.len() > size {
            s.redo.pop_front();
        }
    }
    drop(ss);
    let msg = if let Some(n) = copied {
        format!("Clipboard copied: {n} blocks.")
    } else if matches!(j.op, Operation::Count(_)) {
        format!(
            "Distribution: {}",
            j.counts
                .iter()
                .map(|(b, n)| format!("{b}: {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    } else {
        format!(
            "Edit complete: {count} blocks changed; {} scanned, {} skipped ({:.2}s).{}",
            j.read,
            j.skipped,
            j.started.elapsed().as_secs_f64(),
            reason.map(|s| format!(" Stopped: {s}")).unwrap_or_default()
        )
    };
    ctx.tell(j.uuid, msg);
}
fn tick(ctx: &mut Ctx) {
    let Some(mut j) = JOBS.lock().unwrap().pop_front() else {
        return;
    };
    let start = Instant::now();
    let mut edit = NativeBlockEdit {
        neighbour_updates: !j.fast,
        ..Default::default()
    };
    let mut proposed = Vec::new();
    let mut done = false;
    let mut reason = None;
    let hand = ctx
        .main_hand_item(j.uuid)
        .map(|s| s.item.to_string())
        .unwrap_or_else(|| "minecraft:air".into());
    for _ in 0..256 {
        if start.elapsed().as_micros() > 3000 {
            break;
        }
        if j.changes.len() + proposed.len() >= j.limit {
            done = true;
            reason = Some("Block change limit reached".into());
            break;
        }
        // Undo/redo uses the original history order, independent of geometry iteration.
        let p = if let Some(p) = j.pending.take() {
            p
        } else if let Operation::History { changes, .. } = &j.op {
            if j.read >= changes.len() {
                done = true;
                break;
            }
            changes[changes.len() - 1 - j.read].pos
        } else {
            let next = if let Some(frontier) = &mut j.frontier {
                frontier.pop_front()
            } else {
                j.scan.next()
            };
            let Some(p) = next else {
                done = true;
                break;
            };
            p
        };
        let chunk = [p[0] >> 4, p[2] >> 4];
        if j.held_chunk != Some(chunk) {
            if !edit.runs.is_empty() {
                j.pending = Some(p);
                break;
            }
            let owner = format!("worldedit:{:032x}", j.uuid);
            if let Some(old) = j.held_chunk {
                ctx.host.chunk_load_release(&owner, &j.dimension, old);
            }
            ctx.host.chunk_load_request(&owner, &j.dimension, chunk);
            j.held_chunk = Some(chunk);
            j.chunk_wait_since = Some(Instant::now());
        }
        if !ctx.host.chunk_is_loaded(&j.dimension, chunk) {
            if j.chunk_wait_since
                .is_some_and(|t| t.elapsed().as_secs() >= 30)
            {
                done = true;
                reason = Some(format!(
                    "Chunk {},{} did not load within 30 seconds",
                    chunk[0], chunk[1]
                ));
            } else {
                j.pending = Some(p);
            }
            break;
        }
        j.chunk_wait_since = None;
        j.read += 1;
        if !j.region.contains(p) {
            continue;
        }
        let Some(before) = snapshot(ctx, &j.dimension, p) else {
            j.skipped += 1;
            continue;
        };
        if let Operation::Flood { recursive, .. } = &j.op {
            if !syntax::is_air(&before.state) {
                continue;
            }
            let recursive = *recursive;
            for d in syntax::NEIGHBORS {
                if !recursive && d[1] > 0 {
                    continue;
                }
                let q = std::array::from_fn(|i| p[i] + d[i]);
                if j.region.contains(q) && j.visited.insert(q) {
                    j.frontier.as_mut().unwrap().push_back(q);
                }
            }
        }
        let r = rand(&mut j.rng);
        if !matches!(j.op, Operation::History { .. })
            && (!j.mask.matches(
                &WorldView {
                    ctx,
                    dimension: &j.dimension,
                },
                p,
                r,
            ) || !j.gmask.matches(
                &WorldView {
                    ctx,
                    dimension: &j.dimension,
                },
                p,
                r,
            ))
        {
            continue;
        }
        if let Operation::Count(m) = &j.op {
            if m.as_ref().is_none_or(|m| {
                m.matches(
                    &WorldView {
                        ctx,
                        dimension: &j.dimension,
                    },
                    p,
                    r,
                )
            }) {
                *j.counts.entry(before.state.clone()).or_default() += 1;
            }
            continue;
        }
        if let Some(c) = &mut j.clip {
            if !syntax::is_air(&before.state) {
                j.heights
                    .entry([p[0], p[2]])
                    .and_modify(|y| *y = (*y).max(p[1]))
                    .or_insert(p[1]);
            }
            let (lo, _) = j.region.bounds();
            let q: Pos = std::array::from_fn(|i| p[i] - lo[i]);
            if let Some(i) = c.index(q) {
                let id = c
                    .palette
                    .iter()
                    .position(|s| s == &before.state)
                    .unwrap_or_else(|| {
                        c.palette.push(before.state.clone());
                        c.palette.len() - 1
                    });
                c.blocks[i] = id as u32;
                if let Some(nbt) = &before.nbt {
                    if let Ok((tag, _)) = horizon_world::nbt::parse_snbt(nbt) {
                        let named = horizon_world::nbt::NamedTag {
                            name: "".into(),
                            tag,
                        };
                        if let Ok(bytes) =
                            horizon_world::nbt::write_named(&named, Default::default())
                            && let Ok((_, tag)) = crate::nbt::read(&bytes)
                        {
                            c.block_entities.insert(q, tag);
                        }
                    }
                }
            }
        }
        let after = if let Operation::History { changes, reverse } = &j.op {
            Some(if *reverse {
                changes[changes.len() - j.read].before.clone()
            } else {
                changes[changes.len() - j.read].after.clone()
            })
        } else {
            desired(ctx, &j, p, &before, r, &hand)
        };
        let Some(after) = after else {
            continue;
        };
        if before.state == after.state && before.nbt == after.nbt {
            continue;
        }
        if !may_edit(
            ctx,
            &j,
            p,
            if syntax::is_air(&after.state) {
                "break"
            } else {
                "place"
            },
        ) {
            j.skipped += 1;
            continue;
        }
        let id = edit
            .palette
            .iter()
            .position(|s| s == &after.state)
            .unwrap_or_else(|| {
                edit.palette.push(after.state.clone());
                edit.palette.len() - 1
            });
        edit.runs.push(NativeBlockRun {
            x: p[0],
            z: p[2],
            y: p[1],
            height: 1,
            surface: None,
            block: id as u32,
            only: None,
        });
        if let Some(nbt) = &after.nbt {
            edit.block_entities.push(hplug::NativeBlockNbt {
                x: p[0],
                y: p[1],
                z: p[2],
                nbt: nbt.clone(),
            });
        }
        proposed.push(Change {
            pos: p,
            before,
            after,
        });
    }
    if !edit.runs.is_empty() {
        let _actor = hplug::audit::actor_scope(hplug::audit::Actor {
            uuid: Some(j.uuid),
            name: j.name.clone(),
            cause: "worldedit".into(),
        });
        match ctx.host.edit_blocks(&j.dimension, &edit) {
            Ok(_) => {
                for c in proposed {
                    if let Some(after) = snapshot(ctx, &j.dimension, c.pos) {
                        if syntax::block_matches(&c.after.state, &after.state) {
                            if c.before.state != after.state || c.before.nbt != after.nbt {
                                j.changes.push(Change { after, ..c });
                            }
                        } else {
                            j.skipped += 1;
                        }
                    } else {
                        j.skipped += 1;
                    }
                }
            }
            Err(e) => {
                done = true;
                reason = Some(e);
            }
        }
    }
    if done && reason.is_none() && (after_capture(&mut j) || next_transfer(&mut j)) {
        JOBS.lock().unwrap().push_back(j);
    } else if done {
        finish(ctx, j, reason);
    } else {
        JOBS.lock().unwrap().push_back(j);
    }
}
fn direction(ctx: &Ctx, s: Option<&str>) -> Result<Pos, String> {
    let owned;
    if let Some(s) = s {
        owned = s.to_lowercase();
    } else {
        let p = ctx.try_player().ok_or("Player required")?;
        if p.pitch > 60.0 {
            return Ok([0, -1, 0]);
        }
        if p.pitch < -60.0 {
            return Ok([0, 1, 0]);
        }
        owned = match ((p.yaw / 90.0).round() as i32).rem_euclid(4) {
            0 => "south",
            1 => "west",
            2 => "north",
            _ => "east",
        }
        .into();
    }
    Ok(match owned.as_str() {
        "up" | "u" => [0, 1, 0],
        "down" | "d" => [0, -1, 0],
        "north" | "n" => [0, 0, -1],
        "south" | "s" => [0, 0, 1],
        "east" | "e" => [1, 0, 0],
        "west" | "w" => [-1, 0, 0],
        _ => return Err("Direction: north/south/east/west/up/down".into()),
    })
}
fn number(args: &Args, n: usize, default: i32) -> Result<i32, String> {
    match args.get(n) {
        None => Ok(default),
        Some(s) => s.parse().map_err(|_| "Expected integer".into()),
    }
}
fn positive(args: &Args, n: usize, default: i32) -> Result<i32, String> {
    let n = number(args, n, default)?;
    if !(0..=10000).contains(&n) {
        return Err("Size outside 0..10000".into());
    }
    Ok(n)
}
fn pattern_arg(args: &Args, n: usize) -> Result<Pattern, String> {
    Pattern::parse(args.get(n).map(String::as_str).ok_or("Pattern required")?)
}
fn radius_region(ctx: &Ctx, r: i32, height: Option<i32>) -> Result<Region, String> {
    let p = point(ctx.try_player().ok_or("Player required")?);
    Ok(if let Some(h) = height {
        Region::Cylinder {
            center: [p[0], p[2]],
            radius: [f64::from(r); 2],
            min_y: p[1].min(p[1] + h - 1),
            max_y: p[1].max(p[1] + h - 1),
        }
    } else {
        Region::Ellipsoid {
            center: p,
            radius: [f64::from(r); 3],
        }
    })
}
fn path_for(ctx: &Ctx, name: &str) -> Result<PathBuf, String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 128
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
    {
        return Err("Use a plain schematic filename".into());
    }
    let dir = config_path(ctx)?.join("schematics");
    std::fs::create_dir_all(&dir).map_err(err)?;
    let p = dir.join(
        if name.ends_with(".schem") || name.ends_with(".schematic") {
            name.to_owned()
        } else {
            format!("{name}.schem")
        },
    );
    if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Schematic symlinks are disabled".into());
    }
    Ok(p)
}
fn schem(ctx: &mut Ctx, a: &Args) -> Result<(), String> {
    let sub = a.get(0).map(String::as_str).unwrap_or("list");
    permission(ctx, &format!("worldedit.schematic.{sub}"))?;
    match sub{
 "formats"=>ctx.reply("sponge.2 (.schem, read/write); sponge.3 (.schem, read/write); mcedit (.schematic, read with limited legacy mappings)"),
 "list"=>{let dir=config_path(ctx)?.join("schematics");let mut v=Vec::new();if let Ok(rd)=std::fs::read_dir(dir){for e in rd.flatten(){if e.file_type().is_ok_and(|t|t.is_file())&&e.path().extension().is_some_and(|e|e=="schem"||e=="schematic"){v.push(e.file_name().to_string_lossy().into_owned());}}}v.sort();ctx.reply(format!("Schematics: {}",v.join(", ")));},
 "load"=>{let name=a.get(1).ok_or("//schem load <name>")?;let p=path_for(ctx,name)?;if std::fs::metadata(&p).map_err(err)?.len()>crate::nbt::MAX_BYTES as u64{return Err("Compressed schematic exceeds 64 MiB".into());}let bytes=std::fs::read(p).map_err(err)?;let mut c=schematic::load_with_legacy(&bytes,&|id,meta| {
 let(name,props)=horizon_world::datafix::legacy_schematic_block_state(id,meta).ok_or_else(||format!("Unsupported legacy state {id}:{meta}; prepared BlockStateData is required"))?;Ok(format_state(name,props))
 })?;
 let from=if c.data_version==1343{1519}else{c.data_version};for state in &mut c.palette{*state=upgrade_state(state,from);}c.data_version=horizon_world::datafix::CURRENT;
 let n=c.blocks.len();sessions().entry(ctx.player_uuid().ok_or("Player required")?).or_default().clipboard=Some(Arc::new(c));ctx.reply(format!("Schematic loaded: {name} ({n} blocks)."));},
 "save"=>{let name=a.get(1).ok_or("//schem save <name> [sponge.2|sponge.3]")?;let c=sessions().get(&ctx.player_uuid().ok_or("Player required")?).and_then(|s|s.clipboard.clone()).ok_or("Clipboard is empty")?;let version=if a.get(2).is_some_and(|s|s=="sponge.2"){2}else{3};let p=path_for(ctx,name)?;if p.exists()&&!a.0.iter().any(|s|s=="-f"){return Err("File exists; add -f to overwrite".into());}let bytes=schematic::save(&c,version)?;let tmp=p.with_extension("schem.tmp");std::fs::write(&tmp,bytes).map_err(err)?;std::fs::rename(tmp,p).map_err(err)?;ctx.reply(format!("Schematic saved: {name}."));},
 "delete"=>{let p=path_for(ctx,a.get(1).ok_or("//schem delete <name>")?)?;std::fs::remove_file(p).map_err(err)?;ctx.reply("Schematic deleted.");},
 "share"=>return Err("Schematic sharing requires an upload-service integration; use the saved .schem file".into()),_=>return Err("//schem load|save|list|delete|formats|share".into()),}
    Ok(())
}
fn command(ctx: &mut Ctx, name: &str, a: &Args) -> Result<(), String> {
    let node = match name {
        "pos1" | "pos2" => "worldedit.selection.pos".into(),
        "hpos1" | "hpos2" => "worldedit.selection.hpos".into(),
        "count" | "distr" => format!("worldedit.analysis.{name}"),
        "line" => "worldedit.generation.line".into(),
        "generate" => "worldedit.generation.shape".into(),
        "mask" => "worldedit.brush.options.mask".into(),
        "gmask" => "worldedit.global-mask".into(),

        "chunk" | "expand" | "contract" | "shift" | "outset" | "inset" | "sel" | "size" => {
            format!("worldedit.selection.{name}")
        }
        "set" | "replace" | "overlay" | "walls" | "outline" | "smooth" | "naturalize"
        | "hollow" | "move" | "stack" => format!("worldedit.region.{name}"),
        "copy" | "cut" | "paste" | "rotate" | "flip" | "clearclipboard" => {
            format!("worldedit.clipboard.{name}")
        }
        "undo" | "redo" | "clearhistory" => format!("worldedit.history.{name}"),
        "sphere" | "hsphere" => "worldedit.generation.sphere".into(),
        "cyl" | "hcyl" => "worldedit.generation.cylinder".into(),
        "pyramid" | "hpyramid" => "worldedit.generation.pyramid".into(),
        "brush" => format!(
            "worldedit.brush.{}",
            a.get(0).map(String::as_str).unwrap_or("none")
        ),
        "tool" => format!(
            "worldedit.tool.{}",
            a.get(0).map(String::as_str).unwrap_or("none")
        ),
        _ => format!("worldedit.{name}"),
    };
    if name == "schem" || name == "schematic" {
        return schem(ctx, a);
    }
    permission(ctx, &node)?;
    match name{
 "wand"=>{let item=wand(ctx);ctx.give(&item,1);ctx.reply("Wand: left click first corner, right click second corner.");},
 "pos1"|"pos2"=>{let p=coordinates(ctx,a)?;corner(ctx,p,name=="pos2")?;},
 "hpos1"|"hpos2"=>{let hit=ctx.host.raycast(100.0).ok_or("No block in sight")?;corner(ctx,[hit.block_x,hit.block_y,hit.block_z],name=="hpos2")?;},
 "sel"=>{let kind=a.get(0).map(String::as_str).unwrap_or("cuboid");if !["cuboid","poly","cyl","sphere"].contains(&kind){return Err("Selectors: cuboid, poly, cyl, sphere".into());}let u=ctx.player_uuid().ok_or("Player required")?;let mut ss=sessions();let s=ss.entry(u).or_default();s.kind=kind.into();s.first=None;s.second=None;s.points.clear();s.region=None;ctx.reply(format!("Selection mode: {kind}."));},
 "chunk"=>{let p=ctx.try_player().ok_or("Player required")?.clone();let at=point(&p);let(min_y,max_y)=ctx.host.level(&p.dimension).and_then(|l|ctx.host.level_height(l)).unwrap_or((-64,320));let r=Region::cuboid([(at[0]>>4)*16,min_y,(at[2]>>4)*16],[(at[0]>>4)*16+15,max_y-1,(at[2]>>4)*16+15]);set_selection(p.uuid,&p.dimension,r);ctx.reply("Chunk selected.");},
 "size"=>{let r=selected(ctx)?;ctx.reply(format!("Selection: {:?}; bounding volume: {} blocks.",r.bounds(),r.bounding_volume().unwrap_or(u64::MAX)));},
 "expand"|"contract"|"shift"|"outset"|"inset"=>{let p=ctx.try_player().ok_or("Player required")?.clone();let mut r=selected(ctx)?;if name=="shift"{let n=number(a,0,1)?;let d=direction(ctx,a.get(1).map(String::as_str))?;r.translate(d.map(|v|v.checked_mul(n).ok_or("Coordinate overflow")).into_iter().collect::<Result<Vec<_>,_>>()?.try_into().unwrap())?;}else{let(mut lo,mut hi)=r.bounds();if name=="expand"&&a.get(0).is_some_and(|s|s=="vert"){let (min,max)=ctx.host.level(&p.dimension).and_then(|l|ctx.host.level_height(l)).unwrap_or((-64,320));lo[1]=min;hi[1]=max-1;}else{let n=positive(a,0,1)?;let reverse=if name=="contract"||name=="inset"{-1}else{1};if name=="outset"||name=="inset"{for i in 0..3{lo[i]=lo[i].checked_sub(n*reverse).ok_or("Coordinate overflow")?;hi[i]=hi[i].checked_add(n*reverse).ok_or("Coordinate overflow")?;}}else{let second=a.get(1).and_then(|s|s.parse::<i32>().ok()).unwrap_or(0);let d=direction(ctx,a.get(if second==0{1}else{2}).map(String::as_str))?;for i in 0..3{if d[i]>0{hi[i]=hi[i].checked_add(n*reverse).ok_or("Coordinate overflow")?;lo[i]=lo[i].checked_sub(second*reverse).ok_or("Coordinate overflow")?;}if d[i]<0{lo[i]=lo[i].checked_sub(n*reverse).ok_or("Coordinate overflow")?;hi[i]=hi[i].checked_add(second*reverse).ok_or("Coordinate overflow")?;}}}}if(0..3).any(|i|lo[i]>hi[i]){return Err("Selection would be empty".into());}r=Region::cuboid(lo,hi);}set_selection(p.uuid,&p.dimension,r);ctx.reply("Selection updated.");},
 "set"=>queue(ctx,selected(ctx)?,Operation::Set(pattern_arg(a,0)?),0)?,
 "replace"=>{let (mask,pat)=if a.len()==1{(Mask::Existing,pattern_arg(a,0)?)}else{(Mask::parse(a.get(0).unwrap())?,pattern_arg(a,1)?)};queue(ctx,selected(ctx)?,Operation::Replace(mask,pat),0)?;},
 "walls"|"outline"=>queue(ctx,selected(ctx)?,Operation::Walls(pattern_arg(a,0)?,name=="outline"),0)?,
 "overlay"=>queue_terrain(ctx,selected(ctx)?,Operation::Overlay(pattern_arg(a,0)?))?,
 "naturalize"=>queue(ctx,selected(ctx)?,Operation::Naturalize,0)?,
 "hollow"=>queue(ctx,selected(ctx)?,Operation::Hollow(positive(a,0,1)?,a.get(1).map(|s|Pattern::parse(s)).transpose()?.unwrap_or(Pattern::Block("minecraft:air".into()))),0)?,
 "line"=>{let u=ctx.player_uuid().ok_or("Player required")?;let(a1,b1)={let ss=sessions();let s=ss.get(&u).ok_or("Select two positions")?;(s.first.ok_or("First position missing")?,s.second.ok_or("Second position missing")?)};queue(ctx,selected(ctx)?,Operation::Line(pattern_arg(a,0)?,positive(a,1,1)?,a1,b1),0)?;},
 "generate"|"gen"=>{let pat=pattern_arg(a,0)?;let expr=Expr::parse(&a.rest(1))?;queue(ctx,selected(ctx)?,Operation::Generate(pat,expr),0)?;},
 "sphere"|"hsphere"|"cyl"|"hcyl"=>{let pat=pattern_arg(a,0)?;let r=positive(a,1,1)?;let reg=radius_region(ctx,r,if name.ends_with("cyl"){Some(number(a,2,1)?)}else{None})?;let op=if name.starts_with('h'){Operation::Shell(pat)}else{Operation::Set(pat)};queue(ctx,reg,op,0)?;},
 "pyramid"|"hpyramid"=>{let r=positive(a,1,1)?;let p=point(ctx.try_player().ok_or("Player required")?);queue(ctx,Region::cuboid([p[0]-r,p[1],p[2]-r],[p[0]+r,p[1]+r,p[2]+r]),Operation::Pyramid(pattern_arg(a,0)?,name=="hpyramid"),0)?;},
 "copy"|"cut"=>{let origin=point(ctx.try_player().ok_or("Player required")?);queue(ctx,selected(ctx)?,Operation::Copy{cut:name=="cut",origin},0)?;},
 "paste"=>{let p=point(ctx.try_player().ok_or("Player required")?);let c=sessions().get(&ctx.player_uuid().unwrap()).and_then(|s|s.clipboard.clone()).ok_or("Clipboard is empty")?;if !c.entities.is_empty(){return Err("Entity clipboard pasting is not implemented; refused before changing blocks".into());}let lo=std::array::from_fn(|i|p[i]+c.offset[i]);let hi=std::array::from_fn(|i|lo[i]+c.size[i] as i32-1);queue(ctx,Region::cuboid(lo,hi),Operation::Paste{clip:c,origin:p,air:!a.0.iter().any(|s|s=="-a")},0)?;},
 "rotate"|"flip"=>{let u=ctx.player_uuid().ok_or("Player required")?;if busy(u){return Err("Wait for the current edit".into());}let axis=if name=="flip"{let d=direction(ctx,a.get(0).map(String::as_str))?;d.iter().position(|n|*n!=0).unwrap()}else{0};let mut ss=sessions();let c=ss.entry(u).or_default().clipboard.as_mut().ok_or("Clipboard is empty")?;if name=="rotate"{let n=number(a,0,90)?;if n%90!=0{return Err("Rotation currently requires multiples of 90 degrees".into());}Arc::make_mut(c).rotate_y(n/90)?;}else{Arc::make_mut(c).flip(axis)?;}ctx.reply("Clipboard transformed.");},
 "undo"|"redo"=>{let u=ctx.player_uuid().ok_or("Player required")?;if busy(u){return Err("Wait for the current edit".into());}let mut ss=sessions();let s=ss.entry(u).or_default();let h=if name=="undo"{s.undo.pop_back()}else{s.redo.pop_back()}.ok_or("History is empty")?;drop(ss);let p=ctx.try_player().unwrap();if p.dimension!=h.dimension{return Err("Return to the edit's dimension first".into());}let min=std::array::from_fn(|i|h.changes.iter().map(|c|c.pos[i]).min().unwrap_or(0));let max=std::array::from_fn(|i|h.changes.iter().map(|c|c.pos[i]).max().unwrap_or(0));queue(ctx,Region::cuboid(min,max),Operation::History{changes:h.changes,reverse:true},if name=="undo"{1}else{2})?;},
 "clearclipboard"|"clearhistory"=>{let u=ctx.player_uuid().ok_or("Player required")?;let mut ss=sessions();let s=ss.entry(u).or_default();if name=="clearclipboard"{s.clipboard=None;}else{s.undo.clear();s.redo.clear();}ctx.reply("Cleared.");},
 "count"|"distr"=>queue(ctx,selected(ctx)?,Operation::Count(a.get(0).map(|s|Mask::parse(s)).transpose()?),0)?,
 "mask"|"gmask"=>{let u=ctx.player_uuid().ok_or("Player required")?;let m=Mask::parse(&a.rest(0))?;let mut ss=sessions();let s=ss.entry(u).or_default();if name=="mask"{s.mask=m;}else{s.gmask=m;}ctx.reply("Mask updated.");},
 "limit"=>{let n=number(a,0,-1)?;sessions().entry(ctx.player_uuid().ok_or("Player required")?).or_default().limit=if n<0{schematic::MAX_BLOCKS}else{n as usize};ctx.reply(format!("Block change limit: {n}."));},
 "fast"=>{let mut ss=sessions();let s=ss.entry(ctx.player_uuid().ok_or("Player required")?).or_default();s.fast=a.get(0).map(|s|s=="on").unwrap_or(!s.fast);ctx.reply(format!("Fast mode: {}.",s.fast));},
 "perf"=>ctx.reply("Edits use at most 256 scanned blocks per batch and a 3ms scan budget; neighbour updates follow //fast. Lighting and chunk sync remain engine-owned."),
 "cancel"=>{let u=ctx.player_uuid().ok_or("Player required")?;let job={let mut q=JOBS.lock().unwrap();q.iter().position(|j|j.uuid==u).and_then(|i|q.remove(i))};if let Some(j)=job{finish(ctx,j,Some("Cancelled".into()));}else{ctx.reply("No active edit.");}},
 "drain"|"fixwater"|"fixlava"|"snow"|"thaw"|"green"|"replacenear"|"removeabove"|"removebelow"=>{let p=point(ctx.try_player().ok_or("Player required")?);let r=positive(a,0,10)?;let reg=radius_region(ctx,r,None)?;let op=match name{"drain"=>Operation::Drain,"fixwater"=>Operation::Fix("minecraft:water".into()),"fixlava"=>Operation::Fix("minecraft:lava".into()),"snow"=>Operation::Snow,"thaw"=>Operation::Thaw,"green"=>Operation::Green,"replacenear"=>Operation::Replace(Mask::parse(a.get(1).ok_or("Source mask required")?)?,pattern_arg(a,2)?),_=>Operation::Set(Pattern::Block("minecraft:air".into()))};let reg=if name=="removeabove"||name=="removebelow"{let h=positive(a,1,256)?;Region::cuboid([p[0]-r,if name=="removebelow"{p[1]-h}else{p[1]+1},p[2]-r],[p[0]+r,if name=="removeabove"{p[1]+h}else{p[1]-1},p[2]+r])}else{reg};queue(ctx,reg,op,0)?;},
 "brush"=>{
 let kind=a.get(0).map(String::as_str).unwrap_or("none");let u=ctx.player_uuid().ok_or("Player required")?;let item=held_item(ctx)?;
 if kind=="none"{sessions().entry(u).or_default().brushes.remove(&item);ctx.reply("Brush unbound.");}
 else {if !["sphere","cylinder","smooth","gravity","clipboard"].contains(&kind){return Err("Brushes: sphere, cylinder, smooth, gravity, clipboard, none".into());}
 let(pat,r)=if kind=="sphere"||kind=="cylinder"{(pattern_arg(a,1)?,positive(a,2,2)?)}else{(Pattern::Block("minecraft:air".into()),positive(a,1,2)?)};
 if r>cfg_i(ctx,&["limits","max-brush-radius"],5) as i32{return Err("Maximum brush radius exceeded".into());}
 sessions().entry(u).or_default().brushes.insert(item,Brush{kind:kind.into(),pattern:pat,radius:r,height:number(a,3,1)?});ctx.reply(format!("Brush bound: {kind}."));}
 },
 "tool"=>{
 let kind=a.get(0).map(String::as_str).unwrap_or("none");let u=ctx.player_uuid().ok_or("Player required")?;let item=held_item(ctx)?;
 if kind=="none"{let mut ss=sessions();let s=ss.entry(u).or_default();s.brushes.remove(&item);s.tools.remove(&item);ctx.reply("Tool unbound.");}
 else {let tool=match kind{"selwand"|"farwand"=>Tool::FarWand,"info"|"inspect"=>Tool::Info,"repl"=>Tool::Replacer(pattern_arg(a,1)?),"navwand"=>Tool::Navigation,_=>return Err("Tools: selwand, farwand, info, inspect, repl, navwand, none".into())};sessions().entry(u).or_default().tools.insert(item,tool);ctx.reply(format!("Tool bound: {kind}."));}
 },
 "searchitem"=>{let needle=a.rest(0).to_lowercase();let mut matches=Vec::new();for id in 0..65536{let Some(name)=ctx.host.registry_name("minecraft:item",id)else{break;};if name.contains(&needle){matches.push(format!("{name} ({id})"));if matches.len()==100{break;}}}ctx.reply(format!("Items: {}",matches.join(", ")));},
 "butcher"=>{let p=ctx.try_player().ok_or("Player required")?.clone();let radius=positive(a,0,100)?;let mut n=0;for(id,kind,at)in ctx.host.level_entities(&p.dimension){if kind=="minecraft:player"||["item","experience_orb","armor_stand","item_frame","painting","boat","minecart"].iter().any(|s|kind.contains(s)){continue;}if (0..3).map(|i|(at[i]-p.position[i]).powi(2)).sum::<f64>()<=f64::from(radius).powi(2)&&ctx.host.kill_mob(&p.dimension,id){n+=1;}}ctx.reply(format!("Killed {n} mobs."));},
 "move"|"stack"=>{
    let p=ctx.try_player().ok_or("Player required")?.clone();let source=selected(ctx)?;let(lo,hi)=source.bounds();let n=positive(a,0,1)?;let d=direction(ctx,a.get(1).map(String::as_str))?;
    let delta=std::array::from_fn(|i|d[i]*if name=="move"{n}else{hi[i]-lo[i]+1});let repeats=if name=="move"{1}else{n};
    for i in 0..3{lo[i].checked_add(delta[i].checked_mul(repeats).ok_or("Coordinate overflow")?).ok_or("Coordinate overflow")?;hi[i].checked_add(delta[i]*repeats).ok_or("Coordinate overflow")?;}
    let origin=point(&p);queue(ctx,source.clone(),Operation::Copy{cut:false,origin},0)?;
    let mut q=JOBS.lock().unwrap();let j=q.iter_mut().find(|j|j.uuid==p.uuid).unwrap();j.transfer=Some(Transfer{clip:None,source,origin,delta,repeats,remove:name=="move",step:0});
 },
 "smooth"=>queue_terrain(ctx,selected(ctx)?,Operation::Smooth(positive(a,0,1)?))?,
 "fill"|"fillr"=>{let p=ctx.try_player().ok_or("Player required")?.clone();let origin=point(&p);let radius=positive(a,1,10)?;let depth=positive(a,2,256)?.max(1);let r=Region::Cylinder{center:[origin[0],origin[2]],radius:[f64::from(radius);2],min_y:origin[1]-depth+1,max_y:origin[1]};queue(ctx,r,Operation::Flood{pattern:pattern_arg(a,0)?,recursive:name=="fillr"},0)?;let mut jobs=JOBS.lock().unwrap();let j=jobs.iter_mut().find(|j|j.uuid==p.uuid).unwrap();j.frontier=Some(VecDeque::from([origin]));j.visited.insert(origin);},
 "regen"=>return Err(format!("//{name} is not implemented yet; no world changes made")),
 _=>return Err(format!("Unknown WorldEdit command: {name}")),
 }
    Ok(())
}
pub fn plugin() -> Plugin {
    hplug::audit::install_selection_provider(|u| {
        selection(u).map(|(dim, r)| {
            let (lo, hi) = r.bounds();
            (dim, lo, hi)
        })
    });
    let mut p = Plugin::new("worldedit").every(1, tick).on_action(|ctx, a| {
        let Some(player) = ctx.try_player().cloned() else {
            return false;
        };
        let held = ctx
            .main_hand_item(player.uuid)
            .map(|s| s.item.to_string())
            .unwrap_or_default();
        let tool = sessions()
            .get(&player.uuid)
            .and_then(|s| s.tools.get(&held).cloned());
        if let Some(tool) = tool {
            if let Err(e) = permission(ctx, "worldedit.tool.*") {
                ctx.tell(player.uuid, e);
                return true;
            }
            let target = match a {
                Action::UseItemOn { pos, .. } | Action::LeftClickBlock { pos } => Some(*pos),
                Action::UseItem { .. } => ctx
                    .host
                    .raycast(100.0)
                    .map(|h| [h.block_x, h.block_y, h.block_z]),
                _ => None,
            };
            if let Some(pos) = target {
                let result = match tool {
                    Tool::FarWand => corner(ctx, pos, !matches!(a, Action::LeftClickBlock { .. })),
                    Tool::Info => {
                        let block = ctx
                            .host
                            .level(&player.dimension)
                            .and_then(|l| ctx.host.level_block_state(l, pos))
                            .unwrap_or_default();
                        ctx.tell(
                            player.uuid,
                            format!("{}, {}, {}: {block}", pos[0], pos[1], pos[2]),
                        );
                        Ok(())
                    }
                    Tool::Replacer(pattern) => {
                        queue(ctx, Region::cuboid(pos, pos), Operation::Set(pattern), 0)
                    }
                    Tool::Navigation => {
                        ctx.teleport_to(
                            &player.name,
                            &player.dimension,
                            [
                                f64::from(pos[0]) + 0.5,
                                f64::from(pos[1]) + 1.0,
                                f64::from(pos[2]) + 0.5,
                            ],
                            None,
                        );
                        Ok(())
                    }
                };
                if let Err(e) = result {
                    ctx.tell(player.uuid, e);
                }
                return true;
            }
        }
        if held == wand(ctx) {
            let result = match a {
                Action::LeftClickBlock { pos } => Some(corner(ctx, *pos, false)),
                Action::UseItemOn { pos, .. } => Some(corner(ctx, *pos, true)),
                _ => None,
            };
            if let Some(r) = result {
                if let Err(e) = r {
                    ctx.tell(player.uuid, e);
                }
                return true;
            }
        }
        if let Action::UseItemOn { pos, .. } = a {
            let brush = sessions()
                .get(&player.uuid)
                .and_then(|s| s.brushes.get(&held).cloned());
            if let Some(b) = brush {
                if let Err(e) = permission(ctx, &format!("worldedit.brush.{}", b.kind)) {
                    ctx.tell(player.uuid, e);
                    return true;
                }
                let r = Region::Ellipsoid {
                    center: *pos,
                    radius: [f64::from(b.radius); 3],
                };
                let op = match b.kind.as_str() {
                    "sphere" => Operation::Set(b.pattern),
                    "cylinder" => Operation::Set(b.pattern),
                    "smooth" => Operation::Smooth(1),
                    "gravity" => Operation::Gravity,
                    _ => {
                        let Some(c) = sessions()
                            .get(&player.uuid)
                            .and_then(|s| s.clipboard.clone())
                        else {
                            ctx.tell(player.uuid, "Clipboard is empty");
                            return true;
                        };
                        let lo = std::array::from_fn(|i| pos[i] + c.offset[i]);
                        let hi = std::array::from_fn(|i| lo[i] + c.size[i] as i32 - 1);
                        if let Err(e) = queue(
                            ctx,
                            Region::cuboid(lo, hi),
                            Operation::Paste {
                                clip: c,
                                origin: *pos,
                                air: false,
                            },
                            0,
                        ) {
                            ctx.tell(player.uuid, e);
                        }
                        return true;
                    }
                };
                let r = if b.kind == "cylinder" {
                    Region::Cylinder {
                        center: [pos[0], pos[2]],
                        radius: [f64::from(b.radius); 2],
                        min_y: pos[1],
                        max_y: pos[1] + b.height - 1,
                    }
                } else {
                    r
                };
                let result = if b.kind == "smooth" || b.kind == "gravity" {
                    queue_terrain(ctx, r, op)
                } else {
                    queue(ctx, r, op, 0)
                };
                if let Err(e) = result {
                    ctx.tell(player.uuid, e);
                } else {
                    let mask = sessions()
                        .get(&player.uuid)
                        .map(|s| s.mask.clone())
                        .unwrap_or(Mask::Any);
                    if let Some(j) = JOBS
                        .lock()
                        .unwrap()
                        .iter_mut()
                        .find(|j| j.uuid == player.uuid)
                    {
                        j.mask = mask;
                    }
                }
                return true;
            }
        }
        false
    });
    for name in [
        "wand",
        "pos1",
        "pos2",
        "hpos1",
        "hpos2",
        "chunk",
        "expand",
        "contract",
        "shift",
        "outset",
        "inset",
        "size",
        "sel",
        "set",
        "replace",
        "overlay",
        "walls",
        "outline",
        "smooth",
        "naturalize",
        "hollow",
        "line",
        "sphere",
        "hsphere",
        "cyl",
        "hcyl",
        "pyramid",
        "hpyramid",
        "generate",
        "fill",
        "fillr",
        "drain",
        "fixwater",
        "fixlava",
        "removeabove",
        "removebelow",
        "replacenear",
        "thaw",
        "snow",
        "green",
        "butcher",
        "count",
        "distr",
        "copy",
        "cut",
        "paste",
        "rotate",
        "flip",
        "move",
        "stack",
        "undo",
        "redo",
        "clearhistory",
        "clearclipboard",
        "regen",
        "brush",
        "tool",
        "mask",
        "gmask",
        "limit",
        "fast",
        "perf",
        "searchitem",
        "schem",
        "cancel",
    ] {
        p = p
            .command(&format!("/{name} [args:text]"), 0, move |ctx, a| {
                command(ctx, name, a)
            })
            .alias(name);
    }
    p
}
