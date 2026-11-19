//! Admission benchmark; measures hook-to-queue work, not NBT capture or writer throughput.
use hplug_plugin_coreprotect::{
    config::Config,
    data::*,
    worker::{Request, Worker},
};
use std::{sync::atomic::Ordering, time::Instant};
fn main() {
    let root = std::env::temp_dir().join(format!("co-bench-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut w = Worker::start(root.join("database.db"), None, Config::default());
    let e = Entry {
        time: now(),
        actor: Actor {
            name: "Tester".into(),
            uuid: None,
        },
        world: "world".into(),
        pos: [10, 64, 20],
        change: Change::Block {
            before: Block {
                state: "minecraft:stone".into(),
                nbt: None,
            },
            after: Block::air(),
        },
    };
    let n = 20000;
    let started = Instant::now();
    for _ in 0..n {
        w.send(Request::Log(e.clone())).unwrap();
    }
    println!(
        "admission_us_per_event={:.3} events={n} rejected={}",
        started.elapsed().as_micros() as f64 / n as f64,
        w.counters.rejected.load(Ordering::Relaxed)
    );
    w.shutdown().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
