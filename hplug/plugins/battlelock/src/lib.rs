//! Port of BattleLock 1.8 (com.jellypudding.battleLock, AlphaAlex115): a PvP combat tag with a command lock and a
//! "combat log NPC". Behaviour is the jar's, decompiled with CFR (see docs/lanes/battlelock.md):
//!
//! * damage between two different players (also a player's arrow) tags both for `combat-tag-duration` seconds
//!   (default 15); the first tag says "You are now in combat! ..." (the jar's hard-coded text, its `messages:` block
//!   in config.yml is never read);
//! * while tagged every command except `allowed-commands` (default tell msg r me w chat c) is refused with
//!   "You cannot use commands while in combat. Time remaining: Ns";
//! * quitting while tagged leaves a villager (no AI, named like the player, Slowness 10, health of the player capped at
//!   20) at the player's spot for `combat-log-despawn-time` seconds (default 30). Killing it drops the player's
//!   inventory and records "killed"; the player's next join clears their inventory ("You have lost your items");
//! * coming back while the NPC still stands removes it and says whether they are still in combat.
//! Tag expiry is lazy, as in the jar: the "no longer in combat" line comes when something next asks.
//!
//! Additions (not in the jar): `/battlelock status|tag|untag|clearnpcs` (op level 2, console too) for admins and for
//! the one-client test harness, and the `test-kill-npc-after-ticks` config key (default off).
use horizon_world::nbt::{Compound, JavaString, Tag};
use hplug::{
    Ctx, Damage, EquipmentSlot, ItemStack, MobDeath, Plugin, TaskId, item_to_snbt, json, now_ms,
};
use std::collections::HashMap;
use std::sync::Mutex;

const RED: &str = "§c";
const GREEN: &str = "§a";
pub const MSG_TAGGED: &str = "You are now in combat! Do not log out or you will be punished!";
pub const MSG_UNTAGGED: &str = "You are no longer in combat. You may now log out safely.";
pub const MSG_LOST_OFFLINE: &str =
    "Your combat log NPC was killed while you were offline. You have lost your items.";
pub const MSG_LOST_SESSION: &str =
    "Your combat log NPC was killed whilst you were offline. You have lost your items.";
pub const TAG: &str = "battlelock_npc";
pub const DEFAULT_ALLOWED: [&str; 7] = ["tell", "msg", "r", "me", "w", "chat", "c"];

/// What the engine told us about a player while they were still online: used when they quit (a quit hears nobody).
#[derive(Clone)]
struct Snap {
    name: String,
    dim: String,
    pos: [f64; 3],
    yaw: f32,
    health: f32,
    stacks: Vec<ItemStack>,
}
struct Npc {
    entity: u32,
    dim: String,
    pos: [f64; 3],
    stacks: Vec<ItemStack>,
    despawn: Option<TaskId>,
    dying: bool,
}
#[derive(Default)]
struct State {
    tagged: HashMap<u128, u64>, // uuid -> expiry, ms (the jar's taggedPlayers)
    snaps: HashMap<u128, Snap>,
    names: HashMap<u128, String>,
    npcs: HashMap<u128, Npc>,
    by_entity: HashMap<u32, u128>,
    session: u64,
    stopping: bool,
    started: bool,
}
static ST: Mutex<Option<State>> = Mutex::new(None);
fn st<R>(f: impl FnOnce(&mut State) -> R) -> R {
    f(ST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(State::default))
}

// ---- config (config/hplug/battlelock.json mirrors config.yml's keys) ----
fn cfg_int(ctx: &Ctx, key: &str, default: i64) -> i64 {
    ctx.get(key).and_then(|v| v.as_i64()).unwrap_or(default)
}
fn tag_ms(ctx: &Ctx) -> u64 {
    (cfg_int(ctx, "combat-tag-duration", 15).max(0) as u64) * 1000
}
fn allowed_commands(ctx: &Ctx) -> Vec<String> {
    let list: Vec<String> = ctx
        .get("allowed-commands")
        .and_then(|v| v.as_array().cloned())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if list.is_empty() {
        DEFAULT_ALLOWED.iter().map(|s| s.to_string()).collect()
    } else {
        list
    }
}

// ---- the jar's CombatManager, over `State` ----
/// `isPlayerTagged`: true while the tag lives; an expired tag is dropped and the "no longer" line is returned.
pub fn is_tagged_at(
    tagged: &mut HashMap<u128, u64>,
    p: u128,
    now: u64,
) -> (bool, Option<&'static str>) {
    match tagged.get(&p).copied() {
        None => (false, None),
        Some(exp) if now > exp => {
            tagged.remove(&p);
            (false, Some(MSG_UNTAGGED))
        }
        Some(_) => (true, None),
    }
}
/// `getTimeUntilTagExpires`, whole seconds rounded down.
pub fn time_left_at(tagged: &mut HashMap<u128, u64>, p: u128, now: u64) -> u64 {
    match tagged.get(&p).copied() {
        None => 0,
        Some(exp) if now > exp => {
            tagged.remove(&p);
            0
        }
        Some(exp) => (exp - now) / 1000,
    }
}
/// `tagPlayer`: (re)starts the clock; the message is for a player who was not tagged.
pub fn tag_at(
    tagged: &mut HashMap<u128, u64>,
    p: u128,
    now: u64,
    dur_ms: u64,
) -> Vec<&'static str> {
    let mut out = vec![];
    let (was, lazy) = is_tagged_at(tagged, p, now);
    if let Some(m) = lazy {
        out.push(m);
    }
    tagged.insert(p, now + dur_ms);
    if !was {
        out.push(MSG_TAGGED);
    }
    out
}
/// Whether `command` (a typed line, with or without the slash) may run for a tagged player.
pub fn command_allowed(line: &str, allowed: &[String]) -> bool {
    let c = line
        .trim_start_matches('/')
        .split(' ')
        .next()
        .unwrap_or("")
        .to_lowercase();
    allowed.iter().any(|a| *a == c)
}

fn colour(m: &str) -> String {
    if m == MSG_UNTAGGED {
        format!("{GREEN}{m}")
    } else {
        format!("{RED}{m}")
    }
}
fn s(v: &str) -> Tag {
    Tag::String(JavaString::from(v))
}
fn npc_nbt(name: &str, health: f32, uuid: u128, session: u64) -> Compound {
    let mut c = Compound::new();
    let put = |c: &mut Compound, k: &str, v: Tag| {
        c.insert(JavaString::from(k), v);
    };
    put(&mut c, "NoAI", Tag::Byte(1));
    put(&mut c, "Silent", Tag::Byte(1));
    put(&mut c, "Invulnerable", Tag::Byte(0));
    put(&mut c, "CustomName", Tag::compound([("text", s(name))]));
    put(&mut c, "CustomNameVisible", Tag::Byte(1));
    put(&mut c, "Health", Tag::Float(health.min(20.0).to_bits()));
    put(
        &mut c,
        "active_effects",
        Tag::List(vec![Tag::compound([
            ("id", s("minecraft:slowness")),
            ("amplifier", Tag::Byte(10)),
            ("duration", Tag::Int(i32::MAX)),
            ("show_particles", Tag::Byte(0)),
            ("show_icon", Tag::Byte(0)),
        ])]),
    );
    put(
        &mut c,
        "Tags",
        Tag::List(vec![
            s(TAG),
            s(&format!("battlelock_p{uuid:032x}")),
            s(&format!("battlelock_s{session}")),
        ]),
    );
    c
}

fn say(ctx: &mut Ctx, uuid: u128, msg: &str) {
    ctx.tell(uuid, colour(msg));
}
/// Everything a player holds, as the jar's `getContents()`: 36 slots, boots..helmet, off hand.
fn collect_stacks(ctx: &Ctx, uuid: u128) -> Vec<ItemStack> {
    let mut v: Vec<ItemStack> = ctx
        .host
        .player_stacks(uuid)
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect();
    for slot in [
        EquipmentSlot::Feet,
        EquipmentSlot::Legs,
        EquipmentSlot::Chest,
        EquipmentSlot::Head,
        EquipmentSlot::OffHand,
    ] {
        if let Some(i) = ctx.equipment_of(uuid, slot) {
            v.push(i);
        }
    }
    v.retain(|i| i.count > 0 && &*i.item != "minecraft:air");
    v
}

fn snapshot(ctx: &mut Ctx) {
    let ids: Vec<u128> = st(|s| s.tagged.keys().copied().collect());
    if ids.is_empty() {
        return;
    }
    for p in ctx.online() {
        if !ids.contains(&p.uuid) {
            continue;
        }
        let stacks = collect_stacks(ctx, p.uuid);
        st(|s| {
            s.names.insert(p.uuid, p.name.clone());
            s.snaps.insert(
                p.uuid,
                Snap {
                    name: p.name.clone(),
                    dim: p.dimension.clone(),
                    pos: p.position,
                    yaw: p.yaw,
                    health: p.health,
                    stacks,
                },
            );
        });
    }
}

/// Sweeps NPCs a crashed run left in chunks: every villager tagged `battlelock_npc` of an older session.
fn sweep_old(ctx: &mut Ctx) {
    let session = st(|s| s.session);
    let mut dims: Vec<String> = ctx.online().iter().map(|o| o.dimension.clone()).collect();
    dims.sort();
    dims.dedup();
    for d in dims {
        ctx.console(format!("execute in {d} run kill @e[type=minecraft:villager,tag={TAG},tag=!battlelock_s{session}]"));
    }
}

fn create_npc(ctx: &mut Ctx, uuid: u128) -> bool {
    // Paper `createCombatLogNPC`: nothing when one already stands.
    if st(|s| s.npcs.contains_key(&uuid)) {
        return true;
    }
    let Some(snap) = st(|s| s.snaps.get(&uuid).cloned()) else {
        ctx.log(format!(
            "{uuid:032x} logged out in combat but no snapshot was taken; no NPC"
        ));
        return true;
    };
    let session = st(|s| s.session);
    let nbt = npc_nbt(&snap.name, snap.health, uuid, session);
    let Some(e) = ctx
        .host
        .summon(&snap.dim, "minecraft:villager", snap.pos, nbt)
    else {
        return false;
    };
    let ticks = (cfg_int(ctx, "combat-log-despawn-time", 30).max(0) as u64) * 20;
    let despawn = ctx.run_later(ticks, move |c| remove_npc(c, uuid, false, None));
    st(|s| {
        s.by_entity.insert(e, uuid);
        s.npcs.insert(
            uuid,
            Npc {
                entity: e,
                dim: snap.dim.clone(),
                pos: snap.pos,
                stacks: snap.stacks.clone(),
                despawn: Some(despawn),
                dying: false,
            },
        );
    });
    ctx.log(format!(
        "{} logged out during combat! Created NPC at {}, {}, {}",
        snap.name,
        snap.pos[0].floor() as i64,
        snap.pos[1].floor() as i64,
        snap.pos[2].floor() as i64
    ));
    let test_kill = cfg_int(ctx, "test-kill-npc-after-ticks", 0);
    if test_kill > 0 {
        let (dim, e2) = (snap.dim.clone(), e);
        ctx.run_later(test_kill as u64, move |c| {
            // the engine's own /kill path (death, loot, `living_death`), by id: the chunk may already be unloaded for a command
            let ok = c.host.kill_mob(&dim, e2);
            c.log(format!("test hook: killed the NPC of {uuid:032x}: {ok}"));
        });
    }
    true
}

/// `removeCombatLogNPC(playerId, died, killerName)`.
/// Removes an NPC's villager. When its owner is just rejoining, the chunk may not be loaded yet: try again
/// for ten seconds.
fn remove_body(ctx: &mut Ctx, dim: String, entity: u32, tries: u32) {
    if ctx.host.remove_mob(&dim, entity) {
        return;
    }
    if tries < 40 {
        ctx.run_later(5, move |c| remove_body(c, dim.clone(), entity, tries + 1));
    } else {
        ctx.log(format!(
            "combat log NPC {entity} in {dim} could not be removed"
        ));
    }
}

fn remove_npc(ctx: &mut Ctx, uuid: u128, died: bool, killer: Option<String>) {
    let Some(npc) = st(|s| s.npcs.remove(&uuid)) else {
        return;
    };
    st(|s| s.by_entity.remove(&npc.entity));
    if let Some(t) = npc.despawn {
        ctx.cancel(t);
    }
    let name = st(|s| s.names.get(&uuid).cloned()).unwrap_or_else(|| format!("{uuid:032x}"));
    if died {
        for stack in &npc.stacks {
            ctx.console(format!(
                "execute in {} run summon minecraft:item {:.3} {:.3} {:.3} {{PickupDelay:10s,Item:{}}}",
                npc.dim, npc.pos[0], npc.pos[1], npc.pos[2], item_to_snbt(stack)
            ));
        }
        mark_killed(ctx, uuid);
        ctx.log(format!(
            "{name}'s combat log NPC was killed{}. They have lost their items.",
            killer.map(|k| format!(" by {k}")).unwrap_or_default()
        ));
    } else {
        // the despawn path removes the villager; a kill leaves the dying body to the engine
        remove_body(ctx, npc.dim.clone(), npc.entity, 0);
    }
    ctx.log(format!(
        "{name}'s combat log NPC has been {}",
        if died { "killed" } else { "despawned" }
    ));
}

fn killed(ctx: &Ctx) -> json::Map<String, json::Value> {
    ctx.get("killed")
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}
fn mark_killed(ctx: &mut Ctx, uuid: u128) {
    let mut m = killed(ctx);
    m.insert(format!("{uuid:032x}"), json::json!(now_ms()));
    let _ = ctx.set("killed", json::Value::Object(m));
}

/// `handlePlayerReturn`.
fn player_return(ctx: &mut Ctx) {
    let Some(uuid) = ctx.player_uuid() else {
        return;
    };
    let name = ctx.try_player().map(|p| p.name.clone()).unwrap_or_default();
    st(|s| s.names.insert(uuid, name.clone()));
    if st(|s| s.npcs.contains_key(&uuid)) {
        remove_npc(ctx, uuid, false, None);
        // the jar restores the stored inventory here: it is the very inventory the player quit with
        let now = now_ms();
        let (tagged, lazy) = st(|s| is_tagged_at(&mut s.tagged, uuid, now));
        if let Some(m) = lazy {
            say(ctx, uuid, m);
        }
        if tagged {
            let left = st(|s| time_left_at(&mut s.tagged, uuid, now));
            ctx.tell(uuid, format!("{RED}Your combat log NPC has been removed. You are still in combat for {left} more seconds."));
        } else {
            ctx.tell(uuid, format!("{GREEN}Your combat log NPC has been removed. You are no longer in combat and may log out safely."));
        }
        return;
    }
    let mut k = killed(ctx);
    let key = format!("{uuid:032x}");
    if k.contains_key(&key) {
        ctx.console(format!("clear {name}"));
        untag(ctx, uuid);
        ctx.tell(uuid, format!("{RED}{MSG_LOST_OFFLINE}"));
        k.remove(&key);
        let _ = ctx.set("killed", json::Value::Object(k));
        ctx.log(format!(
            "{name} lost items due to a killed combat log NPC (previous session)."
        ));
    }
}
/// `untagPlayer`: the line is sent only when the player was tagged.
fn untag(ctx: &mut Ctx, uuid: u128) {
    if st(|s| s.tagged.remove(&uuid)).is_some() {
        say(ctx, uuid, MSG_UNTAGGED);
    }
}

fn admin(ctx: &mut Ctx, args: &hplug::Args) -> hplug::CmdResult {
    let sub = args
        .get(0)
        .map(|s| s.to_lowercase())
        .unwrap_or_else(|| "status".into());
    let target = |ctx: &Ctx| -> Result<(u128, String), String> {
        let n = args
            .get(1)
            .ok_or("Usage: /battlelock <tag|untag|status> <player>")?;
        ctx.find_online(n)
            .map(|p| (p.uuid, p.name))
            .ok_or_else(|| format!("{n} is not online"))
    };
    match sub.as_str() {
        "tag" => {
            let (u, n) = target(ctx)?;
            let (now, dur) = (now_ms(), tag_ms(ctx));
            for m in st(|s| tag_at(&mut s.tagged, u, now, dur)) {
                say(ctx, u, m);
            }
            ctx.reply(format!("{n} is tagged for {}s", dur / 1000));
        }
        "untag" => {
            let (u, n) = target(ctx)?;
            untag(ctx, u);
            ctx.reply(format!("{n} untagged"));
        }
        "status" => {
            let (u, n) = target(ctx)?;
            let now = now_ms();
            let (t, _) = st(|s| is_tagged_at(&mut s.tagged, u, now));
            let left = st(|s| time_left_at(&mut s.tagged, u, now));
            ctx.reply(format!(
                "{n}: {} ({left}s left), NPCs standing: {}",
                if t { "IN COMBAT" } else { "free" },
                st(|s| s.npcs.len())
            ));
        }
        "killafter" => {
            // test hook: NPCs made from now on are killed (`/kill`) after N ticks; 0 = off
            let n = args
                .get(1)
                .and_then(|v| v.parse::<i64>().ok())
                .ok_or("Usage: /battlelock killafter <ticks>")?;
            ctx.set("test-kill-npc-after-ticks", json::json!(n))?;
            ctx.reply(format!(
                "combat log NPCs are killed after {n} ticks (0 = never)"
            ));
        }
        "clearnpcs" => {
            let ids: Vec<u128> = st(|s| s.npcs.keys().copied().collect());
            for u in &ids {
                remove_npc(ctx, *u, false, None);
            }
            ctx.reply(format!("removed {} NPCs", ids.len()));
        }
        _ => {
            return Err(
                "Usage: /battlelock <tag|untag|status|clearnpcs|killafter> [player|ticks]".into(),
            );
        }
    }
    Ok(())
}

pub fn plugin() -> Plugin {
    Plugin::new("battlelock")
        .command("battlelock [sub:word] [player:word]", 2, admin)
        // CombatListener.onEntityDamageByEntity (MONITOR): two different players hit each other
        .on_damage(|d: &Damage| {
            if let (Some(victim), Some(attacker)) = (d.victim_player, d.attacker_player)
                && victim != attacker
            {
                let _ = d.amount;
                // this hook has no Ctx: the tag length is the value cached at the last join / every(20)
                let dur = DUR_MS.load(std::sync::atomic::Ordering::Relaxed);
                let now = now_ms();
                for p in [victim, attacker] {
                    for m in st(|s| tag_at(&mut s.tagged, p, now, dur)) {
                        d.tell(p, colour(m));
                    }
                }
            }
            false
        })
        // CommandListener.onPlayerCommand (LOWEST)
        .on_command_line(|ctx, _name, line| {
            let uuid = ctx.player_uuid()?;
            let now = now_ms();
            let (tagged, lazy) = st(|s| is_tagged_at(&mut s.tagged, uuid, now));
            if let Some(m) = lazy {
                ctx.tell(uuid, colour(m));
            }
            if !tagged || command_allowed(line, &allowed_commands(ctx)) {
                return None;
            }
            let left = st(|s| time_left_at(&mut s.tagged, uuid, now));
            Some(format!(
                "{RED}You cannot use commands while in combat. Time remaining: {left}s"
            ))
        })
        // CombatListener.onEntityDeath: the player dies -> untag; the NPC dies -> drop the items, mark killed
        .on_death(|ctx, _cause| {
            if let Some(u) = ctx.player_uuid() {
                untag(ctx, u);
            }
        })
        .on_mob_death(|ctx, d: &MobDeath| {
            if d.kind != "minecraft:villager" {
                return false;
            }
            let Some(uuid) = st(|s| s.by_entity.get(&d.entity).copied()) else {
                return false;
            };
            // processingNPCDeath: only the first death counts
            if st(|s| {
                s.npcs
                    .get_mut(&uuid)
                    .map(|n| std::mem::replace(&mut n.dying, true))
                    .unwrap_or(true)
            }) {
                return false;
            }
            let killer = d
                .attacker_player
                .and_then(|k| st(|s| s.names.get(&k).cloned()));
            remove_npc(ctx, uuid, true, killer);
            false
        })
        // PlayerListener.onPlayerQuit (MONITOR) / onPlayerJoin (MONITOR)
        .on_quit(|ctx| {
            let Some(uuid) = ctx.player_uuid() else {
                return;
            };
            if st(|s| s.stopping) {
                return;
            }
            let now = now_ms();
            let (tagged, lazy) = st(|s| is_tagged_at(&mut s.tagged, uuid, now));
            let _ = lazy; // the player is gone: nobody to tell
            if !tagged {
                st(|s| s.snaps.remove(&uuid));
                return;
            }
            // the NPC must stand before the player can log in again: summon now, a tick later only if the engine
            // refuses inside the disconnect
            if create_npc(ctx, uuid) {
                st(|s| s.snaps.remove(&uuid));
            } else {
                ctx.run_later(1, move |c| {
                    if !create_npc(c, uuid) {
                        c.log(format!(
                            "could not summon the combat log NPC of {uuid:032x}"
                        ));
                    }
                    st(|s| s.snaps.remove(&uuid));
                });
            }
        })
        .on_join(|ctx| {
            if !st(|s| std::mem::replace(&mut s.started, true)) {
                // first join of the run: new session id, drop NPCs a crash left in the chunks
                st(|s| s.session = now_ms());
            }
            DUR_MS.store(tag_ms(ctx), std::sync::atomic::Ordering::Relaxed);
            sweep_old(ctx);
            player_return(ctx);
        })
        // onDisable: removeAllCombatLogs, and a stopping server's quits make no NPC
        .on_stop(|ctx| {
            st(|s| s.stopping = true);
            let ids: Vec<u128> = st(|s| s.npcs.keys().copied().collect());
            for u in ids {
                remove_npc(ctx, u, false, None);
            }
        })
        .every(2, snapshot)
        .every(100, |ctx| {
            DUR_MS.store(tag_ms(ctx), std::sync::atomic::Ordering::Relaxed)
        })
}
static DUR_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(15_000);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_lasts_duration_then_expires_lazily() {
        let mut t = HashMap::new();
        assert_eq!(tag_at(&mut t, 1, 1_000, 15_000), vec![MSG_TAGGED]);
        // still tagged at the last millisecond, expired one later (the jar's `>`)
        assert!(is_tagged_at(&mut t, 1, 16_000).0);
        assert_eq!(is_tagged_at(&mut t, 1, 16_001), (false, Some(MSG_UNTAGGED)));
        // the second ask says nothing: the entry is gone
        assert_eq!(is_tagged_at(&mut t, 1, 16_002), (false, None));
    }
    #[test]
    fn retag_refreshes_without_a_second_message() {
        let mut t = HashMap::new();
        tag_at(&mut t, 1, 0, 15_000);
        assert!(tag_at(&mut t, 1, 10_000, 15_000).is_empty());
        assert!(is_tagged_at(&mut t, 1, 24_000).0);
    }
    #[test]
    fn time_left_rounds_down() {
        let mut t = HashMap::new();
        tag_at(&mut t, 1, 0, 15_000);
        assert_eq!(time_left_at(&mut t, 1, 0), 15);
        assert_eq!(time_left_at(&mut t, 1, 500), 14);
        assert_eq!(time_left_at(&mut t, 1, 14_999), 0);
        assert_eq!(time_left_at(&mut t, 2, 0), 0);
    }
    #[test]
    fn allowed_commands_match_first_word_lowercase() {
        let a: Vec<String> = DEFAULT_ALLOWED.iter().map(|s| s.to_string()).collect();
        assert!(command_allowed("/msg Bob hi", &a));
        assert!(command_allowed("MSG Bob", &a));
        assert!(command_allowed("me waves", &a));
        assert!(!command_allowed("/home", &a));
        assert!(!command_allowed("/tellraw @a x", &a)); // "tellraw" is not "tell"
        assert!(!command_allowed("/", &a));
    }
}
