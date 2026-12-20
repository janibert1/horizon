//! Distant Horizons support (DHSupport 0.14.0) for Horizon: serves LOD data to Distant Horizons clients on the
//! `distant_horizons:msg` plugin channel (protocol 15). The LOD database is DHSupport's own SQLite file and schema
//! (the existing `data.sqlite` works as it is), sections are built from the world by ports of its two builders,
//! block changes refresh the LODs and push them to nearby clients, and `/dhs` has all the Java subcommands.
//! See `docs/lanes/dhsupport.md` for what the engine cannot yet give (other levels' light and biomes, the vanilla
//! world border, real LZMA compression).
#![allow(dead_code)]
mod cfg;
mod lod;
mod repo;
mod wire;
mod xz;

use cfg::Cfg;
use horizon_client::mod_api::{Host, LevelRef};
use hplug::json::{Value, json};
use hplug::{Args, CmdResult, Ctx, Plugin};
use lod::{BuildOptions, Builder, BuilderKind, Lod, WorldView};
use rusqlite::Connection;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{Sender, channel};
use wire::{In, RemoteConfig, SectionPos, ServerLimits};

type Task = Box<dyn FnOnce(&mut Ctx) + Send>;
type DbJob = Box<dyn FnOnce(&Connection) + Send>;

const CHUNK_LOAD_TIMEOUT_TICKS: u64 = 400;
const COLUMNS_PER_TICK: usize = 256;
const OUTBOX_PER_TICK: usize = 256;

struct Pl {
    cfg: RemoteConfig,
    buffer_id: i32,
}

struct Waiter {
    player: u128,
    tracker: i32,
    timestamp: Option<i64>,
}

#[derive(PartialEq)]
enum Phase {
    Load,
    Build,
}

#[allow(dead_code)]
struct Job {
    dim: String,
    world_id: String,
    sx: i32,
    sz: i32,
    phase: Phase,
    started: u64,
    chunks: Vec<[i32; 2]>,
    builder: Option<Builder>,
    waiters: Vec<Waiter>,
    /// a changed LOD: push it to the players in range when it is rebuilt
    push_update: bool,
    /// the dimension's real blocks are not available: use the configured dummy column
    dummy: bool,
    /// pre-generation / benchmark bookkeeping
    kind: JobKind,
}

#[derive(PartialEq, Clone, Copy)]
enum JobKind {
    Request,
    Pregen,
    Bench,
}

#[allow(dead_code)]
struct Pregen {
    dim: String,
    world_id: String,
    cx: i32,
    cz: i32,
    x: i32,
    z: i32,
    dir: usize,
    step: i32,
    side: i32,
    along: i32,
    total: i64,
    done_steps: i64,
    in_flight: i64,
    force: bool,
    running: bool,
    started_ms: u64,
    stopped_ms: u64,
}

#[allow(dead_code)]
struct Bench {
    left: i64,
    concurrency: i64,
    in_flight: i64,
    started_ms: u64,
    total: i64,
    requester: Option<u128>,
    dim: String,
}

struct St {
    cfg: Cfg,
    loaded: bool,
    players: HashMap<u128, Pl>,
    jobs: Vec<Job>,
    queued: HashSet<(String, i32, i32)>,
    touched: HashSet<(String, i32, i32)>,
    paused: bool,
    pregen: HashMap<String, Pregen>,
    bench: Option<Bench>,
    done_ms: VecDeque<u64>,
    tasks: Vec<Task>,
    outbox: VecDeque<(u128, String, Vec<u8>)>,
    db: Option<(PathBuf, Sender<DbJob>)>,
    world_ids: BTreeMap<String, String>,
    audit: Option<hplug::audit::Subscription>,
}

static ST: Mutex<Option<St>> = Mutex::new(None);
static TOUCHED: Mutex<Option<HashSet<(String, i32, i32)>>> = Mutex::new(None);

fn st<T>(f: impl FnOnce(&mut St) -> T) -> T {
    let mut g = ST.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| St {
        cfg: Cfg::default(),
        loaded: false,
        players: HashMap::new(),
        jobs: vec![],
        queued: HashSet::new(),
        touched: HashSet::new(),
        paused: false,
        pregen: HashMap::new(),
        bench: None,
        done_ms: VecDeque::new(),
        tasks: vec![],
        outbox: VecDeque::new(),
        db: None,
        world_ids: BTreeMap::new(),
        audit: None,
    }))
}

fn push_task(f: impl FnOnce(&mut Ctx) + Send + 'static) {
    st(|s| s.tasks.push(Box::new(f)));
}

// ------------------------------------------------------------------------------------------------ worlds

/// The Bukkit world name of a dimension (`world`, `world_nether`, `world_the_end`, `<name>` of an extra level).
pub fn world_name(dim: &str) -> String {
    match dim {
        "minecraft:overworld" => "world".into(),
        "minecraft:the_nether" => "world_nether".into(),
        "minecraft:the_end" => "world_the_end".into(),
        o => o.rsplit(':').next().unwrap_or(o).to_owned(),
    }
}

/// `BukkitWorldInterface.getKey`: the name without anything outside `[a-zA-Z0-9_-]`.
pub fn level_key_of(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

/// A stable UUID for a dimension without a configured one (FNV-1a, 128 bit, as a version-8 style UUID).
pub fn derived_world_id(dim: &str) -> String {
    let mut h: u128 = 0x6c62272e07bb014262b821756295c58d;
    for b in dim.bytes() {
        h ^= b as u128;
        h = h.wrapping_mul(0x0000000001000000000000000000013B);
    }
    h = (h & !(0xF << 76)) | (8 << 76);
    h = (h & !(0x3 << 62)) | (2 << 62);
    hplug::uuid_dashed(h)
}

fn world_id(dim: &str) -> String {
    st(|s| s.world_ids.get(dim).cloned()).unwrap_or_else(|| derived_world_id(dim))
}

fn dim_of_name(ctx: &Ctx, name: &str) -> Option<String> {
    ctx.host
        .levels()
        .into_iter()
        .find(|d| world_name(d).replace(' ', "_") == name)
}

fn dim_of_key(ctx: &Ctx, key: &str) -> Option<String> {
    ctx.host.levels().into_iter().find(|d| d == key)
}

fn limits(cfg: &Cfg, dim: &str) -> ServerLimits {
    let w = world_name(dim);
    let w = Some(w.as_str());
    ServerLimits {
        distant_generation_enabled: cfg.bool(w, "distant_generation_enabled"),
        render_distance: cfg.int_or(w, "render_distance", 1024) as i32,
        concurrency: cfg.int_or(w, "full_data_request_concurrency_limit", 20) as i32,
        real_time_updates_enabled: cfg.bool(w, "real_time_updates_enabled"),
        real_time_update_radius: cfg.int_or(w, "real_time_update_radius", 128) as i32,
        login_data_sync_enabled: cfg.bool(w, "login_data_sync_enabled"),
        login_data_sync_radius: cfg.int_or(w, "login_data_sync_radius", 128) as i32,
        login_data_sync_rc_limit: cfg.int_or(w, "login_data_sync_rc_limit", 50) as i32,
        max_data_transfer_speed: cfg.int_or(w, "max_data_transfer_speed", 0) as i32,
        border: border_of(cfg, &world_name(dim)),
    }
}

/// The world border LODs are limited to: the configured one (`border_center_x/z`, `border_radius`). The vanilla
/// border has no API for plugins yet, so `use_vanilla_world_border` finds nothing to use.
fn border_of(cfg: &Cfg, world: &str) -> Option<(i32, i32, i32)> {
    let x = cfg.int(Some(world), "border_center_x")?;
    let z = cfg.int(Some(world), "border_center_z")?;
    let r = cfg.int(Some(world), "border_radius")?;
    Some((x as i32, z as i32, r as i32))
}

// ------------------------------------------------------------------------------------------------ database

fn db_path(ctx: &Ctx, cfg: &Cfg) -> PathBuf {
    let datadir = ctx
        .host
        .config_dir()
        .map(|d| d.join("hplug").join("dhsupport"))
        .unwrap_or_else(|_| PathBuf::from("dhsupport"));
    let raw = cfg
        .string(None, "database_path")
        .unwrap_or_else(|| "{datadir}/data.sqlite".into());
    PathBuf::from(raw.replace("{datadir}", &datadir.to_string_lossy()))
}

fn db_sender(path: &PathBuf) -> Option<Sender<DbJob>> {
    st(|s| {
        if let Some((p, tx)) = &s.db {
            if p == path {
                return Some(tx.clone());
            }
        }
        let (tx, rx) = channel::<DbJob>();
        let p = path.clone();
        let started = std::thread::Builder::new()
            .name("dhsupport-db".into())
            .spawn(move || {
                let conn = match repo::open(&p) {
                    Ok(c) => c,
                    Err(e) => {
                        println!(
                            "[dhsupport] Failed to initialize database {}: {e}",
                            p.display()
                        );
                        return;
                    }
                };
                for job in rx {
                    job(&conn);
                }
            });
        started.ok()?;
        s.db = Some((path.clone(), tx.clone()));
        Some(tx)
    })
}

fn db(f: impl FnOnce(&Connection) + Send + 'static) {
    let path = st(|s| s.db.as_ref().map(|(p, _)| p.clone()));
    if let Some(p) = path {
        if let Some(tx) = db_sender(&p) {
            let _ = tx.send(Box::new(f));
        }
    }
}

// ------------------------------------------------------------------------------------------------ sending

fn queue_send(player: u128, bytes: Vec<u8>) {
    st(|s| {
        s.outbox
            .push_back((player, wire::CHANNEL.to_owned(), bytes))
    });
}

/// `FullDataChunkMessage`s then the response, as `LodHandler` does.
fn send_lod(player: u128, tracker: i32, lod: &repo::StoredLod) {
    let buffer = st(|s| {
        let p = s.players.get_mut(&player)?;
        p.buffer_id += 1;
        Some(p.buffer_id)
    });
    let Some(buffer) = buffer else { return };
    for (piece, first) in wire::pieces(&lod.data) {
        queue_send(player, wire::data_chunk(buffer, piece, first));
    }
    queue_send(
        player,
        wire::full_data_response(tracker, Some((buffer, &lod.beacons))),
    );
}

fn reject(player: u128, tracker: i32, kind: i32, message: &str) {
    queue_send(player, wire::exception(tracker, kind, message));
}

fn flush_outbox(ctx: &mut Ctx) {
    for _ in 0..OUTBOX_PER_TICK {
        let Some((to, ch, bytes)) = st(|s| s.outbox.pop_front()) else {
            break;
        };
        let _ = ctx.host.send_custom_payload_to_player(to, &ch, &bytes);
    }
}

// ------------------------------------------------------------------------------------------------ requests

fn player_dim(ctx: &Ctx, uuid: u128) -> Option<String> {
    ctx.online()
        .into_iter()
        .find(|p| p.uuid == uuid)
        .map(|p| p.dimension)
}

fn on_message(ctx: &mut Ctx, channel: &str, data: &[u8]) {
    if channel != wire::CHANNEL {
        return;
    }
    let Some(player) = ctx.player_uuid() else {
        return;
    };
    let msg = match wire::parse(data) {
        Ok(m) => m,
        Err(wire::ParseError::Version { client }) => {
            let reason = format!(
                "{} is outdated.",
                if client > wire::PROTOCOL {
                    "Server"
                } else {
                    "Client"
                }
            );
            queue_send(player, wire::close_reason(&reason));
            ctx.tell(player, format!("§cDistant Horizons: {reason}"));
            return;
        }
        Err(wire::ParseError::Malformed) => {
            println!(
                "[dhsupport] Error while parsing incoming plugin message: {}",
                data.iter()
                    .take(32)
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            );
            return;
        }
    };
    match msg {
        In::CloseReason(r) => {
            ctx.tell(player, format!("§cDistant Horizons: {r}"));
        }
        In::LevelInitRequest(key) => {
            let Some(dim) = dim_of_key(ctx, &key) else {
                println!(
                    "[dhsupport] Player {} requested init for unknown world {key}.",
                    ctx.sender_name()
                );
                return;
            };
            let (server_key, prefix) = st(|s| {
                (
                    s.cfg
                        .string(Some(&world_name(&dim)), "server_key")
                        .unwrap_or_default(),
                    s.cfg.string(Some(&world_name(&dim)), "level_key_prefix"),
                )
            });
            let level = format!(
                "{}{}",
                prefix.unwrap_or_default(),
                level_key_of(&world_name(&dim))
            );
            queue_send(
                player,
                wire::level_init(&key, &server_key, &level, hplug::now_ms() as i64),
            );
        }
        In::Config(client) => {
            let Some(dim) = player_dim(ctx, player) else {
                return;
            };
            let name = ctx.sender_name();
            let node = format!("distant_horizons.worlds.{}", world_name(&dim));
            let allowed = ctx.try_player().is_none_or(|p| {
                !is_permission_set(ctx, p.uuid, &p.name, &node)
                    || ctx.has_perm(p.uuid, &p.name, &node)
            });
            let lim = st(|s| limits(&s.cfg, &dim));
            let (merged, notes) = wire::merge_config(&lim, &client, allowed);
            for n in notes {
                match n {
                    wire::Notice::ClientDisabledGeneration => {
                        ctx.tell(player, "§6This server supports Distant Horizons, but you have disabled Distant Generation in your DH settings.");
                    }
                    wire::Notice::Denied => println!(
                        "[dhsupport] Player {name} has been denied the use of Distant Horizons through permissions."
                    ),
                }
            }
            st(|s| {
                let buffer = s.players.get(&player).map(|p| p.buffer_id).unwrap_or(0);
                s.players.insert(
                    player,
                    Pl {
                        cfg: merged.clone(),
                        buffer_id: buffer,
                    },
                );
            });
            queue_send(player, wire::remote_config(&merged));
        }
        In::Cancel { .. } | In::Other(_) => {}
        In::FullDataRequest {
            tracker,
            pos,
            timestamp,
            ..
        } => full_data_request(ctx, player, tracker, pos, timestamp),
    }
}

/// `player.isPermissionSet(node)`: a node permissions.json says something about (granted or denied).
fn is_permission_set(ctx: &Ctx, uuid: u128, name: &str, node: &str) -> bool {
    let doc = hplug::read_permissions(&*ctx.host);
    let env = hplug::perm_env_for(&*ctx.host, &doc, uuid);
    hplug::with_perm_env(env, || hplug::perm_verdict(&doc, uuid, name, node)).is_some()
}

fn full_data_request(
    ctx: &mut Ctx,
    player: u128,
    tracker: i32,
    pos: SectionPos,
    timestamp: Option<i64>,
) {
    if pos.detail() != 6 {
        return reject(
            player,
            tracker,
            wire::EX_SECTION_REQUIRES_SPLITTING,
            "Only detail level 6 is supported",
        );
    }
    let Some(dim) = player_dim(ctx, player) else {
        return;
    };
    let wname = world_name(&dim);
    let (generation, builder, paused, border, has_player) = st(|s| {
        let w = Some(wname.as_str());
        (
            s.cfg.bool(w, "distant_generation_enabled")
                && s.players
                    .get(&player)
                    .is_some_and(|p| p.cfg.distant_generation_enabled),
            s.cfg
                .string(w, "builder_type")
                .unwrap_or_else(|| "FullBuilder".into()),
            s.paused,
            border_of(&s.cfg, &wname),
            s.players.contains_key(&player),
        )
    });
    if !has_player {
        return reject(player, tracker, wire::EX_REQUEST_REJECTED, "Internal error");
    }
    if !generation {
        return reject(
            player,
            tracker,
            wire::EX_SECTION_REQUIRES_SPLITTING,
            "Server has disabled distant generation",
        );
    }
    let (sx, sz) = (pos.x(), pos.z());
    if let Some((cx, cz, r)) = border {
        let (wx, wz) = (sx * 64, sz * 64);
        if wx + 64 < cx - r || wx > cx + r || wz + 64 < cz - r || wz > cz + r {
            return reject(player, tracker, wire::EX_REQUEST_REJECTED, "World border");
        }
    }
    let wid = world_id(&dim);
    let builder_none = builder.eq_ignore_ascii_case("none");
    db(move |c| {
        let exists = repo::exists(c, &wid, sx, sz).unwrap_or(false);
        if (builder_none || paused) && !exists {
            let msg = if builder_none {
                "Server has disabled LOD builder"
            } else {
                "Server has paused Distant Horizons"
            };
            return push_task(move |_| reject(player, tracker, wire::EX_REQUEST_REJECTED, msg));
        }
        match repo::load(c, &wid, sx, sz) {
            Ok(Some(found)) => push_task(move |_| answer_with(player, tracker, timestamp, &found)),
            Ok(None) => push_task(move |ctx| {
                enqueue_job(
                    ctx,
                    dim,
                    wid,
                    sx,
                    sz,
                    Some(Waiter {
                        player,
                        tracker,
                        timestamp,
                    }),
                    false,
                    JobKind::Request,
                )
            }),
            Err(e) => {
                println!("[dhsupport] Could not load LOD: {e}");
                push_task(move |_| {
                    reject(player, tracker, wire::EX_REQUEST_REJECTED, "Internal error")
                });
            }
        }
    });
}

/// The client has the current LOD when its timestamp (ms) is not older than the stored one (s).
fn answer_with(player: u128, tracker: i32, timestamp: Option<i64>, found: &repo::StoredLod) {
    let send_data = timestamp.is_none_or(|t| t / 1000 < found.timestamp);
    if send_data {
        send_lod(player, tracker, found);
    } else {
        queue_send(player, wire::full_data_response(tracker, None));
    }
}

// ------------------------------------------------------------------------------------------------ jobs

fn enqueue_job(
    ctx: &mut Ctx,
    dim: String,
    wid: String,
    sx: i32,
    sz: i32,
    waiter: Option<Waiter>,
    push_update: bool,
    kind: JobKind,
) {
    let key = (dim.clone(), sx, sz);
    let existing = st(|s| {
        if let Some(j) = s
            .jobs
            .iter_mut()
            .find(|j| j.dim == dim && j.sx == sx && j.sz == sz && j.kind != JobKind::Bench)
        {
            if let Some(w) = waiter.as_ref() {
                j.waiters.push(Waiter {
                    player: w.player,
                    tracker: w.tracker,
                    timestamp: w.timestamp,
                });
            }
            j.push_update |= push_update;
            true
        } else {
            false
        }
    });
    if existing {
        return;
    }
    let wname = world_name(&dim);
    let (generate, dummy_spec) = st(|s| {
        (
            s.cfg.bool(Some(&wname), "generate_new_chunks"),
            s.cfg.list("dummy_chunk"),
        )
    });
    let mut chunks = vec![];
    for dx in 0..4 {
        for dz in 0..4 {
            chunks.push([sx * 4 + dx, sz * 4 + dz]);
        }
    }
    // generate_new_chunks = false: only chunks that exist on disk (or are loaded) may be used
    let mut dummy = false;
    if !generate {
        let missing = chunks
            .iter()
            .any(|c| !ctx.host.chunk_is_loaded(&dim, *c) && !chunk_on_disk(ctx, &dim, *c));
        if missing {
            if dummy_spec.is_empty() {
                if let Some(w) = waiter {
                    reject(
                        w.player,
                        w.tracker,
                        wire::EX_REQUEST_REJECTED,
                        "No LOD available",
                    );
                }
                return;
            }
            dummy = true;
        }
    }
    let now = ctx.tick();
    if !dummy {
        for c in &chunks {
            ctx.host
                .chunk_load_request(&format!("dhsupport:{sx}:{sz}"), &dim, *c);
        }
    }
    st(|s| {
        s.queued.insert(key);
        s.jobs.push(Job {
            dim,
            world_id: wid,
            sx,
            sz,
            phase: if dummy { Phase::Build } else { Phase::Load },
            started: now,
            chunks,
            builder: None,
            waiters: waiter.into_iter().collect(),
            push_update,
            dummy,
            kind,
        })
    });
}

/// Whether the region file of a chunk exists (`BukkitWorldInterface.chunkExists` looked at `region/r.X.Z.mca`).
fn chunk_on_disk(ctx: &Ctx, dim: &str, chunk: [i32; 2]) -> bool {
    let Some(world) = ctx.host.world_dir() else {
        return false;
    };
    let sub = match dim {
        "minecraft:overworld" => PathBuf::from("region"),
        "minecraft:the_nether" => PathBuf::from("DIM-1/region"),
        "minecraft:the_end" => PathBuf::from("DIM1/region"),
        other => PathBuf::from("dimensions")
            .join(other.replace(':', "/"))
            .join("region"),
    };
    world
        .join(sub)
        .join(format!("r.{}.{}.mca", chunk[0] >> 5, chunk[1] >> 5))
        .exists()
}

fn options_for(cfg: &Cfg, w: &str) -> (BuilderKind, BuildOptions) {
    let ww = Some(w);
    let kind = match cfg
        .string(ww, "builder_type")
        .unwrap_or_default()
        .to_lowercase()
        .as_str()
    {
        "fastoverworldbuilder" => BuilderKind::FastOverworld,
        _ => BuilderKind::Full,
    };
    (
        kind,
        BuildOptions {
            include_non_colliding_top: cfg.bool(ww, "include_non-colliding_top_layer"),
            underglow_hack: cfg.bool(ww, "perform_underglow_hack"),
            sample_biomes_3d: cfg.bool(ww, "sample_biomes_3d"),
            scan_to_sea_level: cfg.bool(ww, "scan_to_sea_level"),
            fast_underfill: cfg.bool(ww, "fast_underfill"),
        },
    )
}

fn run_jobs(ctx: &mut Ctx) {
    let now = ctx.tick();
    let mut budget = COLUMNS_PER_TICK
        * st(|s| s.cfg.int_or(None, "scheduler_threads", 4).clamp(1, 16)) as usize
        / 4;
    let mut finished: Vec<Job> = vec![];
    let mut rejected: Vec<(Job, &'static str)> = vec![];
    let mut jobs: Vec<Job> = st(|s| std::mem::take(&mut s.jobs));
    let mut i = 0;
    while i < jobs.len() {
        let j = &mut jobs[i];
        if j.phase == Phase::Load {
            let ready = j
                .chunks
                .iter()
                .all(|c| ctx.host.chunk_is_loaded(&j.dim, *c));
            if ready {
                j.phase = Phase::Build;
            } else if now.saturating_sub(j.started) > CHUNK_LOAD_TIMEOUT_TICKS {
                let j = jobs.remove(i);
                rejected.push((j, "No LOD available"));
                continue;
            } else {
                i += 1;
                continue;
            }
        }
        if budget == 0 {
            i += 1;
            continue;
        }
        if j.builder.is_none() {
            let (kind, opts) = st(|s| options_for(&s.cfg, &world_name(&j.dim)));
            j.builder = Some(Builder::new(kind, opts, SectionPos::new(6, j.sx, j.sz)));
        }
        let take = budget.min(256);
        let mut view = make_view(ctx, j);
        if let Some(b) = j.builder.as_mut() {
            b.step(&mut *view, take);
        }
        drop(view);
        budget -= take.min(budget);
        if j.builder.as_ref().is_some_and(|b| b.done()) {
            finished.push(jobs.remove(i));
        } else {
            i += 1;
        }
    }
    st(|s| s.jobs.append(&mut jobs));
    for (j, why) in rejected {
        release(ctx, &j);
        for w in &j.waiters {
            reject(w.player, w.tracker, wire::EX_REQUEST_REJECTED, why);
        }
        job_over(&j, false);
    }
    for mut j in finished {
        let lod = j.builder.take().unwrap().finish();
        release(ctx, &j);
        complete(ctx, j, lod);
    }
}

fn release(ctx: &mut Ctx, j: &Job) {
    if !j.dummy {
        for c in &j.chunks {
            ctx.host
                .chunk_load_release(&format!("dhsupport:{}:{}", j.sx, j.sz), &j.dim, *c);
        }
    }
}

fn job_over(j: &Job, ok: bool) {
    st(|s| {
        s.queued.remove(&(j.dim.clone(), j.sx, j.sz));
        if ok {
            s.done_ms.push_back(hplug::now_ms());
        }
        match j.kind {
            JobKind::Pregen => {
                if let Some(p) = s.pregen.get_mut(&world_name(&j.dim)) {
                    p.in_flight -= 1;
                }
            }
            JobKind::Bench => {
                if let Some(b) = s.bench.as_mut() {
                    b.in_flight -= 1;
                }
            }
            JobKind::Request => {}
        }
    });
}

/// A built section: encode, save, answer the waiting requests, push it to the players in range.
fn complete(_ctx: &mut Ctx, j: Job, lod: Lod) {
    let blob = lod.encode(hplug::now_ms() as i64);
    let beacons = lod::beacons_bytes(&lod.beacons);
    job_over(&j, true);
    if j.kind == JobKind::Bench {
        return;
    }
    let (wid, sx, sz) = (j.world_id.clone(), j.sx, j.sz);
    let dim = j.dim.clone();
    let waiters = j.waiters;
    let push = j.push_update;
    db(move |c| {
        let stored = match repo::save(c, &wid, sx, sz, &blob, &beacons) {
            Ok(s) => s,
            Err(e) => {
                println!("[dhsupport] Could not save LOD: {e}");
                return push_task(move |_| {
                    for w in waiters {
                        reject(
                            w.player,
                            w.tracker,
                            wire::EX_REQUEST_REJECTED,
                            "Internal error",
                        );
                    }
                });
            }
        };
        push_task(move |ctx| {
            for w in &waiters {
                answer_with(w.player, w.tracker, w.timestamp, &stored);
            }
            if push {
                push_update(ctx, &dim, sx, sz, &stored);
            }
        });
    });
}

/// `updateTouchedLods`: the rebuilt LOD to every DH player of the dimension within their real-time radius.
fn push_update(ctx: &mut Ctx, dim: &str, sx: i32, sz: i32, lod: &repo::StoredLod) {
    let wname = world_name(dim);
    let (enabled, prefix) = st(|s| {
        (
            s.cfg.bool(Some(&wname), "real_time_updates_enabled"),
            s.cfg
                .string(Some(&wname), "level_key_prefix")
                .unwrap_or_default(),
        )
    });
    if !enabled {
        return;
    }
    let level_key = format!("{prefix}{}", level_key_of(&wname));
    let (lcx, lcz) = (sx << 2, sz << 2);
    for p in ctx.online() {
        if p.dimension != dim {
            continue;
        }
        let Some(radius) = st(|s| {
            s.players
                .get(&p.uuid)
                .filter(|x| x.cfg.real_time_updates_enabled)
                .map(|x| x.cfg.real_time_update_radius)
        }) else {
            continue;
        };
        let (pcx, pcz) = (
            (p.position[0].floor() as i32) >> 4,
            (p.position[2].floor() as i32) >> 4,
        );
        if (lcx - pcx).abs() > radius || (lcz - pcz).abs() > radius {
            continue;
        }
        let buffer = st(|s| {
            s.players.get_mut(&p.uuid).map(|x| {
                x.buffer_id += 1;
                x.buffer_id
            })
        });
        let Some(buffer) = buffer else { continue };
        for (piece, first) in wire::pieces(&lod.data) {
            queue_send(p.uuid, wire::data_chunk(buffer, piece, first));
        }
        queue_send(
            p.uuid,
            wire::partial_update(&level_key, buffer, &lod.beacons),
        );
    }
}

// ------------------------------------------------------------------------------------------------ the world, for the builders

struct Dummy {
    column: BTreeMap<i32, String>,
    min_y: i32,
    max_y: i32,
}

impl WorldView for Dummy {
    fn min_y(&self) -> i32 {
        self.min_y
    }
    fn max_y(&self) -> i32 {
        self.max_y
    }
    fn sea_level(&self) -> i32 {
        63.clamp(self.min_y, self.max_y)
    }
    fn highest_y(&mut self, _x: i32, _z: i32) -> i32 {
        self.column
            .keys()
            .next_back()
            .copied()
            .unwrap_or(self.min_y)
    }
    fn material(&mut self, _x: i32, y: i32, _z: i32) -> String {
        self.column
            .get(&y)
            .cloned()
            .unwrap_or_else(|| "minecraft:air".into())
    }
    fn state_key(&mut self, x: i32, y: i32, z: i32) -> String {
        self.material(x, y, z)
    }
    fn properties(&mut self, _x: i32, _y: i32, _z: i32) -> Vec<(String, String)> {
        vec![]
    }
    fn biome(&mut self, _x: i32, _y: i32, _z: i32) -> String {
        "minecraft:plains".into()
    }
    fn sky_light(&mut self, x: i32, y: i32, z: i32) -> u8 {
        if self.material(x, y + 1, z) == "minecraft:air" {
            15
        } else {
            0
        }
    }
    fn block_light(&mut self, _x: i32, _y: i32, _z: i32) -> u8 {
        0
    }
    fn is_beacon(&mut self, _x: i32, _y: i32, _z: i32) -> bool {
        false
    }
    fn beacon_color(&mut self, _x: i32, _y: i32, _z: i32) -> i32 {
        0xFFFFFF
    }
}

/// `dummy_chunk` specs `"0-4,bedrock"`: heights above the world's bottom.
pub fn dummy_column(specs: &[String], min_y: i32) -> BTreeMap<i32, String> {
    let mut m = BTreeMap::new();
    for spec in specs {
        let lower = spec.to_lowercase();
        let Some((range, block)) = lower.split_once(',') else {
            continue;
        };
        let block = if block.contains(':') {
            block.to_owned()
        } else {
            format!("minecraft:{block}")
        };
        if block == "minecraft:air" || block == "minecraft:void_air" {
            continue;
        }
        let (a, b) = match range.split_once('-') {
            Some((a, b)) => (a.trim().parse::<i32>(), b.trim().parse::<i32>()),
            None => (range.trim().parse::<i32>(), range.trim().parse::<i32>()),
        };
        if let (Ok(a), Ok(b)) = (a, b) {
            for i in a..=b {
                m.insert(min_y + i, block.clone());
            }
        }
    }
    m
}

/// The level read block by block (`Host::level_block_state`), for any dimension; light and biome come from the
/// engine only for the level in place (`Host::light`, `Host::biome`), other levels get plain values.
struct HostWorld<'a> {
    host: &'a dyn Host,
    level: LevelRef,
    in_place: bool,
    dim: String,
    min_y: i32,
    max_y: i32,
    sea: i32,
    cfg: Cfg,
    hint: i32,
    cache: HashMap<[i32; 3], String>,
    tops: HashMap<(i32, i32), i32>,
    section: (i32, i32),
}

fn is_air_state(s: &str) -> bool {
    s.starts_with("minecraft:air")
        || s.starts_with("minecraft:void_air")
        || s.starts_with("minecraft:cave_air")
}

impl HostWorld<'_> {
    fn state(&mut self, x: i32, y: i32, z: i32) -> String {
        if y < self.min_y || y >= self.max_y {
            return "minecraft:air".into();
        }
        if let Some(s) = self.cache.get(&[x, y, z]) {
            return s.clone();
        }
        let s = self
            .host
            .level_block_state(self.level, [x, y, z])
            .unwrap_or_else(|| "minecraft:air".into());
        if self.cache.len() > 40_000 {
            self.cache.clear();
        }
        self.cache.insert([x, y, z], s.clone());
        s
    }
    fn mapped(&self, id: &str) -> (String, bool) {
        let plain = id.strip_prefix("minecraft:").unwrap_or(id);
        match self.cfg.mapped_material(plain) {
            Some(m) if m != plain => (
                if m.contains(':') {
                    m
                } else {
                    format!("minecraft:{m}")
                },
                true,
            ),
            _ => (id.to_owned(), false),
        }
    }
    fn inside_section(&self, x: i32, z: i32) -> bool {
        (x >> 6, z >> 6) == self.section
    }
}

impl WorldView for HostWorld<'_> {
    fn min_y(&self) -> i32 {
        self.min_y
    }
    fn max_y(&self) -> i32 {
        self.max_y
    }
    fn sea_level(&self) -> i32 {
        self.sea
    }
    fn highest_y(&mut self, x: i32, z: i32) -> i32 {
        if let Some(t) = self.tops.get(&(x, z)) {
            return *t;
        }
        // start from the neighbour's top and walk to the surface: up while there is something above, else down
        let mut y = self.hint.clamp(self.min_y, self.max_y - 1);
        if is_air_state(&self.state(x, y, z)) {
            while y > self.min_y && is_air_state(&self.state(x, y, z)) {
                y -= 1;
            }
        } else {
            while y + 1 < self.max_y && !is_air_state(&self.state(x, y + 1, z)) {
                y += 1;
            }
        }
        self.hint = y;
        self.tops.insert((x, z), y);
        y
    }
    fn material(&mut self, x: i32, y: i32, z: i32) -> String {
        let s = self.state(x, y, z);
        let id = s.split('[').next().unwrap_or(&s).to_owned();
        self.mapped(&id).0
    }
    fn state_key(&mut self, x: i32, y: i32, z: i32) -> String {
        let s = self.state(x, y, z);
        let id = s.split('[').next().unwrap_or(&s).to_owned();
        let (m, mapped) = self.mapped(&id);
        if mapped {
            return m;
        }
        match s.find('[') {
            Some(open) => {
                let mut kv: Vec<&str> = s[open + 1..s.len() - 1].split(',').collect();
                kv.sort();
                format!("{id}[{}]", kv.join(","))
            }
            None => s,
        }
    }
    fn properties(&mut self, x: i32, y: i32, z: i32) -> Vec<(String, String)> {
        lod::IdMapping {
            biome: String::new(),
            block: String::new(),
            properties: vec![],
        }
        .with_props_of(self.state_key(x, y, z))
        .properties
    }
    fn biome(&mut self, x: i32, y: i32, z: i32) -> String {
        if self.in_place {
            if let Some(b) = self.host.biome([x, y, z]) {
                return b;
            }
        }
        match self.dim.as_str() {
            "minecraft:the_nether" => "minecraft:nether_wastes",
            "minecraft:the_end" => "minecraft:the_end",
            _ => "minecraft:plains",
        }
        .into()
    }
    fn sky_light(&mut self, x: i32, y: i32, z: i32) -> u8 {
        if self.in_place {
            return self
                .host
                .light([x, y.clamp(self.min_y, self.max_y - 1), z])
                .1;
        }
        let top = self.highest_y(x, z);
        if y > top && self.dim != "minecraft:the_nether" && self.dim != "minecraft:the_end" {
            15
        } else {
            0
        }
    }
    fn block_light(&mut self, x: i32, y: i32, z: i32) -> u8 {
        if self.in_place {
            self.host
                .light([x, y.clamp(self.min_y, self.max_y - 1), z])
                .0
        } else {
            0
        }
    }
    fn is_beacon(&mut self, x: i32, y: i32, z: i32) -> bool {
        if self.material(x, y, z) != "minecraft:beacon" {
            return false;
        }
        // a tier-one base inside this section and a clear (or stained glass) beam
        if y - 1 < self.min_y {
            return false;
        }
        for cx in x - 1..=x + 1 {
            for cz in z - 1..=z + 1 {
                if !self.inside_section(cx, cz) {
                    continue;
                }
                if !matches!(
                    self.material(cx, y - 1, cz).as_str(),
                    "minecraft:iron_block"
                        | "minecraft:gold_block"
                        | "minecraft:diamond_block"
                        | "minecraft:emerald_block"
                        | "minecraft:netherite_block"
                ) {
                    return false;
                }
            }
        }
        for cy in y + 1..self.max_y {
            let m = self.material(x, cy, z);
            match m.as_str() {
                "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
                | "minecraft:glass" => continue,
                other => return other.ends_with("_stained_glass"),
            }
        }
        true
    }
    fn beacon_color(&mut self, x: i32, y: i32, z: i32) -> i32 {
        const DYES: [(&str, i32); 16] = [
            ("white", 0xF9FFFE),
            ("orange", 0xF9801D),
            ("magenta", 0xC74EBD),
            ("light_blue", 0x3AB3DA),
            ("yellow", 0xFED83D),
            ("lime", 0x80C71F),
            ("pink", 0xF38BAA),
            ("gray", 0x474F52),
            ("light_gray", 0x9D9D97),
            ("cyan", 0x169C9C),
            ("purple", 0x8932B8),
            ("blue", 0x3C44AA),
            ("brown", 0x835432),
            ("green", 0x5E7C16),
            ("red", 0xB02E26),
            ("black", 0x1D1D21),
        ];
        let (mut skipped, mut n) = (0, 0);
        let (mut r, mut g, mut b) = (0i32, 0i32, 0i32);
        let mut cy = y;
        while cy + 1 < self.max_y {
            cy += 1;
            let m = self.material(x, cy, z);
            let id = m.strip_prefix("minecraft:").unwrap_or(&m);
            let Some(color) = id
                .strip_suffix("_stained_glass")
                .or_else(|| id.strip_suffix("_stained_glass_pane"))
            else {
                skipped += 1;
                if skipped < 5 {
                    continue;
                }
                break;
            };
            n += 1;
            let Some((_, rgb)) = DYES.iter().find(|(d, _)| *d == color) else {
                continue;
            };
            r += (rgb >> 16) & 0xFF;
            g += (rgb >> 8) & 0xFF;
            b += rgb & 0xFF;
            if n > 1 {
                r /= 2;
                g /= 2;
                b /= 2;
            }
        }
        if n == 0 {
            0xFFFFFF
        } else {
            0xFF00_0000u32 as i32 | (r << 16) | (g << 8) | b
        }
    }
}

fn make_view<'a>(ctx: &'a Ctx, j: &Job) -> Box<dyn WorldView + 'a> {
    let wname = world_name(&j.dim);
    let (cfg, specs) = st(|s| (s.cfg.clone(), s.cfg.list("dummy_chunk")));
    let level = ctx.host.level(&j.dim);
    let (min_y, height) = level
        .and_then(|l| ctx.host.level_height(l))
        .unwrap_or((-64, 384));
    if j.dummy || level.is_none() {
        return Box::new(Dummy {
            column: dummy_column(&specs, min_y),
            min_y,
            max_y: min_y + height,
        });
    }
    let sea = match j.dim.as_str() {
        "minecraft:the_nether" => 32,
        "minecraft:the_end" => 0,
        _ => 63,
    }
    .clamp(min_y, min_y + height);
    let _ = wname;
    Box::new(HostWorld {
        host: &*ctx.host,
        level: level.unwrap(),
        in_place: ctx.host.dimension() == j.dim,
        dim: j.dim.clone(),
        min_y,
        max_y: min_y + height,
        sea,
        cfg,
        hint: sea + 16,
        cache: HashMap::new(),
        tops: HashMap::new(),
        section: (j.sx, j.sz),
    })
}

// ------------------------------------------------------------------------------------------------ touched LODs

fn touch(dim: &str, x: i32, z: i32) {
    let mut g = TOUCHED.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashSet::new)
        .insert((dim.to_owned(), x >> 6, z >> 6));
}

fn update_touched(ctx: &mut Ctx) {
    let set: HashSet<(String, i32, i32)> = TOUCHED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default();
    if set.is_empty() || st(|s| s.paused) {
        return;
    }
    for (dim, sx, sz) in set {
        let wid = world_id(&dim);
        let debug = st(|s| s.cfg.bool(None, "debug"));
        if debug {
            println!(
                "[dhsupport] [DEBUG] Changes detected in {} {sx} {sz}.",
                world_name(&dim)
            );
        }
        db(move |c| {
            if !repo::exists(c, &wid, sx, sz).unwrap_or(false) {
                return;
            }
            if !repo::delete(c, &wid, sx, sz).unwrap_or(false) {
                println!("[dhsupport] Could not delete LOD {sx} {sz}.");
                return;
            }
            push_task(move |ctx| enqueue_job(ctx, dim, wid, sx, sz, None, true, JobKind::Request));
        });
    }
    let _ = ctx;
}

// ------------------------------------------------------------------------------------------------ pregen & bench

fn pregen_tick(ctx: &mut Ctx) {
    let names: Vec<String> = st(|s| s.pregen.keys().cloned().collect());
    for w in names {
        let limit = st(|s| {
            s.cfg
                .int_or(Some(&w), "full_data_request_concurrency_limit", 20)
        })
        .max(1);
        loop {
            let next = st(|s| {
                let p = s.pregen.get_mut(&w)?;
                if !p.running || p.in_flight >= limit {
                    return None;
                }
                if p.done_steps >= p.total {
                    if p.in_flight == 0 {
                        p.running = false;
                        p.stopped_ms = hplug::now_ms();
                    }
                    return None;
                }
                p.done_steps += 1;
                // the spiral of PreGenerator: step 1 on each side twice, then 2, ...
                let dirs = [[0, 1], [1, 0], [0, -1], [-1, 0]];
                p.x += dirs[p.dir][0];
                p.z += dirs[p.dir][1];
                let pos = (p.dim.clone(), p.world_id.clone(), p.x, p.z, p.force);
                p.along += 1;
                if p.along >= p.step {
                    p.along = 0;
                    p.dir = (p.dir + 1) % 4;
                    p.side += 1;
                    if p.side >= 2 {
                        p.side = 0;
                        p.step += 1;
                    }
                }
                Some(pos)
            });
            let Some((dim, wid, x, z, force)) = next else {
                break;
            };
            let key = (dim.clone(), x, z);
            if st(|s| s.queued.contains(&key)) {
                continue;
            }
            st(|s| {
                if let Some(p) = s.pregen.get_mut(&w) {
                    p.in_flight += 1;
                }
            });
            db(move |c| {
                if !force && repo::exists(c, &wid, x, z).unwrap_or(false) {
                    return push_task(move |_| {
                        st(|s| {
                            if let Some(p) = s.pregen.get_mut(&world_name(&dim)) {
                                p.in_flight -= 1;
                            }
                        })
                    });
                }
                push_task(move |ctx| {
                    enqueue_job(ctx, dim, wid, x, z, None, false, JobKind::Pregen)
                });
            });
        }
    }
    // benchmark: keep `concurrency` builds going at the spawn section until `iterations * concurrency` are done
    let todo = st(|s| {
        s.bench
            .as_ref()
            .map(|b| (b.left, b.concurrency, b.in_flight, b.dim.clone()))
    });
    if let Some((left, conc, inflight, dim)) = todo {
        let mut launch = (conc - inflight).min(left).max(0);
        while launch > 0 {
            launch -= 1;
            let (sx, sz) = (0 + (conc - launch) as i32, 0);
            st(|s| {
                if let Some(b) = s.bench.as_mut() {
                    b.left -= 1;
                    b.in_flight += 1;
                }
            });
            let wid = world_id(&dim);
            let now = ctx.tick();
            let chunks: Vec<[i32; 2]> = (0..16).map(|i| [sx * 4 + i / 4, sz * 4 + i % 4]).collect();
            st(|s| {
                s.jobs.push(Job {
                    dim: dim.clone(),
                    world_id: wid,
                    sx,
                    sz,
                    phase: Phase::Build,
                    started: now,
                    chunks,
                    builder: None,
                    waiters: vec![],
                    push_update: false,
                    dummy: false,
                    kind: JobKind::Bench,
                })
            });
        }
        let finished = st(|s| {
            s.bench
                .as_ref()
                .is_some_and(|b| b.left <= 0 && b.in_flight <= 0)
        });
        if finished {
            let b = st(|s| s.bench.take()).unwrap();
            let secs = (hplug::now_ms().saturating_sub(b.started_ms)) as f64 / 1000.0;
            let cps = b.total as f64 / secs.max(0.001) * 16.0;
            if let Some(p) = b.requester {
                ctx.tell(
                    p,
                    format!("§aBenchmark completed! Result: §9{cps:.2}§a CPS."),
                );
            } else {
                ctx.log(format!("Benchmark completed! Result: {cps:.2} CPS."));
            }
        }
    }
}

fn pings_per_second() -> f64 {
    let now = hplug::now_ms();
    st(|s| {
        while s
            .done_ms
            .front()
            .is_some_and(|t| now.saturating_sub(*t) > 30_000)
        {
            s.done_ms.pop_front();
        }
        s.done_ms.len() as f64 / 30.0
    })
}

fn duration_text(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    let mut out = vec![];
    if h > 0 {
        out.push(format!("{h} hours"));
    }
    if m > 0 {
        out.push(format!("{m} minutes"));
    }
    out.push(format!("{s} seconds"));
    out.join(", ")
}

// ------------------------------------------------------------------------------------------------ commands

fn admin(ctx: &Ctx) -> bool {
    match ctx.try_player() {
        None => true,
        Some(p) => ctx.has_perm(p.uuid, &p.name, "distant_horizons.admin"),
    }
}

fn world_arg(ctx: &Ctx, args: &[&str]) -> Result<String, String> {
    match args.first() {
        Some(n) => dim_of_name(ctx, n).ok_or_else(|| "§cUnknown world.".to_owned()),
        None => ctx
            .try_player()
            .and_then(|p| Some(p.dimension.clone()))
            .ok_or_else(|| "§cNo world specified.".to_owned()),
    }
}

fn dhs(ctx: &mut Ctx, args: &Args) -> CmdResult {
    if !admin(ctx) {
        return Err("I'm sorry, but you do not have permission to perform this command.".into());
    }
    let line = args.rest(0);
    let w: Vec<&str> = line.split_whitespace().collect();
    let Some(sub) = w.first().copied() else {
        return Err("Missing sub-command.".into());
    };
    let rest = &w[1..];
    match sub {
        "status" => match rest.first() {
            None => status_server(ctx),
            Some(p) => status_player(ctx, p),
        },
        "reload" => {
            ctx.reply("§eReloading config...");
            load_config(ctx);
            ctx.reply("§aReload complete.");
        }
        "worlds" => {
            ctx.reply("§aWorld list:");
            for d in ctx.host.levels() {
                ctx.reply(format!("§e - §a{} §7({})", world_name(&d), world_id(&d)));
            }
        }
        "worldid" => {
            // extension: map a dimension to the world UUID rows of an existing data.sqlite use
            let [dim, uuid] = rest else {
                return Err("Usage: /dhs worldid <dimension> <uuid>".into());
            };
            if hplug::parse_uuid(uuid).is_none() {
                return Err("Not a UUID.".into());
            }
            let mut ids: BTreeMap<String, String> = st(|s| s.world_ids.clone());
            ids.insert((*dim).to_owned(), (*uuid).to_lowercase());
            let _ = ctx.set("world_ids", json!(ids));
            st(|s| s.world_ids = ids);
            ctx.reply(format!("§aLODs of {dim} now come from world id {uuid}."));
        }
        "pregen" => pregen_cmd(ctx, rest)?,
        "pause" => {
            if st(|s| std::mem::replace(&mut s.paused, true)) {
                return Err("Already paused.".into());
            }
            ctx.reply("§eDHS has been paused.");
        }
        "unpause" => {
            if !st(|s| std::mem::replace(&mut s.paused, false)) {
                return Err("Not paused.".into());
            }
            ctx.reply("§aDHS has been unpaused.");
        }
        "trim" => {
            let dim = world_arg(ctx, rest).map_err(|e| e)?;
            let (cx, cz, radius) = trim_args(ctx, &dim, rest)?;
            ctx.reply(format!("§eTrimming LODs outside view distance of §a{radius}§e blocks in world §a{}§e centered at §a{cx} {cz}§e...", world_name(&dim)));
            let (wid, who, wname) = (world_id(&dim), ctx.player_uuid(), world_name(&dim));
            let (lo_x, lo_z, hi_x, hi_z) = (
                (cx - radius) >> 6,
                (cz - radius) >> 6,
                (cx + radius) >> 6,
                (cz + radius) >> 6,
            );
            db(move |c| {
                let n = repo::trim(c, &wid, lo_x, lo_z, hi_x, hi_z).unwrap_or(0);
                push_task(move |ctx| {
                    let m = format!("§aTrimming of §e{n}§a LODs in §e{wname}§a completed.");
                    match who {
                        Some(u) => {
                            ctx.tell(u, m);
                        }
                        None => ctx.log(m),
                    }
                });
            });
        }
        "bench" => {
            let dim = world_arg(ctx, rest).map_err(|e| e)?;
            let threads = st(|s| s.cfg.int_or(None, "scheduler_threads", 4));
            let iterations: i64 = rest.get(1).and_then(|v| v.parse().ok()).unwrap_or(1000);
            let concurrency: i64 = rest.get(2).and_then(|v| v.parse().ok()).unwrap_or(threads);
            if concurrency > threads {
                return Err(format!(
                    "Concurrency of {concurrency} is more than the {threads} scheduler threads this server is running."
                ));
            }
            ctx.reply(format!("§9Starting benchmark with §a{iterations}§9 iterations times §a{concurrency}§9 threads in world §a{}§9...", world_name(&dim)));
            let who = ctx.player_uuid();
            st(|s| {
                s.bench = Some(Bench {
                    left: iterations * concurrency,
                    concurrency,
                    in_flight: 0,
                    started_ms: hplug::now_ms(),
                    total: iterations * concurrency,
                    requester: who,
                    dim,
                })
            });
        }
        "config" => config_cmd(ctx, rest)?,
        _ => return Err("Unknown sub-command.".into()),
    }
    Ok(())
}

fn trim_args(_ctx: &Ctx, dim: &str, rest: &[&str]) -> Result<(i32, i32, i32), String> {
    let border = st(|s| border_of(&s.cfg, &world_name(dim)));
    let (cx, cz) = if rest.len() >= 3 {
        (
            rest[1].parse::<i32>().map_err(|e| e.to_string())?,
            rest[2].parse::<i32>().map_err(|e| e.to_string())?,
        )
    } else {
        match border {
            Some((x, z, _)) => (x, z),
            None => return Err("No center coordinates specified.".into()),
        }
    };
    let radius = if rest.len() >= 4 {
        rest[3].parse::<i32>().map_err(|e| e.to_string())?
    } else {
        border.map(|b| b.2).ok_or("No radius specified.")?
    };
    Ok((cx, cz, radius))
}

fn status_server(ctx: &mut Ctx) {
    let dim = ctx.try_player().map(|p| p.dimension.clone());
    let (title, cfg_world) = match &dim {
        Some(d) => (format!("world §a{}", world_name(d)), Some(world_name(d))),
        None => ("§aglobal context".to_owned(), None),
    };
    ctx.reply(format!("§9Distant Horizons Support status for {title}§9:"));
    let w = cfg_world.as_deref();
    let (gen_on, rd, rt, rtr, builder, names) = st(|s| {
        (
            s.cfg.bool(w, "distant_generation_enabled"),
            s.cfg.int_or(w, "render_distance", 1024),
            s.cfg.bool(w, "real_time_updates_enabled"),
            s.cfg.int_or(w, "real_time_update_radius", 128),
            s.cfg
                .string(w, "builder_type")
                .unwrap_or_else(|| "FullBuilder".into()),
            s.players.keys().copied().collect::<Vec<_>>(),
        )
    });
    let on = |b: bool| if b { "§aenabled" } else { "§cdisabled" };
    ctx.reply(format!(
        "§9Distant generation is {}§9 (§a{rd}§9).",
        on(gen_on)
    ));
    ctx.reply(format!("§9Real time updates is {}§9 (§a{rtr}§9).", on(rt)));
    ctx.reply(format!("§9Builder type is §a{builder}§9."));
    let online = ctx.online();
    let list: Vec<String> = names
        .iter()
        .filter_map(|u| online.iter().find(|p| p.uuid == *u).map(|p| p.name.clone()))
        .collect();
    let n = list.len();
    ctx.reply(format!(
        "§9There {} §a{n}§9 {} online using Distant Horizons{}",
        if n == 1 { "is" } else { "are" },
        if n == 1 { "player" } else { "players" },
        if n == 0 {
            ".".to_owned()
        } else {
            format!(": §a{}", list.join("§9, §a"))
        }
    ));
    ctx.reply(format!(
        "§9Current generation speed: §a{:.2}§9 CPS",
        pings_per_second() * 16.0
    ));
}

fn status_player(ctx: &mut Ctx, name: &str) {
    let Some(p) = ctx.find_online(name) else {
        return ctx.reply("§cPlayer not found.");
    };
    let Some((c, buf)) = st(|s| s.players.get(&p.uuid).map(|x| (x.cfg.clone(), x.buffer_id)))
    else {
        return ctx.reply(format!(
            "§eThe player §f{}§e is not using Distant Horizons.",
            p.name
        ));
    };
    let on = |b: bool| if b { "§aenabled" } else { "§cdisabled" };
    ctx.reply(format!(
        "§9Distant Horizons Support status for player §a{}§9:",
        p.name
    ));
    ctx.reply(format!(
        "§9Distant generation is {}§9 (§a{}§9).",
        on(c.distant_generation_enabled),
        c.render_distance
    ));
    ctx.reply(format!(
        "§9Real time updates is {}§9 (§a{}§9).",
        on(c.real_time_updates_enabled),
        c.real_time_update_radius
    ));
    ctx.reply(format!("§9Server has sent §a{buf}§9 LODs to them."));
}

fn pregen_cmd(ctx: &mut Ctx, rest: &[&str]) -> Result<(), String> {
    let Some(action) = rest.first().copied() else {
        return Err("Missing action.".into());
    };
    let args = &rest[1..];
    let dim = world_arg(ctx, args)?;
    let w = world_name(&dim);
    match action {
        "start" => {
            let border = st(|s| border_of(&s.cfg, &w));
            let (cx, cz) = if args.len() >= 3 {
                (
                    args[1].parse::<i32>().map_err(|e| e.to_string())?,
                    args[2].parse::<i32>().map_err(|e| e.to_string())?,
                )
            } else {
                border
                    .map(|b| (b.0, b.1))
                    .ok_or("No center coordinates specified.")?
            };
            let radius = if args.len() >= 4 {
                args[3].parse::<i32>().map_err(|e| e.to_string())? * 16
            } else {
                border.map(|b| b.2).ok_or("No radius specified.")?
            };
            let force = args.get(4) == Some(&"force");
            ctx.reply(format!("§eGenerating LODs for view distance of §a{}§e chunks in world §a{w}§e starting at center §a{cx} {cz}§e...", radius >> 4));
            if force {
                ctx.reply("§eAll existing LODs in this area will be re-generated.");
            }
            if st(|s| s.pregen.get(&w).is_some_and(|p| p.running)) {
                ctx.reply(format!("§eCannot run multiple pre-generators in the same world. Stopping current task for {w}..."));
            }
            let (scx, scz) = (cx >> 6, cz >> 6);
            let total = ((radius >> 4) as f64 / 2.0).powi(2) as i64;
            let wid = world_id(&dim);
            st(|s| {
                s.pregen.insert(
                    w,
                    Pregen {
                        dim,
                        world_id: wid,
                        cx: scx,
                        cz: scz,
                        x: scx,
                        z: scz,
                        dir: 0,
                        step: 1,
                        side: 0,
                        along: 0,
                        total,
                        done_steps: 0,
                        in_flight: 0,
                        force,
                        running: true,
                        started_ms: hplug::now_ms(),
                        stopped_ms: 0,
                    },
                )
            });
        }
        "stop" => {
            if !st(|s| s.pregen.get(&w).is_some_and(|p| p.running)) {
                return Err(format!("No pre-generator running in world {w}."));
            }
            ctx.reply(format!("§eStopping pre-generation in world §a{w}§e..."));
            st(|s| {
                s.pregen.remove(&w);
            });
        }
        "status" => {
            let Some((done, total, running, elapsed)) = st(|s| {
                s.pregen.get(&w).map(|p| {
                    (
                        (p.done_steps - p.in_flight).max(0),
                        p.total,
                        p.running,
                        ((if p.stopped_ms > 0 {
                            p.stopped_ms
                        } else {
                            hplug::now_ms()
                        }) - p.started_ms)
                            / 1000,
                    )
                })
            }) else {
                return Err(format!("No pre-generator running in world {w}."));
            };
            let progress = done as f32 / total.max(1) as f32;
            let momentary = pings_per_second();
            ctx.reply(format!("§aGeneration progress: §e{:.2}%", progress * 100.0));
            ctx.reply(format!(
                "§aProcessed LODs: §e{done}§a / §e{total}§a (§e{:.2}§a CPS)",
                done as f64 / elapsed.max(1) as f64 * 16.0
            ));
            ctx.reply(format!("§aTime elapsed: §e{}", duration_text(elapsed)));
            if running {
                let remaining = if momentary > 0.0 {
                    ((total - done) as f64 / momentary) as u64
                } else {
                    0
                };
                ctx.reply(format!("§aTime remaining: §e{}", duration_text(remaining)));
            } else {
                ctx.reply("§aGeneration is complete.");
            }
        }
        _ => return Err("Unknown action.".into()),
    }
    Ok(())
}

fn config_cmd(ctx: &mut Ctx, rest: &[&str]) -> Result<(), String> {
    let Some(action) = rest.first().copied() else {
        return Err("Missing action.".into());
    };
    let Some(key) = rest.get(1).copied() else {
        return Err("Missing key.".into());
    };
    match action {
        "set" => {
            let v = rest.get(2).ok_or("Missing value.")?;
            st(|s| s.cfg.set(key, v));
            ctx.reply(format!("§aSet §9{key}§a to §9{v}§a."));
        }
        "get" => {
            let v = st(|s| s.cfg.raw(None, key));
            ctx.reply(format!(
                "§aValue of §9{key}§a is §9{}§a.",
                v.map(|v| v
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string()))
                    .unwrap_or_else(|| "null".into())
            ));
        }
        "unset" => {
            st(|s| s.cfg.unset(key));
            ctx.reply(format!("§aUnset §9{key}§a."));
        }
        _ => return Err("Unknown action.".into()),
    }
    Ok(())
}

fn dh_help(ctx: &mut Ctx, _args: &Args) -> CmdResult {
    if !admin(ctx) {
        return Err("I'm sorry, but you do not have permission to perform this command.".into());
    }
    if st(|s| s.cfg.bool(None, "enable_dh_command_help_text")) {
        ctx.reply("§cYou have issued a §e/dh§c command which is meant for the Distant Horizons §emod§c, but you are using the §eplugin§c. Please make sure you are reading the correct documentation.");
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ setup & tick

fn load_config(ctx: &mut Ctx) {
    let mut pairs: BTreeMap<String, Value> = BTreeMap::new();
    if let Some(obj) = ctx.get("config").and_then(|v| v.as_object().cloned()) {
        pairs = obj.into_iter().collect();
    } else if let Some(dir) = ctx.server_dir() {
        let p = dir.join("plugins").join("DHSupport").join("config.yml");
        if let Ok(text) = std::fs::read_to_string(&p) {
            match cfg::yaml_pairs(&text) {
                Ok(m) => {
                    pairs = m;
                    let _ = ctx.set(
                        "config",
                        hplug::json::to_value(&pairs).unwrap_or(Value::Null),
                    );
                }
                Err(e) => ctx.log(format!("could not read {}: {e}", p.display())),
            }
        }
    }
    let ids: BTreeMap<String, String> = ctx
        .get("world_ids")
        .and_then(|v| v.as_object().cloned())
        .map(|o| {
            o.into_iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    let cfg = Cfg::from_pairs(pairs);
    let path = db_path(ctx, &cfg);
    if cfg.bool(None, "generate_new_chunks") && cfg.bool(None, "generate_new_chunks_warning") {
        ctx.log("Chunk generation is enabled. New chunks will be generated as needed to complete LOD generation. This could significantly increase the size of your world.");
    }
    st(|s| {
        s.cfg = cfg;
        s.world_ids = ids;
    });
    let _ = db_sender(&path);
    ctx.log(format!("database: {}", path.display()));
}

fn start(ctx: &mut Ctx) {
    load_config(ctx);
    let sub = hplug::audit::subscribe(|e| {
        if matches!(e.mutation, hplug::audit::Mutation::Block { .. }) {
            touch(&e.dimension, e.pos[0], e.pos[2]);
        }
    });
    st(|s| s.audit = Some(sub));
}

fn tick(ctx: &mut Ctx) {
    if !st(|s| std::mem::replace(&mut s.loaded, true)) {
        start(ctx);
    }
    let tasks: Vec<Task> = st(|s| std::mem::take(&mut s.tasks));
    for t in tasks {
        t(ctx);
    }
    run_jobs(ctx);
    pregen_tick(ctx);
    let interval = st(|s| s.cfg.int_or(None, "lod_refresh_interval", 15)).max(1) as u64 * 20;
    if ctx.tick() % interval == 0 {
        update_touched(ctx);
    }
    flush_outbox(ctx);
}

pub fn plugin() -> Plugin {
    Plugin::new("dhsupport")
        .command("dhs [args:text]", 0, dhs)
        .command("dh [args:text]", 0, dh_help)
        .on_plugin_message(on_message)
        .every(1, tick)
        .on_chunk_load(|_ctx, dim, chunk, new| {
            if new {
                touch(dim, chunk[0] * 16, chunk[1] * 16);
            }
        })
        .on_join(|ctx| {
            let Some(u) = ctx.player_uuid() else { return };
            let _ = ctx.run_later(200, move |c| {
                if st(|s| s.players.contains_key(&u)) {
                    return;
                }
                for line in st(|s| s.cfg.list("ad_message")) {
                    c.tell(u, line);
                }
            });
        })
        .on_quit(|ctx| {
            if let Some(u) = ctx.player_uuid() {
                st(|s| s.players.remove(&u));
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_names_keys_and_ids() {
        assert_eq!(world_name("minecraft:overworld"), "world");
        assert_eq!(world_name("minecraft:the_nether"), "world_nether");
        assert_eq!(world_name("worlds:Creative Plots"), "Creative Plots");
        assert_eq!(level_key_of("Creative Plots!"), "CreativePlots");
        assert_eq!(level_key_of("world_the_end"), "world_the_end");
        let a = derived_world_id("minecraft:overworld");
        assert_eq!(a, derived_world_id("minecraft:overworld"));
        assert_ne!(a, derived_world_id("minecraft:the_nether"));
        assert!(hplug::parse_uuid(&a).is_some(), "{a}");
    }

    #[test]
    fn dummy_columns_follow_the_spec() {
        let col = dummy_column(
            &[
                "0-4,bedrock".into(),
                "5-79,STONE".into(),
                "80-126,water".into(),
                "127,minecraft:air".into(),
                "bad".into(),
            ],
            -64,
        );
        assert_eq!(col.get(&-64).map(String::as_str), Some("minecraft:bedrock"));
        assert_eq!(col.get(&-60).map(String::as_str), Some("minecraft:bedrock"));
        assert_eq!(col.get(&-59).map(String::as_str), Some("minecraft:stone"));
        assert_eq!(col.get(&15).map(String::as_str), Some("minecraft:stone"));
        assert_eq!(col.get(&16).map(String::as_str), Some("minecraft:water"));
        assert!(!col.values().any(|v| v == "minecraft:air"));
        assert_eq!(col.len(), 5 + 75 + 47);
    }

    #[test]
    fn durations_read_like_the_java_helper() {
        assert_eq!(duration_text(5), "5 seconds");
        assert_eq!(duration_text(3725), "1 hours, 2 minutes, 5 seconds");
    }

    #[test]
    fn builder_options_follow_the_config() {
        let c =
            Cfg::from_pairs(cfg::yaml_pairs(include_str!("../fixture/live-config.yml")).unwrap());
        assert_eq!(options_for(&c, "world").0, BuilderKind::FastOverworld);
        assert_eq!(options_for(&c, "world_nether").0, BuilderKind::Full);
        assert!(options_for(&c, "world").1.fast_underfill);
        assert!(options_for(&c, "world").1.include_non_colliding_top);
    }

    #[test]
    fn borders_come_from_the_config() {
        let mut c = Cfg::default();
        assert_eq!(border_of(&c, "world"), None);
        c.set("worlds.world.border_center_x", "10");
        c.set("worlds.world.border_center_z", "-5");
        c.set("worlds.world.border_radius", "5000");
        assert_eq!(border_of(&c, "world"), Some((10, -5, 5000)));
        let l = limits(&c, "minecraft:overworld");
        assert_eq!(
            (l.render_distance, l.concurrency, l.border),
            (1024, 20, Some((10, -5, 5000)))
        );
    }
}
