//! Optional, committed server mutation observers. No subscription means one cheap branch at writes.
//! Observers must only enqueue owned data: no disk I/O, waiting or game access in a callback.
use crate::world::World;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Actor {
    pub uuid: Option<u128>,
    pub name: String,
    pub cause: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BlockSnapshot {
    pub state: String,
    pub nbt: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Mutation {
    Block {
        before: BlockSnapshot,
        after: BlockSnapshot,
    },
    Container {
        slot: usize,
        before: Option<String>,
        after: Option<String>,
    },
    EntityKilled {
        kind: String,
        uuid: String,
        nbt: String,
    },
    /// A committed spawn egg placement, after its item/entity data has been applied.
    EntityPlaced {
        kind: String,
        uuid: String,
        nbt: String,
    },
    /// A block click after both cancellation hook chains have accepted it.
    Interaction {
        material: String,
        main_hand: bool,
    },
    Chat(String),
    Command(String),
    Item {
        picked_up: bool,
        stack: String,
        amount: u32,
    },
    /// Accepted personal ender-store transfer; withdrawn means the player gains items.
    EnderTransfer {
        withdrawn: bool,
        stack: String,
        amount: u32,
    },
    SignChanged {
        front: bool,
        lines: Vec<String>,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub dimension: String,
    pub pos: [i32; 3],
    pub actor: Actor,
    pub mutation: Mutation,
}
type Observer = Arc<dyn Fn(&Event) + Send + Sync>;
type Capture = Arc<dyn Fn(&World, [i32; 3], u32) -> BlockSnapshot + Send + Sync>;
static ENABLED: AtomicBool = AtomicBool::new(false);
static OBSERVERS: RwLock<Vec<Observer>> = RwLock::new(Vec::new());
thread_local! {
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
    static SUPPRESSED: RefCell<u32> = const { RefCell::new(0) };
    static ACTOR_OVERRIDE: RefCell<Option<Actor>> = const { RefCell::new(None) };
}
#[derive(Clone)]
struct Context {
    dimension: String,
    actor: Actor,
    capture: Capture,
    hints: Arc<RwLock<HashMap<[i32; 3], Actor>>>,
}
type LineageKey = (String, [i32; 3]);
#[derive(Default)]
struct Lineage {
    entries: HashMap<LineageKey, (Actor, u64)>,
    order: VecDeque<(LineageKey, u64)>,
    next: u64,
}
static LINEAGE: std::sync::LazyLock<Mutex<Lineage>> =
    std::sync::LazyLock::new(|| Mutex::new(Lineage::default()));
fn remember(dimension: &str, pos: [i32; 3], actor: &Actor, after: &str) {
    let key = (dimension.to_owned(), pos);
    let mut lineage = LINEAGE.lock().unwrap_or_else(|p| p.into_inner());
    if actor.uuid.is_none() {
        // Keep a removed sapling's provenance through its immediately following feature placement.
        if !matches!(
            after.split('[').next(),
            Some("minecraft:air" | "minecraft:cave_air" | "minecraft:void_air")
        ) {
            lineage.entries.remove(&key);
        }
        return;
    }
    lineage.next = lineage.next.wrapping_add(1);
    let sequence = lineage.next;
    if lineage.order.len() >= 65536 {
        if let Some((old, sequence)) = lineage.order.pop_front() {
            if lineage
                .entries
                .get(&old)
                .is_some_and(|(_, s)| *s == sequence)
            {
                lineage.entries.remove(&old);
            }
        }
    }
    lineage
        .entries
        .insert(key.clone(), (actor.clone(), sequence));
    lineage.order.push_back((key, sequence));
}
/// Provenance is bounded in memory and exists only for blocks observed in this process.
pub fn source_actor(pos: [i32; 3], cause: &str) -> Actor {
    let mut actor = current_actor();
    if actor.uuid.is_none() {
        let world = CONTEXT.with(|c| c.borrow().as_ref().map(|c| c.dimension.clone()));
        if let Some(world) = world {
            if let Some((source, _)) = LINEAGE
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entries
                .get(&(world, pos))
            {
                actor = source.clone();
            }
        }
    }
    actor.cause = cause.into();
    actor
}
/// RAII ownership for a synchronous feature, including all its committed branch/leaf writes.
pub fn feature_scope(pos: [i32; 3], cause: &str) -> Option<Box<dyn std::any::Any>> {
    active().then(|| Box::new(actor_scope(source_actor(pos, cause))) as Box<dyn std::any::Any>)
}
/// Subscribe during plugin construction. Dropping the token unregisters the observer.
pub struct Subscription(Observer);
impl Drop for Subscription {
    fn drop(&mut self) {
        let mut observers = OBSERVERS.write().unwrap_or_else(|p| p.into_inner());
        observers.retain(|o| !Arc::ptr_eq(o, &self.0));
        ENABLED.store(!observers.is_empty(), Ordering::Release);
        if observers.is_empty() {
            *LINEAGE.lock().unwrap_or_else(|p| p.into_inner()) = Lineage::default();
        }
    }
}
pub fn subscribe(f: impl Fn(&Event) + Send + Sync + 'static) -> Subscription {
    let f: Observer = Arc::new(f);
    OBSERVERS
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .push(f.clone());
    ENABLED.store(true, Ordering::Release);
    Subscription(f)
}
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}
pub fn active() -> bool {
    enabled() && SUPPRESSED.with(|n| *n.borrow() == 0) && CONTEXT.with(|c| c.borrow().is_some())
}
/// An observer cannot cancel a committed change. Panic isolation preserves other subscribers.
pub fn emit(event: Event) {
    if !enabled() || SUPPRESSED.with(|n| *n.borrow() > 0) {
        return;
    }
    let observers = OBSERVERS.read().unwrap_or_else(|p| p.into_inner()).clone();
    for f in observers {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&event)));
    }
}
pub struct Scope(
    Option<Option<Context>>,
    std::marker::PhantomData<std::rc::Rc<()>>,
);
impl Drop for Scope {
    fn drop(&mut self) {
        if let Some(old) = self.0.take() {
            CONTEXT.with(|c| *c.borrow_mut() = old);
        }
    }
}
/// Establish the authoritative world, actor and state/NBT formatter for resident writes.
pub fn scope(dimension: &str, actor: Actor, capture: Capture) -> Scope {
    if !enabled() {
        return Scope(None, std::marker::PhantomData);
    }
    Scope(
        Some(CONTEXT.with(|c| {
            let hints = c
                .borrow()
                .as_ref()
                .filter(|parent| parent.dimension == dimension && parent.actor == actor)
                .map(|parent| parent.hints.clone())
                .unwrap_or_default();
            c.replace(Some(Context {
                dimension: dimension.into(),
                actor,
                capture,
                hints,
            }))
        })),
        std::marker::PhantomData,
    )
}
/// Give a plugin's synchronous edit its real actor/cause, including calls outside a world scope.
#[must_use]
pub struct ActorScope(Option<Actor>, std::marker::PhantomData<std::rc::Rc<()>>);
impl Drop for ActorScope {
    fn drop(&mut self) {
        ACTOR_OVERRIDE.with(|v| *v.borrow_mut() = self.0.take());
    }
}
pub fn actor_scope(actor: Actor) -> ActorScope {
    ActorScope(
        ACTOR_OVERRIDE.with(|v| v.replace(Some(actor))),
        std::marker::PhantomData,
    )
}
/// Cumulative cost of the actual canonical state + block-entity SNBT formatter.
/// Index 0 contains plain blocks; index 1 contains snapshots with block-entity data.
#[derive(Clone, Copy, Debug, Default)]
pub struct SnapshotMetrics {
    pub samples: u64,
    pub total_ns: u64,
    pub max_ns: u64,
}
static SNAPSHOTS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static SNAPSHOT_NS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static SNAPSHOT_MAX: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static HOOK_SAMPLES: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static HOOK_NS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static HOOK_MAX: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
/// Resident-write observation cost: both snapshots, attribution, lineage and subscriber dispatch.
/// Excludes the underlying world write, neighbour work and asynchronous database writes.
pub fn hook_metrics() -> [SnapshotMetrics; 2] {
    std::array::from_fn(|i| SnapshotMetrics {
        samples: HOOK_SAMPLES[i].load(Ordering::Relaxed),
        total_ns: HOOK_NS[i].load(Ordering::Relaxed),
        max_ns: HOOK_MAX[i].load(Ordering::Relaxed),
    })
}
pub(crate) fn record_hook_cost(block_entity: bool, duration: std::time::Duration) {
    let i = usize::from(block_entity);
    let ns = duration.as_nanos().min(u64::MAX as u128) as u64;
    HOOK_SAMPLES[i].fetch_add(1, Ordering::Relaxed);
    HOOK_NS[i].fetch_add(ns, Ordering::Relaxed);
    HOOK_MAX[i].fetch_max(ns, Ordering::Relaxed);
}
pub fn snapshot_metrics() -> [SnapshotMetrics; 2] {
    std::array::from_fn(|i| SnapshotMetrics {
        samples: SNAPSHOTS[i].load(Ordering::Relaxed),
        total_ns: SNAPSHOT_NS[i].load(Ordering::Relaxed),
        max_ns: SNAPSHOT_MAX[i].load(Ordering::Relaxed),
    })
}
pub fn capture(world: &World, pos: [i32; 3], state: u32) -> Option<BlockSnapshot> {
    if !active() {
        return None;
    }
    let started = std::time::Instant::now();
    let snapshot = CONTEXT.with(|c| c.borrow().as_ref().map(|c| (c.capture)(world, pos, state)));
    if let Some(s) = snapshot.as_ref() {
        let i = usize::from(s.nbt.is_some());
        let ns = started.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        SNAPSHOTS[i].fetch_add(1, Ordering::Relaxed);
        SNAPSHOT_NS[i].fetch_add(ns, Ordering::Relaxed);
        SNAPSHOT_MAX[i].fetch_max(ns, Ordering::Relaxed);
    }
    snapshot
}
pub fn block(world: &World, pos: [i32; 3], before: BlockSnapshot, state: u32) {
    let Some(after) = capture(world, pos, state) else {
        return;
    };
    if before == after {
        return;
    }
    let context = CONTEXT.with(|c| c.borrow().clone());
    if let Some(c) = context {
        let mut actor = current_actor();
        if let Some(hint) = c
            .hints
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&pos)
        {
            if actor.uuid.is_none() {
                actor.uuid = hint.uuid;
                actor.name = hint.name;
            }
            actor.cause = hint.cause;
        }
        remember(&c.dimension, pos, &actor, &after.state);
        emit(Event {
            dimension: c.dimension,
            pos,
            actor,
            mutation: Mutation::Block { before, after },
        });
    }
}
pub fn current_actor() -> Actor {
    ACTOR_OVERRIDE
        .with(|a| a.borrow().clone())
        .or_else(|| CONTEXT.with(|c| c.borrow().as_ref().map(|c| c.actor.clone())))
        .unwrap_or_default()
}
/// Audit application must not recursively log its own rollback/restore.
pub struct Suppression(std::marker::PhantomData<std::rc::Rc<()>>);
impl Drop for Suppression {
    fn drop(&mut self) {
        SUPPRESSED.with(|n| *n.borrow_mut() -= 1);
    }
}
pub fn suppress() -> Suppression {
    SUPPRESSED.with(|n| *n.borrow_mut() += 1);
    Suppression(std::marker::PhantomData)
}

/// Attach a pre-event's cause to its position, but emit nothing unless a write actually succeeds.
pub fn hint(pos: [i32; 3], name: &str, cause: &str) {
    if !active() {
        return;
    }
    let mut actor = current_actor();
    CONTEXT.with(|c| {
        if let Some(c) = c.borrow().as_ref() {
            let mut hints = c.hints.write().unwrap_or_else(|p| p.into_inner());
            if actor.uuid.is_none() {
                if let Some(previous) = hints.get(&pos).filter(|a| a.uuid.is_some()) {
                    actor = previous.clone();
                } else {
                    actor.name = name.into();
                }
            }
            actor.cause = cause.into();
            hints.insert(pos, actor);
        }
    });
}
/// Pre-event source relationship only; a canceled/failed write never publishes it.
pub fn hint_from(from: [i32; 3], to: [i32; 3], name: &str, cause: &str) {
    if !active() {
        return;
    }
    let prior = if from == to {
        CONTEXT.with(|c| {
            c.borrow().as_ref().and_then(|c| {
                c.hints
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(&to)
                    .filter(|a| a.uuid.is_some())
                    .cloned()
            })
        })
    } else {
        None
    };
    let mut actor = prior.unwrap_or_else(|| source_actor(from, cause));
    actor.cause = cause.into();
    if actor.uuid.is_none() {
        actor.name = name.into();
    }
    CONTEXT.with(|c| {
        if let Some(c) = c.borrow().as_ref() {
            c.hints
                .write()
                .unwrap_or_else(|p| p.into_inner())
                .insert(to, actor);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{block_edit::Run, chunk::Chunk};
    use horizon_world::registry::BlockStateId;
    #[test]
    fn only_committed_writes_emit_and_suppression_is_scoped() {
        let rows = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = rows.clone();
        let _subscription = subscribe(move |e| seen.lock().unwrap().push(e.clone()));
        let mut w = World::new(BlockStateId(0), 0);
        w.chunks.insert((0, 0), Arc::new(Chunk::empty(0, 0)));
        let _scope = scope(
            "world",
            Actor {
                name: "Tester".into(),
                uuid: Some(1),
                cause: "test".into(),
            },
            Arc::new(|_, _, state| BlockSnapshot {
                state: state.to_string(),
                nbt: None,
            }),
        );
        assert!(w.set(50, 70, 50, BlockStateId(1)).is_err());
        w.set(1, 70, 1, BlockStateId(1)).unwrap();
        w.set(1, 70, 1, BlockStateId(1)).unwrap();
        {
            let _guard = suppress();
            w.set(1, 70, 1, BlockStateId(2)).unwrap();
        }
        w.edit_runs(
            &[Run {
                x: 2,
                z: 2,
                y0: 70,
                y1: 71,
                state: 3,
                only: None,
            }],
            |_, _| true,
            |_| false,
        );
        let events = rows.lock().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].actor.name, "Tester");
        assert!(
            matches!(&events[0].mutation,Mutation::Block{before,after} if before.state=="0"&&after.state=="1")
        );
        assert!(events[1..].iter().all(|e| e.pos[0] == 2));
        drop(events);
        hint([4, 70, 4], "#bucket", "buckets");
        {
            let _nested = scope(
                "world",
                current_actor(),
                Arc::new(|_, _, state| BlockSnapshot {
                    state: state.to_string(),
                    nbt: None,
                }),
            );
            w.set(4, 70, 4, BlockStateId(1)).unwrap();
            w.set(4, 70, 4, BlockStateId(2)).unwrap();
        }
        let events = rows.lock().unwrap();
        assert_eq!(events[3].actor.cause, "buckets");
        assert_eq!(events[3].actor.uuid, Some(1));
        assert_eq!(events[4].actor.cause, "test");
        drop(events);
        let _environment = scope(
            "world",
            Actor::default(),
            Arc::new(|_, _, state| BlockSnapshot {
                state: state.to_string(),
                nbt: None,
            }),
        );
        hint_from([1, 70, 1], [5, 70, 5], "#water", "water-flow");
        hint([5, 70, 5], "#water", "water-flow");
        w.set(5, 70, 5, BlockStateId(1)).unwrap();
        {
            let _feature = feature_scope([1, 70, 1], "tree-growth");
            w.set(6, 70, 6, BlockStateId(1)).unwrap();
        }
        let events = rows.lock().unwrap();
        assert_eq!(events[5].actor.uuid, Some(1));
        assert_eq!(events[5].actor.cause, "water-flow");
        assert_eq!(events[6].actor.uuid, Some(1));
        assert_eq!(events[6].actor.cause, "tree-growth");
    }
}
