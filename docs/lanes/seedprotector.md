# SeedProtector (hplug port)

Source: live jar `SeedProtector.jar` 1.0 (`seedprotector.*`, bunchy7s), decompiled with CFR; `plugins/SeedProtector/config.json`.
Crate: `hplug/plugins/seedprotector`. **The secret salt is not copied anywhere in this repository**: it is read at run time from
`config/hplug/seedprotector.json` or `plugins/SeedProtector/config.json` (imported on first use); with neither a random salt is
generated and saved.

## What the jar does

1. `ScramblePopulator` (added to every world on `WorldInitEvent`; Paper runs it on new chunks): `Random(salt ^ (cx << 32) ^ cz ^ worldSeed)`;
   for x, z, y over the chunk: an `*_ORE` block draws `nextDouble() < 0.1` and, on success, `nextInt(3)-1` three times; if the
   target (a neighbour in -1..1 on each axis, inside the region) is plain STONE the two blocks swap. `TALL_GRASS`, `POPPY`,
   `DANDELION`, `SUGAR_CANE` are removed with `nextDouble() < 0.2`.
2. `StructureListener` (`AsyncStructureSpawnEvent`): a structure is cancelled with probability `obscure_percentage` (0.15),
   `Random(salt ^ (cx << 32) ^ cz ^ structure.hashCode()).nextDouble()`, unless exempt (`minecraft:stronghold`) or, when
   `included_structures` is not empty, not listed. Logs `[SeedProtector] Obscured <id> at x,z`.
3. `PlayerListener.onPlayerJoin`: empty. Config keys `secret_salt, obscure_percentage, exempt_structures, included_structures`.

## Horizon

| Java | Horizon | Status |
|---|---|---|
| populator | `chunk_load(new)` queues the chunk; from the next ticks `read_columns` (WorldSurface, 368 below / 16 above) + the jar's loop over `java.util.Random` (`horizon_core::random::LegacyRandom`) + one `edit_blocks` with the final state of every changed block | done, with limits below |
| structure cancel | engine hook `chunk_generate` + the additive engine patch `NativeProtoChunk::structure_starts/retain_structures`: every start (own and references from neighbouring chunks) is kept or dropped by the same deterministic function of (salt, start chunk, structure id), so a structure disappears everywhere or nowhere | done; `structure.hashCode()` (identity-dependent in Paper) is replaced by Java's `String.hashCode` of the id |
| config | same keys | done |
| `/seedprotector` | not in the jar: a counter line (`chunks scrambled`, `structures obscured`, `active: yes/no`) for admins and tests | extra |

## Differences / honest limits

* The populator works inside one chunk: a swap target in the neighbouring chunk is skipped (Paper's region covers 3x3 chunks);
  the 1/27 of directions that leave the chunk at an edge never swap. The window read is 384 blocks around the surface height,
  so on a column whose surface is above y=304 the lowest 16-60 blocks of the world are not scrambled in that column.
* The jar's per-block random sequence is reproduced exactly for a chunk (tested against a Java program); the chunks the real
  Paper world already generated are not touched (nor are they by the jar on restart). With a different salt/seed the result is
  of course different, and Horizon's terrain is vanilla-exact so the *unscrambled* chunk equals Paper's.
* `/locate` still finds a structure whose start was dropped (engine note on `clear_structures`); strongholds are exempt by default.
* Chunks generated before the plugin is installed keep their structures and ores.

## Tests

* `cargo test -p hplug-plugin-seedprotector`: `scramble_matches_the_java_random_oracle` (two synthetic chunks, change count and checksum
  produced by `lanes/mp/mp-small1/oracle/Scramble.java` with `java.util.Random`), kinds (`_ORE`, the four plants), Java `String.hashCode`,
  and the structure decision (15% of 4000 within the binomial band, exempt/included lists, determinism).
* `hp test seedprotector`: a real server with a fixture salt: new chunks around a teleport target are scrambled
  (`/seedprotector` reports `active: yes`). Not proved by `hp test`: which blocks changed (proved by the oracle test) and that structures
  vanish (needs a structure near spawn; the decision function is unit-tested and the hook runs in every chunk generation).

## Evidence

`hp test seedprotector` 21/11/2026: `[PASS] seedprotector` (config loaded from the fixture, new chunks around a far teleport scrambled, `active: yes`).
