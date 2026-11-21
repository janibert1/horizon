# VillagerLogger (hplug port)

Source: live jar `VillagerLogger.jar` 1.0 (`nl.jdries.villagerlogger`, Jan's own plugin), decompiled with CFR; live data
`plugins/VillagerLogger/deaths.json` (293 records, 189 with trades, none restored yet). Crate:
`hplug/plugins/villagerlogger`. Data: `config/hplug/villagerlogger/deaths.json`, imported from
`plugins/VillagerLogger/deaths.json` when ours does not exist.

| Java feature | Horizon | Status |
|---|---|---|
| `EntityDeathEvent` (MONITOR) of a villager with a player killer: record `id, killerName, timestamp, world, x y z yaw pitch, profession, villagerType, villagerLevel, villagerExperience, adult, customName, recipes[ingredients, result, uses, maxUses, experienceReward, priceMultiplier, specialPrice, demand, villagerExperience, ignoreDiscounts], restored`, saved at once to `deaths.json` (pretty JSON array) | `on_mob_death` (`living_death`, before the loot): the dying villager's saved data is read with `Host::entity_nbt` (`/data get entity`), the record is built from it, saved with the same field names (write-then-rename). The killer is the engine's last attacker; if it names none there, `on_loot` (`player`) completes the record | done |
| items in a record are Java-serialized Bukkit stacks (base64) | read by `javaser.rs` (a minimal Java serialization reader: `Wrapper`, `ImmutableMap$SerializedForm`, `Integer`, `LinkedHashMap` of component texts) -> SNBT items. New records store SNBT texts in the same fields | done: all 293 live records decode and build valid villager data (`live_file_items_all_decode`, 0 notes) |
| new field `nbt` | not in the jar: the dying villager's whole saved data (SNBT), used first when restoring (gossip, brain-less memory, everything the jar's fields cannot carry) | extra |
| `/vill <player> <time>` (`villagerlogger.restore`, default op -> op level 2): usage, time parser `^(\d+)([smhd])$`, "No unrestored villager kills found for P in the last T.", "Restoring N villager(s)...", "Restored N villager(s) killed by P in the last T." (+ "(F failed - check console)") | `/vill` with the same texts and colours; selection by killer (case-insensitive), `timestamp >= now - T`, not restored | done |
| restore spawns a villager with profession (unknown -> NONE), type (unknown -> PLAINS), level clamped 1..5, experience, baby, custom name, the saved trades | `Host::summon("minecraft:villager", pos, nbt)` with `VillagerData`, `Xp`, `Age`, `CustomName`, `Offers.Recipes[buy, buyB, sell, uses, maxUses, rewardExp, specialPrice, demand, priceMultiplier, xp]`; `ignoreDiscounts` has no vanilla field | done (`ignoreDiscounts` dropped) |
| `loc.getChunk().load(true)` | Horizon summons only into loaded chunks: otherwise `forceload add`, summon 10 ticks later, `forceload remove`; the late result is reported to the sender by a second line | differs in the message (an extra "(N more in unloaded chunks, loading)") |
| tab completion of the time (1h 6h 12h 1d 7d 30m) | not available (usage kinds only) | gap |
| `restored` set after a successful spawn | same | done |

## Differences

* World names in records stay Paper's (`world`, `world_nether`, `world_the_end`) so the file stays readable by the jar.
* The killer of a villager killed by an arrow or an indirect hit depends on what the engine names as the last attacker.

## Tests

* `cargo test -p hplug-plugin-villagerlogger`: the Java-serialization reader on two real stacks (24 paper; a bow with Power I
  components), the time parser, the selection filter, rebuilding villager data (level clamp, baby, trades), unknown
  profession/type fallbacks, and a record built from villager NBT. `VL_LIVE_DEATHS=<deaths.json> cargo test ... -- --ignored`
  decodes every record of the real file (293 records, 0 problems on 20/11/2026).
* `hp test villagerlogger`: summon a villager with trades, kill it as a player (`/damage ... by Tester`), see the record,
  `/vill` brings it back with the same trades (`execute if entity ... nbt={Offers...}`); negative controls: a `/kill` has no
  killer -> no record, a second `/vill` finds nothing; `test2.script` restores two records of the live file's shape (Java
  stacks), one in a chunk nobody loaded.
  Not proved: arrows/indirect kills, and the chunk-force-load report line.

## Evidence

`hp test villagerlogger` 21/11/2026: `[PASS] villagerlogger` (2 scripts, 22 assertions): the player-killed villager is recorded, `/vill Tester 1h`
restores it alive with level 2, Xp 15, the librarian profession and the trade (`maxUses 7, uses 2`), a second `/vill` finds nothing, `/kill` leaves no record;
the live-file-shaped records (Java-serialized items) restore, the far one through the force-load path ("Restored villager ... (chunk was force-loaded)" in the log).
Found while testing: a villager saved at its death must be restored with `Health` reset and the death state removed, or it dies again at once.
