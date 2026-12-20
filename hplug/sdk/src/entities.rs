//! Entity life cycle hooks for plugins (lane mp-g4a: LoadGuard, ClearLagg, VeinMiner): `entity_join_level`,
//! `entity_leave_level` and `entity_breed` as `Plugin::on_entity_join / on_entity_leave / on_entity_breed`.
//! Listing a level's entities is `Host::level_entities(dimension)` (id, kind, position) + `Host::levels()`.
//! Paper: `EntitySpawnEvent`/`CreatureSpawnEvent` (join, cancel = keep out), `EntityRemoveEvent`, `EntityBreedEvent`.
use super::Ctx;

/// An entity joined a level. `loaded_from_disk` is true for one that comes back with its chunk (Paper fires
/// no spawn event for those), false for a fresh one (spawn, drop, `/summon`, portal arrival).
pub struct EntityJoin<'a> {
    pub dimension: &'a str,
    pub entity: u32,
    /// `minecraft:cow`, `minecraft:item`, ...
    pub kind: &'a str,
    pub pos: [f64; 3],
    pub loaded_from_disk: bool,
}
pub(crate) type JoinFn = Box<dyn Fn(&mut Ctx, &EntityJoin) -> bool + Send + Sync>;
pub(crate) type LeaveFn = Box<dyn Fn(&mut Ctx, &str, u32, &str) + Send + Sync>;
pub(crate) type BreedFn = Box<dyn Fn(&mut Ctx, u32, u32, Option<u32>) + Send + Sync>;

/// A player's chat message, for [`crate::Plugin::on_chat_decorate`] (host-less: keep your own state in a static).
pub struct ChatDecorate<'a> {
    pub player: u128,
    pub name: &'a str,
    pub message: &'a str,
}
pub(crate) type DecorateFn =
    Box<dyn Fn(&ChatDecorate) -> Option<horizon_client::mod_api::Text> + Send + Sync>;

#[derive(Default)]
pub(crate) struct Handlers {
    pub join: Vec<JoinFn>,
    pub leave: Vec<LeaveFn>,
    pub breed: Vec<BreedFn>,
    pub decorate: Vec<DecorateFn>,
}

pub use horizon_world::nbt::{Compound as NbtCompound, Tag as Nbt};

/// Read a string tag of an entity compound (`Host::entity_nbt_in`).
pub fn nbt_str(c: &NbtCompound, key: &str) -> Option<String> {
    match c.get(&horizon_world::nbt::JavaString::from(key))? {
        Nbt::String(s) => Some(s.to_string_lossy()),
        _ => None,
    }
}
/// Read a byte/short/int/long tag of an entity compound.
pub fn nbt_i64(c: &NbtCompound, key: &str) -> Option<i64> {
    match c.get(&horizon_world::nbt::JavaString::from(key))? {
        Nbt::Byte(v) => Some(i64::from(*v)),
        Nbt::Short(v) => Some(i64::from(*v)),
        Nbt::Int(v) => Some(i64::from(*v)),
        Nbt::Long(v) => Some(*v),
        _ => None,
    }
}
/// A tag of an entity compound, by key.
pub fn nbt_get<'a>(c: &'a NbtCompound, key: &str) -> Option<&'a Nbt> {
    c.get(&horizon_world::nbt::JavaString::from(key))
}

/// What the clean-up plugins want to know about one entity (Paper: `Entity#getCustomName`, `Ageable#isAdult`,
/// `Tameable#isTamed`, `LivingEntity#isLeashed`, `Item#getItemStack`, `Entity#getScoreboardTags`).
#[derive(Clone, Debug, Default)]
pub struct EntityInfo {
    pub named: bool,
    pub baby: bool,
    pub breedable: bool,
    pub in_love: bool,
    pub leashed: bool,
    pub tamed: bool,
    pub tags: Vec<String>,
    /// Dropped item: `(item id, count)`; `age` is its `Age` in ticks.
    pub item: Option<(String, u32)>,
    pub age: i64,
    /// `PersistenceRequired`
    pub persistent: bool,
}

/// Read an entity's data (`Host::entity_nbt_in`): None when it is gone or is not in an open level.
pub fn entity_info(ctx: &mut Ctx, dimension: &str, id: u32) -> Option<EntityInfo> {
    let c = ctx.host.entity_nbt_in(dimension, id)?;
    let mut i = EntityInfo {
        named: nbt_get(&c, "CustomName").is_some(),
        ..Default::default()
    };
    let age = nbt_i64(&c, "Age").unwrap_or(0);
    i.age = age;
    i.breedable = nbt_get(&c, "InLove").is_some() && nbt_get(&c, "Age").is_some();
    i.baby = i.breedable && age < 0;
    i.in_love = nbt_i64(&c, "InLove").unwrap_or(0) > 0;
    i.leashed = nbt_get(&c, "leash").is_some() || nbt_get(&c, "Leash").is_some();
    i.tamed = nbt_get(&c, "Owner").is_some() || nbt_get(&c, "owner").is_some();
    i.persistent = nbt_i64(&c, "PersistenceRequired").unwrap_or(0) != 0;
    if let Some(Nbt::List(t)) = nbt_get(&c, "Tags") {
        i.tags = t
            .iter()
            .filter_map(|t| {
                if let Nbt::String(s) = t {
                    Some(s.to_string_lossy())
                } else {
                    None
                }
            })
            .collect();
    }
    if let Some(Nbt::Compound(it)) = nbt_get(&c, "Item") {
        let id = nbt_str(it, "id").unwrap_or_default();
        let n = nbt_i64(it, "count")
            .or_else(|| nbt_i64(it, "Count"))
            .unwrap_or(1)
            .max(0) as u32;
        i.item = Some((id, n));
    }
    Some(i)
}
