//! Off-thread pristine terrain snapshots. This never installs or saves generated chunks.
use super::{Game, NativeBlockEdit, NativeBlockNbt, NativeBlockRun};
use horizon_client::streaming::{ChunkGenerator, Proto};
use horizon_world::registry::BlockStateId;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

impl Game<'_> {
    /// Generate a pristine, decorated column using the open level's generator,
    /// ignoring player block edits. Work runs on the native task pool. The callback
    /// runs on the server thread; callers apply a selected subset through edit_blocks
    /// in bounded batches, preserving their own protection checks and history.
    /// False off a server, for another dimension or without a terrain generator.
    /// Coordinates beyond the world border are refused. No chunks are loaded,
    /// installed, saved or sent. API @API:pristine_chunk@.
    pub(super) fn native_pristine_chunk(
        &self,
        dimension: &str,
        chunk: [i32; 2],
        callback: Box<dyn FnOnce(Result<NativeBlockEdit, String>) + Send + 'static>,
    ) -> bool {
        if !self.native_authoritative()
            || dimension != self.dim.id()
            || chunk.iter().any(|v| !(-1_874_998..=1_874_998).contains(v))
        {
            return false;
        }
        let Some(generator) = self.end.locator() else {
            return false;
        };
        let registry = self.pack.assets.registry;
        let slot = Arc::new(Mutex::new(None));
        let output = slot.clone();
        self.native_spawn_task(
            Box::new(move || {
                let result = (|| {
                    let mut worker = generator.worker();
                    // Each of the target's eight decorated neighbours needs its own
                    // 3x3 proto region. Keep all 25 so feature spill is retained.
                    let mut protos: HashMap<(i32, i32), Proto> = HashMap::new();
                    for z in -2..=2 {
                        for x in -2..=2 {
                            let key = (chunk[0] + x, chunk[1] + z);
                            protos.insert(key, generator.proto(&mut worker, key.0, key.1));
                        }
                    }
                    if generator.decorates() {
                        for z in -1..=1 {
                            for x in -1..=1 {
                                let keys: [(i32, i32); 9] = std::array::from_fn(|i| {
                                    (
                                        chunk[0] + x + i as i32 % 3 - 1,
                                        chunk[1] + z + i as i32 / 3 - 1,
                                    )
                                });
                                let mut region: [Proto; 9] =
                                    std::array::from_fn(|i| protos.remove(&keys[i]).unwrap());
                                generator.decorate(&mut worker, &mut region);
                                for (key, proto) in keys.into_iter().zip(region) {
                                    protos.insert(key, proto);
                                }
                            }
                        }
                    }
                    let proto = protos
                        .remove(&(chunk[0], chunk[1]))
                        .ok_or("Missing generated column")?;
                    if generator.decorates() && !generator.is_decorated(&proto) {
                        return Err("Pristine terrain generation failed".into());
                    }
                    let column = generator.finish(proto);
                    let mut edit = NativeBlockEdit::default();
                    let mut ids: HashMap<BlockStateId, u32> = HashMap::new();
                    for z in 0..16 {
                        for x in 0..16 {
                            let mut y = column.min_y();
                            while y < column.max_y() {
                                let state = column.block(x, y, z);
                                let mut top = y + 1;
                                while top < column.max_y() && column.block(x, top, z) == state {
                                    top += 1;
                                }
                                let index = if let Some(index) = ids.get(&state) {
                                    *index
                                } else {
                                    let block =
                                        registry.state(state).ok_or("Unknown generated state")?;
                                    let text = if block.properties.is_empty() {
                                        block.name.clone()
                                    } else {
                                        format!(
                                            "{}[{}]",
                                            block.name,
                                            block
                                                .properties
                                                .iter()
                                                .map(|(k, v)| format!("{k}={v}"))
                                                .collect::<Vec<_>>()
                                                .join(",")
                                        )
                                    };
                                    let index = edit.palette.len() as u32;
                                    edit.palette.push(text);
                                    ids.insert(state, index);
                                    index
                                };
                                edit.runs.push(NativeBlockRun {
                                    x: chunk[0] * 16 + x,
                                    z: chunk[1] * 16 + z,
                                    y,
                                    height: (top - y) as u32,
                                    surface: None,
                                    block: index,
                                    only: None,
                                });
                                y = top;
                            }
                        }
                    }
                    for (p, entity) in &column.block_entities {
                        let state = column.block(p.0 & 15, p.1, p.2 & 15);
                        let name = &registry
                            .state(state)
                            .ok_or("Unknown block entity state")?
                            .name;
                        let tag = horizon_client::save::block_entity_data(*p, entity, name, None);
                        edit.block_entities.push(NativeBlockNbt {
                            x: p.0,
                            y: p.1,
                            z: p.2,
                            nbt: horizon_client::snbt::to_snbt(&tag),
                        });
                    }
                    if let Some(saved) = &column.saved {
                        for tag in &saved.block_entities {
                            let coord = |key| {
                                tag.get(key).and_then(|v| {
                                    if let horizon_world::nbt::Tag::Int(n) = v {
                                        Some(*n)
                                    } else {
                                        None
                                    }
                                })
                            };
                            if let (Some(x), Some(y), Some(z)) =
                                (coord("x"), coord("y"), coord("z"))
                            {
                                if !edit
                                    .block_entities
                                    .iter()
                                    .any(|b| (b.x, b.y, b.z) == (x, y, z))
                                {
                                    edit.block_entities.push(NativeBlockNbt {
                                        x,
                                        y,
                                        z,
                                        nbt: horizon_client::snbt::to_snbt(tag),
                                    });
                                }
                            }
                        }
                    }
                    Ok(edit)
                })();
                *output.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
            }),
            Box::new(move |_host| {
                if let Some(result) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    callback(result);
                }
            }),
        );
        true
    }
}
