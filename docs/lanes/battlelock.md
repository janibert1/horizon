# BattleLock (hplug port)

Source: live jar `BattleLock.jar` 1.8 (`com.jellypudding.battleLock`, AlphaAlex115), decompiled with CFR; config
`plugins/BattleLock/config.yml` read over ssh. Crate: `hplug/plugins/battlelock`. Data: `config/hplug/battlelock.json`
(config.yml's keys, plus `killed`: the jar's `playerdata/<uuid>.yml` records).

## What the jar does and where it is on Horizon

| Java feature | Horizon | Status |
|---|---|---|
| `EntityDamageByEntityEvent` (MONITOR): two different players, or a player's projectile, tag both for `combat-tag-duration` s (15) | `Plugin::on_damage` (`attacker_player` / `victim_player` from hplug's entity-id table); tag length cached from the config | done; fires before the hit lands, so a hit another plugin cancels afterwards still tags |
| first tag says "You are now in combat! Do not log out or you will be punished!" (red); expiry says "You are no longer in combat. You may now log out safely." (green) | same texts. Expiry is lazy exactly as in the jar: the line comes when something asks (a command, a quit, a return) | done |
| `PlayerCommandPreprocessEvent` (LOWEST): tagged players may only use `allowed-commands` (default tell msg r me w chat c; an empty list falls back to that default); else "You cannot use commands while in combat. Time remaining: Ns" | `Plugin::on_command_line` | done |
| `PlayerQuitEvent` while tagged: a villager "combat log NPC" at the player's spot (no AI, silent, named like the player, health = player's capped at 20, Slowness 10, not invulnerable) for `combat-log-despawn-time` s (30) | `on_quit` summons it one tick later (`Host::summon`, NBT `NoAI`, `CustomName`, `Health`, `active_effects`). A quit hears nobody (the player is already gone), so a snapshot of position, health and inventory (36 slots, armor, off hand) is taken every 2 ticks while a player is tagged | done |
| NPC killed: the stored inventory drops at the NPC, the player is marked `killed`; Discord line when DiscordRelay is loaded | `on_mob_death` (`living_death`): items are `summon`ed as item entities, `killed` stored; killer name logged. No Discord relay (no such plugin on Horizon) | done / Discord not ported |
| player returns (`PlayerJoinEvent`): NPC still standing -> removed, "Your combat log NPC has been removed. You are still in combat for N more seconds." (red) or "... You are no longer in combat and may log out safely." (green); NPC killed earlier -> inventory cleared, untagged, "Your combat log NPC was killed while you were offline. You have lost your items." | `on_join`; clearing is `/clear <name>` on the console | done |
| player dies -> untagged | `on_death` | done |
| `onDisable`: all NPCs removed; a stopping server's logouts make none | `on_stop` (hook `server_stopping`) removes them and ignores quits during the stop | done |
| leftover NPCs of a crashed run | every NPC carries tags `battlelock_npc`, `battlelock_p<uuid>`, `battlelock_s<session>`; the first join sweeps older sessions with `kill @e[...]` | extra (the jar relies on Paper persistence + `onDisable`) |
| the config's `messages:` block | not read by the jar either (its texts are hard coded): same here | same |
| bStats, DiscordRelay API | not ported | n/a |

Additions (not in the jar): `/battlelock status|tag|untag|clearnpcs|killafter` (op level 2, console too) for admins and
because the one-client test harness cannot hit another player; config key `test-kill-npc-after-ticks` (default off).

## Differences to know

* The jar restores `player.getInventory().setContents(stored)` when the player comes back while the NPC still stands. On
  Horizon the player's saved inventory is the very inventory that was stored, so nothing is restored.
* Damage by another plugin that is cancelled later still tags here (`on_damage` runs before the damage is applied; the jar
  listened at MONITOR with `ignoreCancelled`).
* `getKiller()` on the NPC: the killer name comes from the engine's last attacker; arrows count as the shooter only where the
  engine names one.
* The villager's persistence in chunks is the engine's: a kill-switch at stop (`on_stop`) and the session sweep keep it clean.

## Tests

* `cargo test -p hplug-plugin-battlelock`: tag expiry (the jar's `>` comparison), lazy untag, re-tag without a second
  message, rounding of the time left, allowed-command matching (`tellraw` is not `tell`).
* `hp test battlelock` (5 scripts, 16 assertions + negative controls): the command lock with its message and the allowed commands
  (`expect-none` controls), lazy expiry; a quit while tagged leaves the NPC, the quick return removes it with "Your combat log NPC has been
  removed. You are still in combat for N more seconds." and the inventory is kept; with a second client (`Other`) keeping the server ticking the NPC is
  killed by the engine (`Host::kill_mob`, the `/kill` path: death hook, drops summoned, `killed` stored) and the returning player gets "Your combat log NPC
  was killed while you were offline. You have lost your items." and an emptied inventory (`/clear` reports nothing left).
  They do **not** prove: the damage path itself (PvP needs two players; tags come from the admin command), arrows, the item drops' contents (the server log
  line "NPC was killed. They have lost their items." and the summon commands are in the log, not asserted by the script), and Discord.

## Evidence

`HP_ONLY=... scripts/nc_hp.sh hp test battlelock villagerlogger antiseedcracker` on 21/11/2026 (fast profile, HP_JOBS=1, scratch homes):
`[PASS] battlelock`. Engine notes found while testing: the harness prints chat as translation keys (`commands.list.players`,
`commands.execute.conditional.pass`), and a quit-time summon must happen inside the quit hook (a one-tick delay lost the race with a fast re-login).
