//! Authoritative audit context; the observer bus lives below gameplay so resident writes can report it.
use super::*;
use horizon_client::{
    audit::{self, BlockSnapshot, Event, Mutation},
    save,
};

impl Game<'_> {
    pub(super) fn audit_scope(&self) -> Option<audit::Scope> {
        if !audit::enabled() || !self.native_authoritative() {
            return None;
        }
        let registry = self.pack.assets.registry;
        let mut actor = audit::current_actor();
        if let Some(uuid) = self.lan_acting_uuid.filter(|_| actor.cause.is_empty()) {
            actor.uuid = Some(uuid);
            actor.name = self.lan_acting_name.clone().unwrap_or_default();
        }
        if actor.name.is_empty() {
            actor.name = "#environment".into();
        }
        Some(audit::scope(
            self.dim.id(),
            actor,
            Arc::new(move |world, pos, state| {
                let state = registry.state(BlockStateId(state));
                let name = state.map_or("minecraft:air", |s| s.name.as_str());
                let properties = state
                    .map(|s| {
                        s.properties
                            .iter()
                            .map(|(k, v)| format!("{k}={v}"))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let text = if properties.is_empty() {
                    name.into()
                } else {
                    format!("{name}[{}]", properties.join(","))
                };
                let key = (pos[0], pos[1], pos[2]);
                let nbt = world
                    .block_entities
                    .get(&key)
                    .filter(|e| e.fits(name))
                    .map(|e| {
                        let mut tag = save::block_entity_data(key, e, name, world.block_lock(key));
                        if let horizon_world::nbt::Tag::Compound(map) = &mut tag {
                            if let Some(custom) = world.block_names.get(&key) {
                                map.entry("CustomName".into())
                                    .or_insert_with(|| custom.clone());
                            }
                            if let Some(rolled) = world
                                .chunks
                                .get(&(key.0 >> 4, key.2 >> 4))
                                .and_then(|c| c.saved.as_ref())
                                .and_then(|s| s.rolled_loot.iter().find(|r| r.pos == key))
                            {
                                rolled.restore(map);
                            }
                        }
                        horizon_client::snbt::to_snbt(&tag)
                    });
                BlockSnapshot { state: text, nbt }
            }),
        ))
    }
    pub(super) fn audit_slot(
        &self,
        pos: [i32; 3],
        slot: usize,
        before: &Option<ItemStack>,
        after: &Option<ItemStack>,
        cause: &str,
    ) {
        if !audit::enabled() || !self.native_authoritative() || before == after {
            return;
        }
        let stack = |s: &Option<ItemStack>| {
            s.as_ref()
                .map(|s| horizon_client::snbt::to_snbt(&save::item_to_nbt(s)))
        };
        let mut actor = audit::current_actor();
        if actor.uuid.is_none() {
            actor.name = format!("#{cause}");
        }
        actor.cause = cause.into();
        audit::emit(Event {
            dimension: self.dim.id().into(),
            pos,
            actor,
            mutation: Mutation::Container {
                slot,
                before: stack(before),
                after: stack(after),
            },
        });
    }
    pub(super) fn audit_item(&mut self, stack: &ItemStack, amount: u32, picked_up: bool) {
        if !audit::enabled() || !self.native_authoritative() || amount == 0 {
            return;
        }
        let Some(p) = self.player.as_ref() else {
            return;
        };
        let pos = [
            p.position.x.floor() as i32,
            p.position.y.floor() as i32,
            p.position.z.floor() as i32,
        ];
        let actor = audit::Actor {
            uuid: Some(self.native_acting_id()),
            name: self.lan_acting_name.clone().unwrap_or_default(),
            cause: "item".into(),
        };
        let stack = ItemStack {
            count: amount,
            ..stack.clone()
        };
        audit::emit(Event {
            dimension: self.dim.id().into(),
            pos,
            actor,
            mutation: Mutation::Item {
                picked_up,
                stack: horizon_client::snbt::to_snbt(&save::item_to_nbt(&stack)),
                amount,
            },
        });
    }
    pub(super) fn audit_mob_placed(&mut self, id: u32) {
        if !audit::enabled() || !self.native_authoritative() {
            return;
        }
        let Some(index) = self.mobs.iter().position(|m| m.id == id) else {
            return;
        };
        let m = &self.mobs[index];
        let pos = [
            m.position.x.floor() as i32,
            m.position.y.floor() as i32,
            m.position.z.floor() as i32,
        ];
        let kind = m.kind.id.to_string();
        let tag = self.mob_tree_nbt(index);
        let uuid = self.uuid_for(id);
        audit::emit(Event {
            dimension: self.dim.id().into(),
            pos,
            actor: audit::current_actor(),
            mutation: Mutation::EntityPlaced {
                kind,
                uuid: format!("{:032x}", horizon_client::lan::playerdata::ints_uuid(uuid)),
                nbt: horizon_client::snbt::to_snbt(&tag),
            },
        });
    }
    pub(super) fn audit_mob_death(&mut self, m: &Mob) {
        if !audit::enabled() || !self.native_authoritative() {
            return;
        }
        let uuid = self.uuid_for(m.id);
        let mut alive = m.clone();
        alive.health = horizon_client::mobs::finalize::max_health(m);
        alive.death_time = 0;
        alive.removed = false;
        let tag = horizon_client::entity_nbt::mob_to_nbt(
            &alive,
            uuid,
            self.persist.raw.get(&m.id),
            Some(self.pack.assets.registry),
            |_| None,
        );
        let mut actor = audit::current_actor();
        let killer = self.last_hurt_by_player.get(&m.id).copied();
        if let Some(uuid) = killer.and_then(|conn| self.killer_uuid(conn)) {
            if actor.uuid != Some(uuid) {
                actor.name.clear();
            }
            actor.uuid = Some(uuid);
        }
        if actor.name.is_empty() && actor.uuid.is_none() {
            actor.name = "#environment".into();
        }
        audit::emit(Event {
            dimension: self.dim.id().into(),
            pos: [
                m.position.x.floor() as i32,
                m.position.y.floor() as i32,
                m.position.z.floor() as i32,
            ],
            actor,
            mutation: Mutation::EntityKilled {
                kind: m.kind.id.to_string(),
                uuid: format!("{:032x}", horizon_client::lan::playerdata::ints_uuid(uuid)),
                nbt: horizon_client::snbt::to_snbt(&tag),
            },
        });
    }
}

#[allow(dead_code, reason = "native audit services")]
impl Game<'_> {
    /// Exact slots at one physical block, no double-chest aggregation. Authoritative loaded levels only.
    pub(super) fn native_audit_container(
        &mut self,
        dimension: &str,
        pos: [i32; 3],
    ) -> Option<Vec<Option<ItemStack>>> {
        self.npc_in_level(dimension, |g| {
            if !g.native_authoritative() {
                return None;
            }
            let e = g.world.block_entities.get(&(pos[0], pos[1], pos[2]))?;
            Some(e.slots().to_vec())
        })
        .flatten()
    }
    /// Compare-and-set one slot; refuses conflicts instead of duplicating items during rollback.
    pub(super) fn native_audit_replace_slot(
        &mut self,
        dimension: &str,
        pos: [i32; 3],
        slot: usize,
        expected: &Option<ItemStack>,
        replacement: &Option<ItemStack>,
    ) -> bool {
        self.npc_in_level(dimension, |g| {
            if !g.native_authoritative() {
                return false;
            }
            let key = (pos[0], pos[1], pos[2]);
            let Some(target) = g
                .world
                .block_entities
                .get_mut(&key)
                .and_then(|e| e.slots_mut().get_mut(slot))
            else {
                return false;
            };
            if target != expected {
                return false;
            }
            *target = replacement.clone();
            g.container_changed(key);
            g.audit_slot(pos, slot, expected, replacement, "plugin");
            true
        })
        .unwrap_or(false)
    }
    /// Compare the whole physical container before replacing it; no partial inventory transaction.
    pub(super) fn native_audit_replace_container(
        &mut self,
        dimension: &str,
        pos: [i32; 3],
        expected: &[Option<ItemStack>],
        replacement: &[Option<ItemStack>],
    ) -> bool {
        self.npc_in_level(dimension, |g| {
            if !g.native_authoritative() {
                return false;
            }
            let key = (pos[0], pos[1], pos[2]);
            let Some(entity) = g.world.block_entities.get_mut(&key) else {
                return false;
            };
            let slots = entity.slots_mut();
            if slots != expected || slots.len() != replacement.len() {
                return false;
            }
            slots.clone_from_slice(replacement);
            g.container_changed(key);
            for (slot, (before, after)) in expected.iter().zip(replacement).enumerate() {
                g.audit_slot(pos, slot, before, after, "plugin");
            }
            true
        })
        .unwrap_or(false)
    }
}

impl Game<'_> {
    /// Sends one viewer a client-only state, or the current real state for None.
    /// Never mutates the world. Refuses unloaded blocks and viewers in another dimension.
    /// @API:audit_preview_block@.
    pub(super) fn native_audit_preview_block(
        &mut self,
        player: u128,
        dimension: &str,
        pos: [i32; 3],
        state: Option<&str>,
    ) -> bool {
        if dimension != self.dim.id() {
            return self.npc_in_level(dimension, |g| g.native_audit_preview_block(player, dimension, pos, state)).unwrap_or(false);
        }
        if !self.native_authoritative() || !self.world.loaded(pos[0], pos[2]) {
            return false;
        }
        let here = self.lan_acting_uuid == Some(player) || self.lan.as_ref().is_some_and(|h| h.hub.guests.iter().any(|g| g.uuid == player && g.dimension == dimension));
        if !here { return false; }
        let state = match state {
            None => self.world.block(pos[0], pos[1], pos[2]),
            Some(text) => {
                let mut reader = horizon_client::command::Reader::new(text);
                let Ok(input) = horizon_client::command::block::parse(&mut reader, &self.ui.registries, false) else { return false; };
                if reader.can_read() || input.nbt.is_some() { return false; }
                let Ok(state) = self.block_state(&input) else { return false; };
                state
            }
        };
        self.native_send(player, horizon_protocol::packets::play::Clientbound::BlockUpdate(horizon_protocol::packets::play::BlockUpdate { pos, state: state.0 as i32 }))
    }
}
