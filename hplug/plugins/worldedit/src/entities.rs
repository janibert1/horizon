//! Bounded entity clipboard work. Imported identities are stripped on paste;
//! undo uses the identity created by this particular edit.
use super::*;
fn remove(ctx: &mut Ctx, dimension: &str, id: u32) -> bool {
    ctx.host.remove_mob(dimension, id) || ctx.host.remove_entity(dimension, id)
}
struct ButcherTask {
    uuid: u128,
    name: String,
    dimension: String,
    center: [f64; 3],
    radius: i32,
    flags: crate::butcher::Flags,
    source: VecDeque<(u32, String, [f64; 3])>,
    removed: usize,
}
static BUTCHER: Mutex<VecDeque<ButcherTask>> = Mutex::new(VecDeque::new());
pub(super) fn butcher_busy(uuid: u128) -> bool {
    BUTCHER.lock().unwrap().iter().any(|j| j.uuid == uuid)
}
pub(super) fn butcher_cancel(ctx: &mut Ctx, uuid: u128) -> bool {
    let mut tasks = BUTCHER.lock().unwrap();
    if let Some(index) = tasks.iter().position(|j| j.uuid == uuid) {
        let task = tasks.remove(index).unwrap();
        ctx.tell(
            uuid,
            format!("Killed {} mobs. Stopped: Cancelled.", task.removed),
        );
        true
    } else {
        false
    }
}
pub(super) fn butcher(ctx: &mut Ctx, args: &Args) -> Result<(), String> {
    let player = ctx.try_player().ok_or("Player required")?.clone();
    if busy(player.uuid) {
        return Err("Wait for the current edit".into());
    }
    let (mut flags, radius) = crate::butcher::Flags::parse(&args.0)?;
    for (enabled, node) in [
        (&mut flags.pets, "pets"),
        (&mut flags.npcs, "npcs"),
        (&mut flags.animals, "animals"),
        (&mut flags.golems, "golems"),
        (&mut flags.ambient, "ambient"),
        (&mut flags.tagged, "tagged"),
        (&mut flags.armor_stands, "armorstands"),
        (&mut flags.water, "water"),
    ] {
        *enabled &= has_permission(
            ctx,
            player.uuid,
            &player.name,
            &format!("worldedit.butcher.{node}"),
        );
    }
    let mut radius = i64::from(radius.unwrap_or_else(|| {
        cfg_i(ctx, &["limits", "butcher-radius", "default"], -1).clamp(-1, i32::MAX as i64) as i32
    }));
    let maximum = cfg_i(ctx, &["limits", "butcher-radius", "maximum"], -1);
    if maximum >= 0 {
        radius = if radius == -1 {
            maximum
        } else {
            radius.min(maximum)
        };
    }
    let radius = radius.min(i64::from(i32::MAX)) as i32;
    let source = ctx
        .host
        .level_entities(&player.dimension)
        .into_iter()
        .filter(|(_, kind, p)| {
            kind != "minecraft:player"
                && (radius < 0
                    || (0..3)
                        .map(|i| (p[i] - player.position[i]).powi(2))
                        .sum::<f64>()
                        <= f64::from(radius).powi(2))
        })
        .collect();
    BUTCHER.lock().unwrap().push_back(ButcherTask {
        uuid: player.uuid,
        name: player.name,
        dimension: player.dimension,
        center: player.position,
        radius,
        flags,
        source,
        removed: 0,
    });
    Ok(())
}
pub(super) fn tick_butcher(ctx: &mut Ctx) {
    let Some(mut task) = BUTCHER.lock().unwrap().pop_front() else {
        return;
    };
    let start = Instant::now();
    let _actor = hplug::audit::actor_scope(hplug::audit::Actor {
        uuid: Some(task.uuid),
        name: task.name.clone(),
        cause: "worldedit".into(),
    });
    for _ in 0..32 {
        if start.elapsed().as_micros() > 3000 {
            break;
        }
        let Some((id, kind, p)) = task.source.pop_front() else {
            ctx.tell(task.uuid, format!("Killed {} mobs.", task.removed));
            return;
        };
        let Some(data) = ctx.host.entity_nbt_in(&task.dimension, id) else {
            continue;
        };
        let info = hplug::entities::entity_info(ctx, &task.dimension, id).unwrap_or_default();
        let p = match hplug::entities::nbt_get(&data, "Pos") {
            Some(hplug::entities::Nbt::List(v)) if v.len() == 3 => {
                let mut out = p;
                for i in 0..3 {
                    if let hplug::entities::Nbt::Double(n) = v[i] {
                        out[i] = f64::from_bits(n);
                    }
                }
                out
            }
            _ => p,
        };
        if task.radius >= 0
            && (0..3).map(|i| (p[i] - task.center[i]).powi(2)).sum::<f64>()
                > f64::from(task.radius).powi(2)
        {
            continue;
        }
        if !task.flags.allows(crate::butcher::Creature {
            kind: &kind,
            living: hplug::entities::nbt_get(&data, "Health").is_some()
                || kind == "minecraft:armor_stand",
            tamed: info.tamed,
            named: info.named,
            breedable: info.breedable,
        }) {
            continue;
        }
        let p = p.map(|n| n.floor() as i32);
        if !hplug_plugin_claims::may_build(ctx, task.uuid, &task.dimension, p)
            || !ctx
                .host
                .may_build(task.uuid, &task.name, &task.dimension, p, "damage")
            || !BUILD_CHECK
                .get()
                .is_none_or(|f| f(ctx, task.uuid, &task.name, &task.dimension, p, "break"))
        {
            continue;
        }
        if remove(ctx, &task.dimension, id) {
            task.removed += 1;
        }
    }
    BUTCHER.lock().unwrap().push_back(task);
}
#[derive(Clone)]
pub(super) struct EntityDelta {
    pub uuid: u128,
    pub id: u32,
    pub position: [f64; 3],
    pub nbt: crate::nbt::Nbt,
    pub created: bool,
}
pub(super) enum EntityWork {
    Copy {
        source: VecDeque<(u32, String, [f64; 3])>,
        cut: bool,
    },
    Paste {
        clip: Arc<Clipboard>,
        origin: Pos,
        at: usize,
    },
    History {
        changes: Arc<Vec<EntityDelta>>,
        at: usize,
    },
}
fn native_tag(value: crate::nbt::Nbt) -> Result<horizon_world::nbt::Compound, String> {
    let (tag, _) = horizon_world::nbt::parse_snbt(&value.snbt()).map_err(err)?;
    if let horizon_world::nbt::Tag::Compound(m) = tag {
        Ok(m)
    } else {
        Err("Entity compound required".into())
    }
}
fn codec_tag(tag: horizon_world::nbt::Tag) -> Result<crate::nbt::Nbt, String> {
    let bytes = horizon_world::nbt::write_named(
        &horizon_world::nbt::NamedTag {
            name: "".into(),
            tag,
        },
        Default::default(),
    )
    .map_err(err)?;
    crate::nbt::read(&bytes).map(|(_, tag)| tag)
}
fn position_set(data: &mut crate::nbt::Nbt, p: [f64; 3]) {
    if let crate::nbt::Nbt::Compound(m) = data {
        m.insert(
            "Pos".into(),
            crate::nbt::Nbt::List(6, p.map(|v| crate::nbt::Nbt::Double(v.to_bits())).to_vec()),
        );
    }
}
fn strip_uuid(data: &mut crate::nbt::Nbt) {
    if let crate::nbt::Nbt::Compound(m) = data {
        for key in ["UUID", "UUIDMost", "UUIDLeast"] {
            m.remove(key);
        }
        if let Some(crate::nbt::Nbt::List(_, list)) = m.get_mut("Passengers") {
            for child in list {
                strip_uuid(child);
            }
        }
    }
}
fn saved_uuid(data: &horizon_world::nbt::Compound) -> Option<u128> {
    use hplug::entities::{Nbt, nbt_get, nbt_i64};
    if let Some(Nbt::IntArray(words)) = nbt_get(data, "UUID") {
        let words: &[i32; 4] = words.as_slice().try_into().ok()?;
        return Some(
            words
                .iter()
                .fold(0u128, |u, n| (u << 32) | u128::from(*n as u32)),
        );
    }
    Some(
        ((nbt_i64(data, "UUIDMost")? as u64 as u128) << 64)
            | (nbt_i64(data, "UUIDLeast")? as u64 as u128),
    )
}
fn spawn(
    ctx: &mut Ctx,
    j: &Job,
    data: &crate::nbt::Nbt,
    position: [f64; 3],
    uuid: u128,
) -> Option<EntityDelta> {
    if !may_edit(ctx, j, position.map(|v| v.floor() as i32), "place") {
        return None;
    }
    let kind = data.get("id")?.string()?.to_owned();
    if kind == "minecraft:player" {
        return None;
    }
    let mut nbt = data.clone();
    strip_uuid(&mut nbt);
    position_set(&mut nbt, position);
    let compound = native_tag(nbt.clone()).ok()?;
    let id = ctx
        .host
        .summon_with_uuid(&j.dimension, &kind, position, compound, uuid)?;
    Some(EntityDelta {
        uuid,
        id,
        position,
        nbt,
        created: true,
    })
}
pub(super) fn tick_entities(ctx: &mut Ctx, j: &mut Job) -> bool {
    let Some(mut work) = j.entity_work.take() else {
        return true;
    };
    let start = Instant::now();
    let _actor = hplug::audit::actor_scope(hplug::audit::Actor {
        uuid: Some(j.uuid),
        name: j.name.clone(),
        cause: "worldedit".into(),
    });
    for _ in 0..32 {
        if start.elapsed().as_micros() > 3000 {
            break;
        }
        match &mut work {
            EntityWork::Copy { source, cut } => {
                let Some((id, kind, position)) = source.pop_front() else {
                    return true;
                };
                let Some(mut compound) = ctx.host.entity_nbt_in(&j.dimension, id) else {
                    j.skipped += 1;
                    continue;
                };
                let Some(uuid) = saved_uuid(&compound) else {
                    j.skipped += 1;
                    continue;
                };
                compound.insert(
                    "id".into(),
                    horizon_world::nbt::Tag::String(kind.as_str().into()),
                );
                let Ok(original) = codec_tag(horizon_world::nbt::Tag::Compound(compound)) else {
                    j.skipped += 1;
                    continue;
                };
                let mut data = original.clone();
                let (lo, _) = j.region.bounds();
                position_set(
                    &mut data,
                    std::array::from_fn(|i| position[i] - f64::from(lo[i])),
                );
                if let Some(clip) = &mut j.clip {
                    clip.entities.push(data);
                }
                if *cut {
                    if may_edit(ctx, j, position.map(|v| v.floor() as i32), "break")
                        && remove(ctx, &j.dimension, id)
                    {
                        j.entities.push(EntityDelta {
                            uuid,
                            id,
                            position,
                            nbt: original,
                            created: false,
                        });
                    } else {
                        j.skipped += 1;
                    }
                }
            }
            EntityWork::Paste { clip, origin, at } => {
                let Some(data) = clip.entities.get(*at) else {
                    return true;
                };
                *at += 1;
                let Ok(p) = schematic::entity_position(data) else {
                    j.skipped += 1;
                    continue;
                };
                let p = std::array::from_fn(|i| {
                    p[i] + f64::from(origin[i]) + f64::from(clip.offset[i])
                });
                if let Some(delta) = spawn(ctx, j, data, p, uuid::Uuid::new_v4().as_u128()) {
                    j.entities.push(delta);
                } else {
                    j.skipped += 1;
                }
            }
            EntityWork::History { changes, at } => {
                let Some(old) = changes
                    .len()
                    .checked_sub(*at + 1)
                    .and_then(|i| changes.get(i))
                else {
                    return true;
                };
                *at += 1;
                if old.created {
                    let same = ctx
                        .host
                        .entity_nbt_in(&j.dimension, old.id)
                        .and_then(|data| saved_uuid(&data))
                        == Some(old.uuid);
                    if same
                        && may_edit(ctx, j, old.position.map(|v| v.floor() as i32), "break")
                        && remove(ctx, &j.dimension, old.id)
                    {
                        let mut delta = old.clone();
                        delta.created = false;
                        j.entities.push(delta);
                    } else {
                        j.skipped += 1;
                    }
                } else if let Some(delta) = spawn(ctx, j, &old.nbt, old.position, old.uuid) {
                    j.entities.push(delta);
                } else {
                    j.skipped += 1;
                }
            }
        }
    }
    j.entity_work = Some(work);
    false
}
