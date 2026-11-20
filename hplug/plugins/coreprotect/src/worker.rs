//! Single bounded queue, FIFO barriers, batched transactions; Host never leaves the tick thread.
use crate::{
    config::Config,
    data::*,
    params::Filter,
    store::{Result, Store},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};
#[derive(Default)]
pub struct Counters {
    pub queued: AtomicU64,
    pub buffered_bytes: AtomicU64,
    pub queries: AtomicU64,
    pub written: AtomicU64,
    pub rejected: AtomicU64,
    pub failed: AtomicU64,
    pub ready: AtomicBool,
    pub paused: AtomicBool,
}
#[derive(Clone, Debug)]
pub enum Request {
    Log(Entry),
    Lookup {
        owner: String,
        filter: Filter,
        page: usize,
    },
    Plan {
        owner: String,
        filter: Filter,
        restore: bool,
    },
    ApplyPreview {
        owner: String,
        steps: Vec<Step>,
        restore: bool,
    },
    Purge {
        owner: String,
        filter: Filter,
    },
    Undo {
        owner: String,
    },
    Applied {
        operation: i64,
        sequence: usize,
        applied: Box<Applied>,
    },
    Finish(i64),
    Reload(Config),
    Stop,
}
#[derive(Debug)]
pub enum Answer {
    Lookup {
        rows: Vec<Record>,
        page: usize,
        more: bool,
    },
    Plan {
        operation: i64,
        steps: Vec<Step>,
    },
    Preview {
        steps: Vec<Step>,
        restore: bool,
    },
    Purged(usize),
    Undo(Vec<Applied>),
    Count {
        count: usize,
        reversible: bool,
    },
}
#[derive(Debug)]
pub struct Reply {
    pub owner: String,
    pub answer: Result<Answer>,
}
pub struct Worker {
    pub sender: SyncSender<Request>,
    pub replies: Receiver<Reply>,
    pub counters: Arc<Counters>,
    pub handle: Option<thread::JoinHandle<()>>,
}
impl Worker {
    pub fn start(database: PathBuf, history: Option<PathBuf>, config: Config) -> Self {
        let capacity = config.capacity();
        let (sender, requests) = mpsc::sync_channel(capacity);
        let (replies, receiver) = mpsc::sync_channel(64);
        let counters = Arc::new(Counters::default());
        let stats = counters.clone();
        let handle = thread::Builder::new()
            .name("CoreProtect writer".into())
            .spawn(move || run(database, history, config, requests, replies, stats))
            .expect("CoreProtect writer thread");
        Self {
            sender,
            replies: receiver,
            counters,
            handle: Some(handle),
        }
    }
    /// Call only during server shutdown, outside the tick loop: drains all prior FIFO writes.
    pub fn shutdown(&mut self) -> Result<()> {
        self.counters.queued.fetch_add(1, Ordering::Relaxed);
        let sent = self.sender.send(Request::Stop).map_err(|e| {
            self.counters.queued.fetch_sub(1, Ordering::Relaxed);
            e.to_string()
        });
        if let Some(handle) = self.handle.take() {
            handle
                .join()
                .map_err(|_| "CoreProtect writer panicked".to_owned())?;
        }
        sent
    }
    pub fn send(&self, r: Request) -> Result<()> {
        enqueue(&self.sender, &self.counters, r)
    }
}
/// Shared admission path for hooks and tests. Includes the worker's retained batch in the byte limit.
pub fn enqueue(sender: &SyncSender<Request>, counters: &Counters, request: Request) -> Result<()> {
    let bytes = if let Request::Log(e) = &request {
        e.bytes() as u64
    } else {
        0
    };
    let reserve = bytes <= 1_048_576
        && counters
            .buffered_bytes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                n.checked_add(bytes).filter(|v| *v <= 67_108_864)
            })
            .is_ok();
    if !reserve {
        counters.rejected.fetch_add(1, Ordering::Relaxed);
        return Err("CoreProtect event/buffer byte limit reached; event refused".into());
    }
    let query = matches!(
        &request,
        Request::Lookup { .. }
            | Request::Plan { .. }
            | Request::ApplyPreview { .. }
            | Request::Purge { .. }
            | Request::Undo { .. }
    );
    if query
        && counters
            .queries
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 32).then_some(n + 1)
            })
            .is_err()
    {
        counters.buffered_bytes.fetch_sub(bytes, Ordering::Relaxed);
        counters.rejected.fetch_add(1, Ordering::Relaxed);
        return Err("CoreProtect has too many outstanding queries; retry later".into());
    }
    counters.queued.fetch_add(1, Ordering::Relaxed);
    match sender.try_send(request) {
        Ok(()) => Ok(()),
        Err(e) => {
            counters.queued.fetch_sub(1, Ordering::Relaxed);
            if query {
                counters.queries.fetch_sub(1, Ordering::Relaxed);
            }
            counters.buffered_bytes.fetch_sub(bytes, Ordering::Relaxed);
            counters.rejected.fetch_add(1, Ordering::Relaxed);
            Err(match e {
                TrySendError::Full(_) => "CoreProtect queue full; operation refused",
                TrySendError::Disconnected(_) => "CoreProtect worker unavailable",
            }
            .into())
        }
    }
}
fn flush(db: &mut Store, batch: &mut Vec<Entry>, stats: &Counters) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let n = db.write_batch(batch)?;
    stats.written.fetch_add(n as u64, Ordering::Relaxed);
    stats.buffered_bytes.fetch_sub(
        batch.iter().map(|e| e.bytes() as u64).sum::<u64>(),
        Ordering::Relaxed,
    );
    batch.clear();
    Ok(())
}
fn run(
    path: PathBuf,
    history: Option<PathBuf>,
    config: Config,
    requests: Receiver<Request>,
    replies: SyncSender<Reply>,
    stats: Arc<Counters>,
) {
    let mut db = match Store::open(&path, history.as_deref(), config) {
        Ok(db) => db,
        Err(e) => {
            let _ = replies.try_send(Reply {
                owner: "CONSOLE".into(),
                answer: Err(e),
            });
            stats.failed.fetch_add(1, Ordering::Relaxed);
            return;
        }
    };
    stats.ready.store(true, Ordering::Release);
    let mut batch = Vec::with_capacity(512);
    let mut purges = std::collections::VecDeque::new();
    loop {
        if !stats.paused.load(Ordering::Acquire)
            && let Some((owner, filter, total)) = purges.pop_front()
        {
            let result = db.purge(&filter, 1000);
            match result {
                Ok((n, true)) => purges.push_back((owner, filter, total + n)),
                Ok((n, false)) => {
                    let _ = replies.try_send(Reply {
                        owner,
                        answer: Ok(Answer::Purged(total + n)),
                    });
                }
                Err(e) => {
                    let _ = replies.try_send(Reply {
                        owner,
                        answer: Err(e),
                    });
                }
            };
        }
        let request = match requests.recv_timeout(Duration::from_millis(50)) {
            Ok(r) => {
                stats.queued.fetch_sub(1, Ordering::Relaxed);
                r
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !stats.paused.load(Ordering::Acquire)
                    && let Err(e) = flush(&mut db, &mut batch, &stats)
                {
                    stats.failed.fetch_add(1, Ordering::Relaxed);
                    eprintln!("[CoreProtect] write failed; batch retained: {e}");
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = flush(&mut db, &mut batch, &stats);
                break;
            }
        };
        if let Request::Log(entry) = request {
            if batch.len() >= db.config.capacity() {
                stats
                    .buffered_bytes
                    .fetch_sub(entry.bytes() as u64, Ordering::Relaxed);
                stats.rejected.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            batch.push(entry);
            if batch.len() >= 512
                && !stats.paused.load(Ordering::Acquire)
                && let Err(e) = flush(&mut db, &mut batch, &stats)
            {
                stats.failed.fetch_add(1, Ordering::Relaxed);
                eprintln!("[CoreProtect] write failed; batch retained: {e}");
            }
            continue;
        }
        let owner = match &request {
            Request::Lookup { owner, .. }
            | Request::Plan { owner, .. }
            | Request::ApplyPreview { owner, .. }
            | Request::Purge { owner, .. }
            | Request::Undo { owner } => owner.clone(),
            _ => "CONSOLE".into(),
        };
        let stop = matches!(request, Request::Stop);
        let query = matches!(
            &request,
            Request::Lookup { .. }
                | Request::Plan { .. }
                | Request::ApplyPreview { .. }
                | Request::Purge { .. }
                | Request::Undo { .. }
        );
        let result = (|| {
            if stats.paused.load(Ordering::Acquire)
                && !matches!(request, Request::Reload(_) | Request::Stop)
            {
                return Err("consumer paused; /co consumer resume".into());
            }
            flush(&mut db, &mut batch, &stats)?;
            match request {
                Request::Lookup { filter, page, .. } => {
                    if filter.count {
                        return Ok(Some(Answer::Count {
                            count: db.count(&filter)?,
                            reversible: false,
                        }));
                    }
                    let rows = db.lookup(&filter, 8, (page - 1) * 7)?;
                    let more = rows.len() > 7;
                    Ok(Some(Answer::Lookup {
                        rows: rows.into_iter().take(7).collect(),
                        page,
                        more,
                    }))
                }
                Request::Plan {
                    filter,
                    restore,
                    owner,
                } => {
                    let steps = db.plan(&filter, restore)?;
                    if filter.preview {
                        return Ok(Some(Answer::Preview { steps, restore }));
                    }
                    if filter.count {
                        return Ok(Some(Answer::Count {
                            count: steps.len(),
                            reversible: true,
                        }));
                    }
                    let id = db.begin_operation(
                        &owner,
                        if restore { "restore" } else { "rollback" },
                        &steps,
                    )?;
                    Ok(Some(Answer::Plan {
                        operation: id,
                        steps,
                    }))
                }
                Request::ApplyPreview {
                    owner,
                    steps,
                    restore,
                } => {
                    if steps.len() > db.config.max_rows()
                        || steps
                            .iter()
                            .map(|s| serde_json::to_string(s).map_or(usize::MAX, |s| s.len()))
                            .fold(0usize, usize::saturating_add)
                            > 33_554_432
                    {
                        return Err("preview exceeds operation limits".into());
                    }
                    let id = db.begin_operation(
                        &owner,
                        if restore { "restore" } else { "rollback" },
                        &steps,
                    )?;
                    Ok(Some(Answer::Plan {
                        operation: id,
                        steps,
                    }))
                }
                Request::Undo { owner } => {
                    let prior = db.undo(&owner)?;
                    let steps = prior
                        .into_iter()
                        .map(|a| {
                            let mut step = a.step;
                            let mark = !step.mark_rolled.unwrap_or(step.reverse);
                            if matches!(
                                a.after,
                                Change::Block { .. }
                                    | Change::Container { .. }
                                    | Change::ContainerInventory { .. }
                                    | Change::PlayerInventory { .. }
                                    | Change::PlayerInventoryPair { .. }
                            ) {
                                step.record.change = Some(a.after);
                                step.reverse = true;
                            } else {
                                step.reverse = !step.reverse;
                            }
                            step.mark_rolled = Some(mark);
                            step
                        })
                        .collect::<Vec<_>>();
                    let id = db.begin_operation(&owner, "undo", &steps)?;
                    Ok(Some(Answer::Plan {
                        operation: id,
                        steps,
                    }))
                }
                Request::Purge { owner, filter } => {
                    purges.push_back((owner, filter, 0usize));
                    Ok(None)
                }
                Request::Applied {
                    operation,
                    sequence,
                    applied,
                } => {
                    db.complete_step(operation, sequence, &applied)?;
                    Ok(None)
                }
                Request::Finish(id) => {
                    db.finish_operation(id)?;
                    Ok(None)
                }
                Request::Reload(c) => {
                    db.config = c;
                    Ok(None)
                }
                Request::Stop => Ok(None),
                Request::Log(_) => unreachable!(),
            }
        })();
        match result {
            Ok(Some(answer)) => {
                let _ = replies.try_send(Reply {
                    owner,
                    answer: Ok(answer),
                });
            }
            Ok(None) => {}
            Err(e) => {
                stats.failed.fetch_add(1, Ordering::Relaxed);
                eprintln!("[CoreProtect] request failed: {e}");
                if query {
                    let _ = replies.try_send(Reply {
                        owner,
                        answer: Err(e),
                    });
                }
            }
        }
        if stop {
            break;
        }
    }
    stats.ready.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fifo_query_sees_prior_batched_writes_and_queue_is_bounded() {
        let root = std::env::temp_dir().join(format!("coreprotect-worker-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut config = Config::default();
        config.values.insert(
            "horizon-queue-capacity".into(),
            yaml_rust2::Yaml::Integer(64),
        );
        let worker = Worker::start(root.join("db.sqlite"), None, config);
        worker
            .send(Request::Log(Entry {
                time: 1,
                actor: Actor {
                    name: "Test".into(),
                    uuid: None,
                },
                world: "world".into(),
                pos: [0, 1, 2],
                change: Change::Chat("audited".into()),
            }))
            .unwrap();
        let mut filter = Filter::new(2, Some("world"), None);
        filter.actions = vec![crate::params::action("chat").unwrap()];
        worker
            .send(Request::Lookup {
                owner: "Tester".into(),
                filter: filter.clone(),
                page: 1,
            })
            .unwrap();
        let reply = worker.replies.recv_timeout(Duration::from_secs(2)).unwrap();
        match reply.answer.unwrap() {
            Answer::Lookup { rows, .. } => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].detail, "audited");
            }
            _ => panic!("wrong reply"),
        }
        worker
            .send(Request::Lookup {
                owner: "Tester".into(),
                filter: Filter {
                    count: true,
                    ..filter.clone()
                },
                page: 1,
            })
            .unwrap();
        assert!(matches!(
            worker
                .replies
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .answer
                .unwrap(),
            Answer::Count {
                count: 1,
                reversible: false
            }
        ));
        let empty = Filter {
            users: vec!["Absent".into()],
            ..filter
        };
        worker
            .send(Request::Lookup {
                owner: "Tester".into(),
                filter: empty,
                page: 1,
            })
            .unwrap();
        match worker
            .replies
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .answer
            .unwrap()
        {
            Answer::Lookup { rows, .. } => assert!(rows.is_empty()),
            _ => panic!("wrong reply"),
        }
        // Deterministic admission backpressure without relying on thread scheduling.
        let (tx, _rx) = mpsc::sync_channel(1);
        let bounded = Worker {
            sender: tx,
            replies: mpsc::channel().1,
            counters: Arc::new(Counters::default()),
            handle: None,
        };
        bounded.send(Request::Stop).unwrap();
        assert!(bounded.send(Request::Stop).is_err());
        assert_eq!(bounded.counters.rejected.load(Ordering::Relaxed), 1);
        worker.send(Request::Stop).unwrap();
    }
}

#[cfg(test)]
mod byte_limit_tests {
    use super::*;
    #[test]
    fn oversized_events_and_full_channel_release_reserved_bytes() {
        let (tx, _rx) = mpsc::sync_channel(1);
        let c = Counters::default();
        let entry = |text| Entry {
            time: 1,
            actor: Actor::default(),
            world: "world".into(),
            pos: [0, 0, 0],
            change: Change::Chat(text),
        };
        assert!(enqueue(&tx, &c, Request::Log(entry("x".repeat(1_048_576)))).is_err());
        assert_eq!(c.buffered_bytes.load(Ordering::Relaxed), 0);
        enqueue(&tx, &c, Request::Log(entry("small".into()))).unwrap();
        let reserved = c.buffered_bytes.load(Ordering::Relaxed);
        assert!(reserved > 0);
        assert!(enqueue(&tx, &c, Request::Log(entry("another".into()))).is_err());
        assert_eq!(c.buffered_bytes.load(Ordering::Relaxed), reserved);
        assert_eq!(c.queued.load(Ordering::Relaxed), 1);
        assert_eq!(c.rejected.load(Ordering::Relaxed), 2);
    }
}

#[cfg(test)]
mod query_admission_tests {
    use super::*;
    #[test]
    fn outstanding_queries_are_bounded_before_reply_channel_can_fill() {
        let (tx, _rx) = mpsc::sync_channel(64);
        let c = Counters::default();
        let request = || Request::Lookup {
            owner: "fixture".into(),
            filter: Filter::new(1, None, None),
            page: 1,
        };
        for _ in 0..32 {
            enqueue(&tx, &c, request()).unwrap();
        }
        assert!(enqueue(&tx, &c, request()).is_err());
        assert_eq!(c.queries.load(Ordering::Relaxed), 32);
        assert_eq!(c.queued.load(Ordering::Relaxed), 32);
        assert_eq!(c.buffered_bytes.load(Ordering::Relaxed), 0);
    }
}
