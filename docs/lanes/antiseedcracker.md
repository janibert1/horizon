# AntiSeedCracker (hplug port) - verdict and evidence

Source: live jar `AntiSeedCracker.jar` 3.5.0.2 (`me.sunsetrqsv.antiseedcracker`, SunsetRQ7_; PacketEvents shaded in), own classes decompiled with CFR;
live `plugins/AntiSeedCracker/config.yml`. Crate: `hplug/plugins/antiseedcracker`.

## Does Horizon protect equivalently without the plugin? **No.** Evidence from the engine source (read 19/11/2026):

* **Hashed seed**: `crates/horizon-client/src/lan/hub/spawn_info.rs` put `horizon_core::biome::obfuscate_seed(self.config.seed)` - the real vanilla
  SHA-256 hash of the seed - in the login, respawn and level-change packets (`CommonPlayerSpawnInfo.seed`) of every player. That hash is what
  seed-cracking tools use to verify a candidate seed. The jar replaces it per player with a random number rotated every minute.
* `/seed`, `/locate`, eyes of ender, End spikes, End city glass, treasure map markers: all vanilla (`/seed` prints the seed, `/locate` and the eye point at real
  structures).
* Structure placement and world generation are vanilla-exact (that is Horizon's point), so everything that leaks the seed in vanilla leaks it here.
SeedProtector (separate lane) adds a different layer (ore/plant scrambling, structure dropping).

## What was implemented (engine patches are additive, defaults unchanged)

| jar protection | Horizon | Status |
|---|---|---|
| JOIN_GAME / RESPAWN fake hashed seed, per player, `SeedRotationTask` every `interval_seconds` (>= 30) | engine `lan::hashed_seed` provider (one call site, `Hub::spawn_info`, covers login, respawn and travel) + `hplug::set_hashed_seed_provider`; random seed from `/dev/urandom`; rotation every interval | done |
| `/seed`, `/getseed`, `/worldseed`, `extra_blocked_commands` (seedcracker, seedfind, worldseedinfo), `namespace:` forms, inside `/execute ... run` chains (depth 16, bracket-aware), message `messages.seed_blocked_player`, log line, audit event | `on_command_line` | done for players; the console/RCON is not filtered (the jar filters `ServerCommandEvent`); tab-complete filtering not possible |
| command-probing monitor (5 blocked commands in 30 s -> log + event, never blocks) | done | done |
| `/locate` spoof: fake stronghold per player (distance 800..4000), other structures `max_offset/4..max_offset` away, same wording `The nearest X is at [x, ~, z] (approximately N blocks away)`, also inside `/execute` | `on_command_line` | done |
| eye of ender redirected to the fake stronghold (`eye_of_ender_protection`) | engine `hashed_seed::eye_target` in `throw_ender_eye` + `hplug::set_eye_target_provider` | done; the jar's 8 degree random jitter of the velocity is not reproduced |
| End spikes: cap bedrock moved (obsidian left behind) to a shuffled vanilla height, once | `every(100)` on the End level via `Host::level`, `edit_blocks` | done once all ten pillar chunks are loaded; the jar's re-run after a dragon respawn is not |
| End cities: magenta stained glass -> purpur | `chunk_load(new)` in the End + `read_columns`/`edit_blocks`, per new chunk | done (all magenta glass of the new chunk, the jar limits it to the structure's box; glass occurs nowhere else in a fresh chunk) |
| seed integrity monitor | compares `Host::world_seed()` every second | done |
| audit database (SQLite, 30 days) | `events.jsonl` (type, uuid, name, world, detail), pruned by age; `/asc stats` counts by type | done (format differs) |
| `/asc reload|toggle <feature> [true|false]|status|stats|info|help`, `antiseedcracker.admin(.status|.manage)` | `/asc`, `/antiseedcracker` (op level 2 or the permission nodes through `permissions.json`) | done |
| slime chunk obfuscation (disabled in the live config) | not ported | gap |
| structure recon monitor (enabled, but `tracked_structures: []` live: it can never fire) | not ported | gap |
| treasure/explorer map marker scrambling (`MAP_DATA` packet) | not ported: no hook on outgoing map data. Explorer map markers still show the real structure | gap (leaks structure positions, not the seed directly) |

## Tests

* `cargo test -p hplug-plugin-antiseedcracker`: command root normalisation, blocking including `execute` chains (positive and negative lists), `/locate` forms and names,
  spike height permutation and pillar coordinates, config paths and toggle writes.
* `hp test antiseedcracker` (server seed 12345, real hashed seed 293737985876514017, computed with the engine's own formula):
  the login packet's seed is **not** the real one (`expect-seed-not`, new hp-client op); with login and respawn interception toggled off, a level change
  carries the **real** one (`expect-seed`, the negative control); toggled on again, the next level change hides it. `/seed`, `minecraft:seed`, `execute ... run seed`,
  `seedfind` are blocked with the config message, `list` is not; `/locate` answers the fake text and, toggled off, the vanilla one; `/asc status|toggle|stats`.
  Not proved by a test: the eye redirection in flight and the End modifications (they need the End and a thrown eye; the code paths compile and the pure parts are unit-tested).

## Evidence

`hp test antiseedcracker` 21/11/2026: `[PASS] antiseedcracker` (19 assertions). Measured by the client: the login packet carried `1403005194261718948`, not the real
hash `293737985876514017`; with login/respawn interception toggled off the next level change carried exactly `293737985876514017` (control); toggled on, the next one was
`4175463592732553554` again. `/seed`, `minecraft:seed`, `execute as @s run seed`, `seedfind` answered with the config message; `list` was untouched; `/locate` answered the fake
text, toggled off the vanilla `commands.locate.structure.not_found`; `/asc stats` counted 4 blocked commands.
