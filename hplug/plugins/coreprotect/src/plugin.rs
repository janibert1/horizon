use crate::{
    config::Config,
    data::*,
    params::{self, Filter},
    worker::{Answer, Request, Worker},
};
use hplug::{Action as PlayerAction, Ctx, Plugin, audit};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, RwLock, atomic::Ordering},
};

type SendHandle = (
    std::sync::mpsc::SyncSender<Request>,
    Arc<crate::worker::Counters>,
);
#[derive(Clone)]
struct Location {
    name: String,
    world: String,
    pos: [i32; 3],
}
struct Operation {
    id: i64,
    owner: String,
    steps: VecDeque<(usize, Step)>,
    applied: usize,
    skipped: usize,
    blocked: HashSet<(String, [i32; 3])>,
}
#[derive(Default)]
struct State {
    worker: Option<Worker>,
    inspect: HashSet<u128>,
    filters: HashMap<String, Filter>,
    pages: HashMap<String, Vec<Record>>,
    operations: VecDeque<Operation>,
    pending: HashSet<String>,
    config_path: PathBuf,
    last_inspect: HashMap<u128, u64>,
}
struct Runtime {
    state: Mutex<State>,
    send: OnceLock<SendHandle>,
    config: RwLock<Config>,
    players: RwLock<HashMap<u128, Location>>,
    subscription: Mutex<Option<audit::Subscription>>,
    stopping: std::sync::atomic::AtomicBool,
}
impl Runtime {
    fn new() -> Arc<Self> {
        let this = Arc::new(Self {
            state: Mutex::new(State::default()),
            send: OnceLock::new(),
            config: RwLock::new(Config::default()),
            players: RwLock::new(HashMap::new()),
            subscription: Mutex::new(None),
            stopping: std::sync::atomic::AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&this);
        *this.subscription.lock().unwrap() = Some(audit::subscribe(move |e| {
            if let Some(r) = weak.upgrade() {
                r.observe(e);
            }
        }));
        this
    }
    fn start(&self, ctx: &Ctx) -> Result<(), String> {
        if self.send.get().is_some() {
            return Ok(());
        }
        let mut state = self.state.lock().unwrap();
        if state.worker.is_some() {
            return Ok(());
        }
        let root = ctx.server_dir().ok_or("server directory unavailable")?;
        let config_path = root.join("plugins/CoreProtect/config.yml");
        let config = Config::load(&config_path)?;
        let db = root.join(config.string("horizon-database", "plugins/CoreProtect/database.db"));
        let history = config.string("horizon-history", "");
        let history = (!history.is_empty()).then(|| root.join(history));
        let worker = Worker::start(db, history, config.clone());
        self.send
            .set((worker.sender.clone(), worker.counters.clone()))
            .map_err(|_| "already started")?;
        *self.config.write().unwrap() = config;
        state.worker = Some(worker);
        state.config_path = config_path;
        Ok(())
    }
    fn queue(&self, r: Request) -> Result<(), String> {
        let (sender, counters) = self.send.get().ok_or("CoreProtect initializing")?;
        if let Err(error) = crate::worker::enqueue(sender, counters, r) {
            let n = counters.rejected.load(Ordering::Relaxed);
            if n == 1 || n.is_power_of_two() {
                eprintln!("[CoreProtect] rejected {n} requests: {error}");
            }
            return Err(error);
        }
        Ok(())
    }
    fn location(&self, ctx: &Ctx) -> Option<Location> {
        ctx.try_player()
            .map(|p| Location {
                name: p.name.clone(),
                world: p.dimension.clone(),
                pos: p.position.map(|v| v.floor() as i32),
            })
            .or_else(|| {
                ctx.player_uuid()
                    .and_then(|u| self.players.read().unwrap().get(&u).cloned())
            })
    }
    fn log(&self, ctx: &Ctx, change: Change, key: &str) {
        if self.stopping.load(Ordering::Acquire) {
            return;
        }
        if self.start(ctx).is_err() {
            return;
        }
        let Some(loc) = self.location(ctx) else {
            return;
        };
        if !self.config.read().unwrap().enabled(&loc.world, key) {
            return;
        }
        let _ = self.queue(Request::Log(Entry {
            time: now(),
            actor: Actor {
                name: loc.name,
                uuid: ctx.player_uuid().map(hplug::uuid_dashed),
            },
            world: loc.world,
            pos: loc.pos,
            change,
        }));
    }
    fn observe(&self, event: &audit::Event) {
        if self.stopping.load(Ordering::Acquire) {
            return;
        }
        let c = self.config.read().unwrap();
        let change = match &event.mutation {
            audit::Mutation::Block { before, after } => {
                let (old, new) = (
                    before.state.split('[').next().unwrap_or(""),
                    after.state.split('[').next().unwrap_or(""),
                );
                let key = match event.actor.cause.as_str() {
                    "explosion" => "explosions",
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
                        if event.actor.uuid.is_some() {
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
                if !c.enabled(&event.dimension, key) {
                    return;
                }
                Change::Block {
                    before: Block {
                        state: before.state.clone(),
                        nbt: before.nbt.clone(),
                    },
                    after: Block {
                        state: after.state.clone(),
                        nbt: after.nbt.clone(),
                    },
                }
            }
            audit::Mutation::Container {
                slot,
                before,
                after,
            } => {
                if !c.enabled(
                    &event.dimension,
                    if event.actor.cause == "hopper" {
                        "hopper-transactions"
                    } else {
                        "item-transactions"
                    },
                ) {
                    return;
                }
                Change::Container {
                    slot: *slot,
                    before: before.clone(),
                    after: after.clone(),
                }
            }
            audit::Mutation::EntityKilled { kind, uuid, nbt } => {
                if !c.enabled(&event.dimension, "entity-kills") {
                    return;
                }
                Change::Entity {
                    placed: false,
                    kind: kind.clone(),
                    uuid: uuid.clone(),
                    nbt: nbt.clone(),
                }
            }
            audit::Mutation::EntityPlaced { kind, uuid, nbt } => {
                if !c.enabled(&event.dimension, "block-place") {
                    return;
                }
                Change::Entity {
                    placed: true,
                    kind: kind.clone(),
                    uuid: uuid.clone(),
                    nbt: nbt.clone(),
                }
            }
            audit::Mutation::Chat(text) => {
                if !c.enabled(&event.dimension, "player-messages") {
                    return;
                }
                Change::Chat(text.clone())
            }
            audit::Mutation::Command(line) => {
                if !c.enabled(&event.dimension, "player-commands") {
                    return;
                }
                let cmd = line
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let safe = if matches!(
                    cmd.rsplit(':').next().unwrap_or(&cmd),
                    "login"
                        | "register"
                        | "changepassword"
                        | "l"
                        | "reg"
                        | "changepass"
                        | "cp"
                        | "authme"
                        | "horizonsauth"
                ) {
                    format!("{cmd} [redacted]")
                } else {
                    line.clone()
                };
                Change::Command(safe)
            }
            audit::Mutation::Item {
                picked_up,
                stack,
                amount,
            } => {
                if !c.enabled(
                    &event.dimension,
                    if *picked_up {
                        "item-pickups"
                    } else {
                        "item-drops"
                    },
                ) {
                    return;
                }
                Change::Item {
                    added: *picked_up,
                    stack: stack.clone(),
                    amount: *amount,
                }
            }
            audit::Mutation::SignChanged { front, lines } => {
                if !c.enabled(&event.dimension, "sign-text") {
                    return;
                }
                Change::Sign {
                    front: *front,
                    lines: lines.clone(),
                }
            }
        };
        let name = if event.actor.name.is_empty() {
            event
                .actor
                .uuid
                .and_then(|u| self.players.read().unwrap().get(&u).map(|p| p.name.clone()))
                .unwrap_or_else(|| "#environment".into())
        } else {
            event.actor.name.clone()
        };
        drop(c);
        let _ = self.queue(Request::Log(Entry {
            time: now(),
            actor: Actor {
                name,
                uuid: event.actor.uuid.map(hplug::uuid_dashed),
            },
            world: event.dimension.clone(),
            pos: event.pos,
            change,
        }));
    }
    fn inspect(&self, ctx: &mut Ctx, pos: [i32; 3]) -> bool {
        let Some(uuid) = ctx.player_uuid() else {
            return false;
        };
        let mut state = self.state.lock().unwrap();
        if !state.inspect.contains(&uuid) {
            return false;
        }
        if !permission(ctx, "coreprotect.inspect", false) {
            state.inspect.remove(&uuid);
            return false;
        }
        if state.last_inspect.get(&uuid) == Some(&ctx.tick()) {
            return true;
        }
        state.last_inspect.insert(uuid, ctx.tick());
        let Some(loc) = self.location(ctx) else {
            return true;
        };
        let mut filter = Filter::new(now(), Some(&loc.world), Some(pos));
        filter.radius = Some([0, 0, 0]);
        filter.actions = vec![
            params::action("block").unwrap(),
            params::action("container").unwrap(),
            params::action("sign").unwrap(),
        ];
        state.filters.insert(owner(ctx), filter.clone());
        drop(state);
        let _ = self.queue(Request::Lookup {
            owner: owner(ctx),
            filter,
            page: 1,
        });
        true
    }
    fn tick(&self, ctx: &mut Ctx) {
        if let Err(e) = self.start(ctx) {
            if ctx.tick() % 200 == 0 {
                ctx.log(e);
            }
            return;
        }
        if ctx.tick() % 20 == 0 {
            let mut players = self.players.write().unwrap();
            for p in ctx.online() {
                players.insert(
                    p.uuid,
                    Location {
                        name: p.name,
                        world: p.dimension,
                        pos: p.position.map(|v| v.floor() as i32),
                    },
                );
            }
        }
        let mut state = self.state.lock().unwrap();
        let replies = state
            .worker
            .as_ref()
            .map(|w| w.replies.try_iter().take(16).collect::<Vec<_>>())
            .unwrap_or_default();
        for reply in replies {
            if let Some((_, c)) = self.send.get() {
                let _ = c
                    .queries
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                        Some(v.saturating_sub(1))
                    });
            }
            match reply.answer {
                Err(e) => {
                    state.pending.remove(&reply.owner);
                    tell(ctx, &reply.owner, &message("error", &[("error", e)]));
                }
                Ok(Answer::Lookup { rows, page, more }) => {
                    tell(
                        ctx,
                        &reply.owner,
                        &message(
                            "lookup_header",
                            &[("page", page.to_string()), ("more", more.to_string())],
                        ),
                    );
                    if rows.is_empty() {
                        tell(ctx, &reply.owner, &message("no_results", &[]));
                    }
                    for (i, r) in rows.iter().enumerate() {
                        let detail = if r.material.is_empty() {
                            r.detail.clone()
                        } else if r.detail.is_empty() {
                            r.material.clone()
                        } else {
                            format!("{} {}", r.material, r.detail)
                        };
                        tell(
                            ctx,
                            &reply.owner,
                            &format!(
                                "{}. {} {} {} {} @ {},{},{} {}{}",
                                (page - 1) * 7 + i + 1,
                                r.time,
                                r.actor,
                                action_name(r),
                                detail,
                                r.pos[0],
                                r.pos[1],
                                r.pos[2],
                                r.world,
                                if r.rolled_back & 1 != 0 {
                                    " [rolled back]"
                                } else {
                                    ""
                                }
                            ),
                        );
                    }
                    state.pages.insert(reply.owner, rows);
                }
                Ok(Answer::Plan { operation, steps }) => {
                    tell(
                        ctx,
                        &reply.owner,
                        &message("operation_start", &[("count", steps.len().to_string())]),
                    );
                    state.operations.push_back(Operation {
                        id: operation,
                        owner: reply.owner,
                        steps: steps.into_iter().enumerate().collect(),
                        applied: 0,
                        skipped: 0,
                        blocked: HashSet::new(),
                    });
                }
                Ok(Answer::Undo(applied)) => {
                    let steps = applied
                        .into_iter()
                        .enumerate()
                        .map(|(i, a)| {
                            let mut step = a.step;
                            step.reverse = !step.reverse;
                            step.record.change = Some(a.after);
                            (i, step)
                        })
                        .collect();
                    state.operations.push_back(Operation {
                        id: 0,
                        owner: reply.owner,
                        steps,
                        applied: 0,
                        skipped: 0,
                        blocked: HashSet::new(),
                    });
                }
                Ok(Answer::Purged(n)) => {
                    state.pending.remove(&reply.owner);
                    tell(
                        ctx,
                        &reply.owner,
                        &message("purged", &[("count", n.to_string())]),
                    );
                }
                Ok(Answer::Message(m)) => {
                    state.pending.remove(&reply.owner);
                    tell(ctx, &reply.owner, &m);
                }
            }
        }
        let started = std::time::Instant::now();
        let _suppress = audit::suppress();
        if let Some(mut op) = state.operations.pop_front() {
            for _ in 0..64 {
                if started.elapsed().as_millis() >= 5 {
                    break;
                }
                let Some((seq, step)) = op.steps.pop_front() else {
                    break;
                };
                let key = (step.record.world.clone(), step.record.pos);
                if op.blocked.contains(&key) {
                    op.skipped += 1;
                    continue;
                }
                match apply(ctx, &step) {
                    Ok(Some(applied)) => {
                        op.applied += 1;
                        if op.id > 0 {
                            if let Err(e) = self.queue(Request::Applied {
                                operation: op.id,
                                sequence: seq,
                                applied: Box::new(applied),
                            }) {
                                tell(ctx, &op.owner, &message("error", &[("error", e)]));
                            }
                        }
                    }
                    Ok(None) => {
                        op.skipped += 1;
                        op.blocked.insert(key);
                    }
                    Err(e) => {
                        op.skipped += 1;
                        op.blocked.insert(key);
                        if op.skipped <= 3 {
                            tell(ctx, &op.owner, &message("error", &[("error", e)]));
                        }
                    }
                }
            }
            if op.steps.is_empty() {
                if op.id > 0 {
                    let _ = self.queue(Request::Finish(op.id));
                }
                state.pending.remove(&op.owner);
                tell(
                    ctx,
                    &op.owner,
                    &message(
                        "operation_done",
                        &[
                            ("applied", op.applied.to_string()),
                            ("skipped", op.skipped.to_string()),
                        ],
                    ),
                );
            } else {
                state.operations.push_front(op);
            }
        }
    }
}
fn owner(ctx: &Ctx) -> String {
    ctx.player_uuid()
        .map(|u| format!("{u:032x}"))
        .unwrap_or_else(|| "CONSOLE".into())
}
fn tell(ctx: &mut Ctx, owner: &str, text: &str) {
    if let Some(uuid) = hplug::parse_uuid(owner) {
        ctx.tell(uuid, text);
    } else {
        ctx.log(text);
    }
}
fn permission(ctx: &Ctx, node: &str, default: bool) -> bool {
    if ctx.player_uuid().is_none() {
        return true;
    }
    let Some(p) = ctx.try_player() else {
        return false;
    };
    let permissions = hplug::read_permissions(ctx.host);
    let env = hplug::perm_env_for(ctx.host, &permissions, p.uuid);
    let direct = hplug::with_perm_env(env, || {
        hplug::perm_verdict(&permissions, p.uuid, &p.name, node)
    });
    match direct {
        Some(v) => v,
        None => {
            if node.starts_with("coreprotect.lookup.")
                && ctx.has_perm(p.uuid, &p.name, "coreprotect.lookup")
            {
                return true;
            }
            ctx.op_level() >= 2 || default
        }
    }
}
fn require(ctx: &Ctx, node: &str) -> Result<(), String> {
    if permission(ctx, node, false) {
        Ok(())
    } else {
        Err(message("no_permission", &[]))
    }
}
fn command(r: &Runtime, ctx: &mut Ctx, args: &hplug::Args, label: &str) -> Result<(), String> {
    if !permission(ctx, &format!("coreprotect.{label}"), label == "co") {
        return Err(message("no_permission", &[]));
    }
    r.start(ctx)?;
    let sub = args
        .get(0)
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "help".into());
    let action = match sub.as_str() {
        "l" | "lookup" | "page" => "lookup",
        "i" | "inspect" | "inspector" => "inspect",
        "rb" | "ro" | "rollback" => "rollback",
        "rs" | "re" | "restore" => "restore",
        "near" => "lookup.near",
        "tp" => "teleport",
        "stats" | "version" => "status",
        other => other,
    };
    if !matches!(action, "lookup" | "lookup.near" | "undo") {
        require(ctx, &format!("coreprotect.{action}"))?;
    } else if action != "undo" {
        require(ctx, "coreprotect.lookup")?;
    }
    let me = owner(ctx);
    match action {
        "help" => {
            ctx.reply(message("help", &[]));
        }
        "inspect" => {
            let u = ctx.player_uuid().ok_or("inspector requires a player")?;
            let mut s = r.state.lock().unwrap();
            let on = if s.inspect.remove(&u) {
                false
            } else {
                s.inspect.insert(u);
                true
            };
            ctx.reply(message(if on { "inspect_on" } else { "inspect_off" }, &[]));
        }
        "status" | "consumer" => {
            let (_, c) = r.send.get().ok_or("initializing")?;
            if action == "consumer" {
                if ctx.is_player() {
                    return Err("consumer commands are console-only".into());
                }
                match args.get(1).map(String::as_str) {
                    Some("pause" | "disable" | "stop") => c.paused.store(true, Ordering::Release),
                    Some("resume" | "start" | "enable") => c.paused.store(false, Ordering::Release),
                    Some("flush") | None | Some("status") => {}
                    _ => return Err("consumer: status|pause|resume|flush".into()),
                }
            }
            ctx.reply(message(
                "status",
                &[
                    ("queued", c.queued.load(Ordering::Relaxed).to_string()),
                    ("written", c.written.load(Ordering::Relaxed).to_string()),
                    ("rejected", c.rejected.load(Ordering::Relaxed).to_string()),
                    ("failed", c.failed.load(Ordering::Relaxed).to_string()),
                    ("ready", c.ready.load(Ordering::Acquire).to_string()),
                    ("paused", c.paused.load(Ordering::Acquire).to_string()),
                ],
            ));
            for (kind, m) in ["plain", "block_entity"]
                .into_iter()
                .zip(audit::snapshot_metrics())
            {
                let mean = if m.samples == 0 {
                    0.0
                } else {
                    m.total_ns as f64 / m.samples as f64 / 1000.0
                };
                let report = message(
                    "snapshot_cost",
                    &[
                        ("kind", kind.into()),
                        ("samples", m.samples.to_string()),
                        ("mean_us", format!("{mean:.3}")),
                        ("max_us", format!("{:.3}", m.max_ns as f64 / 1000.0)),
                    ],
                );
                ctx.log(report.clone());
                ctx.reply(report);
            }
        }
        "reload" => {
            let path = r.state.lock().unwrap().config_path.clone();
            let config = Config::load(&path)?;
            let current = r.config.read().unwrap();
            for (key, default) in [
                ("table-prefix", "co_"),
                ("horizon-database", "plugins/CoreProtect/database.db"),
                ("horizon-history", ""),
            ] {
                if config.string(key, default) != current.string(key, default) {
                    return Err(
                        "database prefix/path/history changes require a server restart".into(),
                    );
                }
            }
            drop(current);
            r.queue(Request::Reload(config.clone()))?;
            *r.config.write().unwrap() = config;
            ctx.reply(message("reloaded", &[]));
        }
        "undo" => {
            require(ctx, "coreprotect.restore")?;
            let mut s = r.state.lock().unwrap();
            if s.pending.len() >= 4 || !s.pending.insert(me.clone()) {
                return Err(message("busy", &[]));
            }
            drop(s);
            if let Err(error) = r.queue(Request::Undo { owner: me.clone() }) {
                r.state.lock().unwrap().pending.remove(&me);
                return Err(error);
            }
            ctx.reply(message("queued", &[]));
        }
        "lookup" | "lookup.near" | "rollback" | "restore" | "purge" => {
            let mutation = matches!(action, "rollback" | "restore" | "purge");
            let config = r.config.read().unwrap().clone();
            let loc = r.location(ctx);
            let mut words = args.0.iter().skip(1).cloned().collect::<Vec<_>>();
            if action == "lookup.near" {
                require(ctx, "coreprotect.lookup.near")?;
                let rad = if words
                    .first()
                    .is_some_and(|s| !s.contains(':') && !s.starts_with('#'))
                {
                    words.remove(0)
                } else {
                    "5x5".into()
                };
                if !words
                    .iter()
                    .any(|s| s.starts_with("r:") || s.starts_with("radius:"))
                {
                    words.push(format!("r:{rad}"));
                }
            }
            if action == "purge"
                && !words
                    .iter()
                    .any(|s| s.starts_with("r:") || s.starts_with("radius:"))
            {
                words.push("r:#global".into());
            }
            let pagination = action == "lookup"
                && words.len() == 1
                && (words[0].parse::<usize>().is_ok() || words[0].starts_with("page:"));
            let mut filter = if pagination {
                let page = words[0]
                    .trim_start_matches("page:")
                    .parse::<usize>()
                    .map_err(|_| "invalid page")?;
                if page == 0 || page > 100000 {
                    return Err("invalid page".into());
                }
                let mut f = r
                    .state
                    .lock()
                    .unwrap()
                    .filters
                    .get(&me)
                    .cloned()
                    .ok_or("no previous lookup")?;
                f.page = page;
                f
            } else {
                Filter::parse(
                    &words,
                    now(),
                    loc.as_ref().map(|l| l.world.as_str()),
                    loc.as_ref().map(|l| l.pos),
                    &config,
                    mutation,
                )?
            };
            if filter.selection {
                let uuid = ctx
                    .player_uuid()
                    .ok_or("WorldEdit selection requires a player")?;
                let (world, lo, hi) =
                    hplug::audit::selection(uuid).ok_or("WorldEdit selection is not available")?;
                filter.world = Some(world_alias(&world).into());
                filter.bounds = Some((lo, hi));
            }
            if action == "purge" {
                // Purge t:30d removes records OLDER than 30 days.
                filter.until = filter.since;
                filter.since = 0;
                filter.actions = [
                    "block",
                    "kill",
                    "click",
                    "container",
                    "item",
                    "chat",
                    "command",
                    "session",
                    "sign",
                    "username",
                ]
                .iter()
                .map(|a| params::action(a).unwrap())
                .collect();
            }
            if !mutation {
                for a in &filter.actions {
                    require(ctx, &format!("coreprotect.lookup.{}", a.permission))?;
                }
            }
            let mut s = r.state.lock().unwrap();
            if mutation && (s.pending.len() >= 4 || !s.pending.insert(me.clone())) {
                return Err(message("busy", &[]));
            }
            if !mutation {
                s.filters.insert(me.clone(), filter.clone());
            }
            drop(s);
            let request = match action {
                "rollback" | "restore" => Request::Plan {
                    owner: me.clone(),
                    filter,
                    restore: action == "restore",
                },
                "purge" => Request::Purge {
                    owner: me.clone(),
                    filter,
                },
                _ => Request::Lookup {
                    owner: me.clone(),
                    page: filter.page,
                    filter,
                },
            };
            if let Err(e) = r.queue(request) {
                r.state.lock().unwrap().pending.remove(&me);
                return Err(e);
            }
            ctx.reply(message("queued", &[]));
        }
        "tp" | "teleport" => {
            require(ctx, "coreprotect.teleport")?;
            let n = args.int(1)?;
            if n < 1 {
                return Err("invalid result index".into());
            }
            let s = r.state.lock().unwrap();
            let row = s
                .pages
                .get(&me)
                .and_then(|p| p.get((n as usize - 1) % 7))
                .ok_or("no such lookup result")?
                .clone();
            drop(s);
            let name = ctx
                .try_player()
                .ok_or("teleport requires a player")?
                .name
                .clone();
            let [x, y, z] = row.pos;
            ctx.teleport_to(
                &name,
                dimension(&row.world),
                [f64::from(x) + 0.5, f64::from(y) + 1.0, f64::from(z) + 0.5],
                None,
            );
        }
        _ => return Err(message("help", &[])),
    }
    Ok(())
}
fn action_name(r: &Record) -> &str {
    match (r.table.as_str(), r.action) {
        ("block", 0) => "-block",
        ("block", 1) => "+block",
        ("block", 2) => "click",
        ("block", 3) => "kill",
        ("container", 0) => "-container",
        ("container", 1) => "+container",
        ("item", 2) => "drop",
        ("item", 3) => "pickup",
        ("session", 0) => "logout",
        ("session", 1) => "login",
        (s, _) => s,
    }
}
fn message(key: &str, args: &[(&str, String)]) -> String {
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../messages.json")).unwrap_or_default();
    let mut text = v[key].as_str().unwrap_or(key).to_owned();
    for (k, value) in args {
        text = text.replace(&format!("{{{k}}}"), value);
    }
    text
}
fn apply(ctx: &mut Ctx, step: &Step) -> Result<Option<Applied>, String> {
    let row = &step.record;
    if row.opaque_metadata {
        return Err(
            "historical Java metadata cannot yet be applied safely; record retained".into(),
        );
    }
    let change = row
        .change
        .clone()
        .ok_or("record has no reversible snapshot")?;
    let dim = dimension(&row.world);
    let actual = match &change {
        Change::Block { before, after } => {
            let (expected, target) = if step.reverse {
                (after, before)
            } else {
                (before, after)
            };
            let level = ctx.host.level(dim).ok_or("world is not loaded")?;
            let state = ctx
                .host
                .level_block_state(level, row.pos)
                .ok_or("chunk is not loaded")?;
            let nbt = ctx.host.block_entity_nbt(dim, row.pos);
            if !state_matches(&state, &expected.state)
                || expected
                    .nbt
                    .as_ref()
                    .is_some_and(|s| Some(s) != nbt.as_ref())
            {
                return Ok(None);
            }
            if state_matches(&state, &target.state) && target.nbt == nbt {
                return Ok(None);
            }
            // Refuse malformed historical data before touching the world.
            if let Some(saved) = &target.nbt {
                let (_, used) = horizon_parse(saved)?;
                if !saved[used..].trim().is_empty() {
                    return Err("invalid block entity NBT".into());
                }
            }
            let [x, y, z] = row.pos;
            let edit = hplug::NativeBlockEdit {
                palette: vec![target.state.clone()],
                runs: vec![hplug::NativeBlockRun {
                    x,
                    y,
                    z,
                    height: 1,
                    surface: None,
                    block: 0,
                    only: None,
                }],
                neighbour_updates: false,
                ..Default::default()
            };
            let nbt_before = nbt.clone();
            ctx.host.edit_blocks(dim, &edit)?;
            if let Some(nbt) = &target.nbt {
                if !ctx.host.set_block_entity(dim, row.pos, nbt) {
                    // A rejected entity payload must not leave the state-only part applied.
                    let mut revert = edit;
                    revert.palette = vec![state.clone()];
                    ctx.host.edit_blocks(dim, &revert).map_err(|e| {
                        format!("block entity refused; state compensation failed: {e}")
                    })?;
                    if let Some(original) = &nbt_before
                        && !ctx.host.set_block_entity(dim, row.pos, original)
                    {
                        return Err(
                            "block entity refused; original metadata compensation failed".into(),
                        );
                    }
                    return Err("block entity restore refused; original block restored".into());
                }
            }
            Change::Block {
                before: Block { state, nbt },
                after: target.clone(),
            }
        }
        Change::Container {
            slot,
            before,
            after,
        } => {
            let (expected, target) = if step.reverse {
                (after, before)
            } else {
                (before, after)
            };
            let parse = |s: &Option<String>| -> Result<Option<hplug::ItemStack>, String> {
                s.as_ref()
                    .map(|s| {
                        hplug::item_from_snbt(s)
                            .ok_or_else(|| "invalid saved item stack".to_owned())
                    })
                    .transpose()
            };
            let (expected, target) = (parse(expected)?, parse(target)?);
            if !ctx
                .host
                .audit_replace_slot(dim, row.pos, *slot, &expected, &target)
            {
                return Ok(None);
            }
            let snbt = |s: Option<hplug::ItemStack>| s.as_ref().map(hplug::item_to_snbt);
            Change::Container {
                slot: *slot,
                before: snbt(expected),
                after: snbt(target),
            }
        }
        Change::ContainerDelta {
            material,
            amount,
            added,
            stack,
        } => {
            let before = ctx
                .host
                .audit_container(dim, row.pos)
                .ok_or("container is not loaded")?;
            let before_snbt = before
                .iter()
                .map(|s| s.as_ref().map(hplug::item_to_snbt))
                .collect::<Vec<_>>();
            let add = *added != step.reverse;
            let max = ctx
                .host
                .max_stack_size(material)
                .ok_or("unknown historical material")?;
            // Canonicalize both sides through the engine's item codec before matching metadata.
            let template = stack
                .as_ref()
                .map(|s| {
                    hplug::item_from_snbt(s)
                        .ok_or("invalid converted item")
                        .map(|s| hplug::item_to_snbt(&s))
                })
                .transpose()?;
            let after_snbt = if let Some(template) = template {
                crate::snbt::delta_stack(&before_snbt, &template, *amount, add, max)?
            } else {
                crate::snbt::delta(&before_snbt, material, *amount, add, max)?
            };
            let after = after_snbt
                .iter()
                .map(|s| {
                    s.as_ref()
                        .map(|s| {
                            hplug::item_from_snbt(s)
                                .ok_or_else(|| "invalid item snapshot".to_owned())
                        })
                        .transpose()
                })
                .collect::<Result<Vec<_>, _>>()?;
            if !ctx
                .host
                .audit_replace_container(dim, row.pos, &before, &after)
            {
                return Ok(None);
            }
            Change::ContainerInventory {
                before: before_snbt,
                after: after_snbt,
            }
        }
        Change::ContainerInventory { before, after } => {
            let (expected, target) = if step.reverse {
                (after, before)
            } else {
                (before, after)
            };
            let parse = |v: &[Option<String>]| {
                v.iter()
                    .map(|s| {
                        s.as_ref()
                            .map(|s| {
                                hplug::item_from_snbt(s)
                                    .ok_or_else(|| "invalid item snapshot".to_owned())
                            })
                            .transpose()
                    })
                    .collect::<Result<Vec<_>, _>>()
            };
            if !ctx
                .host
                .audit_replace_container(dim, row.pos, &parse(expected)?, &parse(target)?)
            {
                return Ok(None);
            }
            Change::ContainerInventory {
                before: expected.clone(),
                after: target.clone(),
            }
        }
        Change::Entity {
            kind,
            uuid,
            nbt,
            placed,
        } => {
            let uuid = hplug::parse_uuid(uuid).ok_or("invalid entity UUID")?;
            let existing = ctx.host.find_entity_by_uuid(uuid);
            if step.reverse != *placed {
                if existing.is_some() {
                    return Ok(None);
                }
                let (tag, used) = horizon_parse(nbt)?;
                if used < nbt.len() && !nbt[used..].trim().is_empty() {
                    return Err("invalid entity NBT".into());
                }
                let [x, y, z] = row.pos;
                if ctx
                    .host
                    .summon_with_uuid(
                        dim,
                        kind,
                        [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5],
                        tag,
                        uuid,
                    )
                    .is_none()
                {
                    return Err("entity restore refused".into());
                }
            } else {
                let Some((world, id, _)) = existing else {
                    return Ok(None);
                };
                if world != dim || !ctx.host.remove_entity(dim, id) {
                    return Ok(None);
                }
            }
            change.clone()
        }
        _ => return Err("this record type is not reversible".into()),
    };
    // Store the transition actually applied, so /co undo cannot overwrite unrelated later work.
    Ok(Some(Applied {
        step: step.clone(),
        before: change,
        after: actual,
    }))
}
fn horizon_parse(s: &str) -> Result<(hplug::audit::NbtCompound, usize), String> {
    let (tag, used) = hplug::audit::parse_snbt(s)?;
    match tag {
        hplug::audit::NbtTag::Compound(c) => Ok((c, used)),
        _ => Err("entity NBT must be compound".into()),
    }
}
fn state_matches(actual: &str, expected: &str) -> bool {
    let split = |s: &str| {
        let (name, props) = s.split_once('[').unwrap_or((s, ""));
        (
            name.to_owned(),
            props
                .trim_end_matches(']')
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect::<HashSet<_>>(),
        )
    };
    let (a, ap) = split(actual);
    let (e, ep) = split(expected);
    a == e && ep.is_subset(&ap)
}
pub fn plugin() -> Plugin {
    let r = Runtime::new();
    let mut p = Plugin::new("coreprotect");
    for name in ["co", "core", "coreprotect"] {
        let r = r.clone();
        let label = name.to_owned();
        p = p.command(&format!("{name} [parameters:text]"), 0, move |ctx, args| {
            command(&r, ctx, args, &label)
        });
    }
    let join = r.clone();
    let quit = r.clone();
    let inspect = r.clone();
    let breaking = r.clone();
    let tick = r.clone();
    let stop = r.clone();
    let interact = r.clone();
    p.on_join(move |ctx| {
        let _ = join.start(ctx);
        if let Some(loc) = join.location(ctx) {
            if let Some(uuid) = ctx.player_uuid() {
                join.players.write().unwrap().insert(uuid, loc);
            }
        }
        join.log(ctx, Change::Session(true), "player-sessions");
        if let Some(loc) = join.location(ctx) {
            join.log(
                ctx,
                Change::Username {
                    old: String::new(),
                    new: loc.name,
                },
                "username-changes",
            );
        }
    })
    .on_quit(move |ctx| {
        quit.log(ctx, Change::Session(false), "player-sessions");
        if let Some(uuid) = ctx.player_uuid() {
            let mut state = quit.state.lock().unwrap();
            state.inspect.remove(&uuid);
            state.last_inspect.remove(&uuid);
            let key = owner(ctx);
            state.filters.remove(&key);
            state.pages.remove(&key);
            quit.players.write().unwrap().remove(&uuid);
        }
    })
    .on_action(move |ctx, action| match action {
        PlayerAction::LeftClickBlock { pos } | PlayerAction::UseItemOn { pos, .. } => {
            inspect.inspect(ctx, *pos)
        }
        _ => false,
    })
    .on_block_break(move |ctx, pos| breaking.inspect(ctx, pos))
    .on_interact(move |ctx, pos, _| {
        if interact.inspect(ctx, pos) {
            return true;
        }
        if interact
            .config
            .read()
            .unwrap()
            .enabled(ctx.host.dimension(), "player-interactions")
        {
            let block = ctx.host.block(pos);
            interact.log(ctx, Change::Interaction(block), "player-interactions");
        }
        false
    })
    .every(1, move |ctx| tick.tick(ctx))
    .on_stop(move |ctx| {
        stop.stopping.store(true, Ordering::Release);
        stop.subscription.lock().unwrap().take();
        // The engine invokes this hook before disconnecting its online players.
        for p in ctx.online() {
            if stop
                .config
                .read()
                .unwrap()
                .enabled(&p.dimension, "player-sessions")
            {
                if let Err(error) = stop.queue(Request::Log(Entry {
                    time: now(),
                    actor: Actor {
                        name: p.name,
                        uuid: Some(hplug::uuid_dashed(p.uuid)),
                    },
                    world: p.dimension,
                    pos: p.position.map(|v| v.floor() as i32),
                    change: Change::Session(false),
                })) {
                    ctx.log(error);
                }
            }
        }
        if let Some(worker) = stop.state.lock().unwrap().worker.as_mut() {
            if let Err(error) = worker.shutdown() {
                ctx.log(error);
            }
        }
    })
}
