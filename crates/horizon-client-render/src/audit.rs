//! Optional, committed server mutation observers. No subscription means one cheap branch at writes.
//! Observers must only enqueue owned data: no disk I/O, waiting or game access in a callback.
use crate::world::World;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Arc, RwLock,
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
    Chat(String),
    Command(String),
    Item {
        picked_up: bool,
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
    hints: Arc<RwLock<HashMap<[i32; 3], (String, String)>>>,
}
/// Subscribe during plugin construction. Dropping the token unregisters the observer.
pub struct Subscription(Observer);
impl Drop for Subscription {
    fn drop(&mut self) {
        let mut observers = OBSERVERS.write().unwrap_or_else(|p| p.into_inner());
        observers.retain(|o| !Arc::ptr_eq(o, &self.0));
        ENABLED.store(!observers.is_empty(), Ordering::Release);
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
        if let Some((name, cause)) = c
            .hints
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&pos)
        {
            if actor.uuid.is_none() {
                actor.name = name;
            }
            actor.cause = cause;
        }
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
    CONTEXT.with(|c| {
        if let Some(c) = c.borrow().as_ref() {
            c.hints
                .write()
                .unwrap_or_else(|p| p.into_inner())
                .insert(pos, (name.into(), cause.into()));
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
    }
}
