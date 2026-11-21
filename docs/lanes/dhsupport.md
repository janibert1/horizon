# Distant Horizons support (DHSupport 0.14.0): Horizon port (`hplug/plugins/dhsupport`)

Source: `DistantHorizonsSupport.jar` (DHSupport by Jckf, protocol 15) with `plugins/DHSupport/config.yml` and the
2.4 GB `data.sqlite` (not copied). The jar was decompiled with CFR; the LOD byte format was checked against a real
row of the live database.

## Java feature -> Horizon

| Java | Horizon | status |
|---|---|---|
| Plugin channel `distant_horizons:msg`, protocol version 15, 11 message types, tracker ids | `wire.rs`; version mismatch answers `CloseReason` ("Server/Client is outdated.") and tells the player | done, bytes unit-tested |
| `LevelInitRequest` -> `LevelInit` (level key = world name without odd characters, `server_key`, `level_key_prefix`) | same, level = a loaded dimension id | done |
| `RemotePlayerConfig` merge (lower number wins, flags AND, border from the server, `distant_horizons.worlds.<world>` permission) + the "you disabled Distant Generation" notice | `wire::merge_config` | done, unit-tested against the live limits |
| `FullDataSourceRequest` (detail 6 only, world border, builder `None`, pause, timestamps) -> `FullDataChunk` pieces of 16 KiB + `FullDataSourceResponse`; errors `SECTION_REQUIRES_SPLITTING` / `REQUEST_REJECTED` with the Java texts | same | done |
| LOD database: DHSupport's SQLite schema + migrations (`lods`, `migrations`), `REPLACE`/load/exists/delete/trim | `repo.rs`, a dedicated DB thread; **an existing `data.sqlite` opens as it is** (a test opens a database with the live schema) | done |
| LOD format: data points, id mappings (`<biome>_DH-BSW_<block>_STATE_{k:v}`), beacons, gen-step/compression columns, xz streams | `lod.rs`, `xz.rs`; layout checked against a real LOD of the live database, round trip through an independent xz decoder | done; **compression: stored (uncompressed) LZMA2 chunks in a valid xz stream** (no LZMA encoder offline). Same data, bigger on the wire/in the DB |
| `FullBuilder`, `FastOverworldBuilder` (all options: non-colliding top, underglow hack, 3D biomes, scan to sea level, underfill) and `None` | ported algorithm for algorithm; run a few columns per tick (`scheduler_threads`) | done; unit-tested on flat worlds |
| `material_map`, `dummy_chunk`, per-world overrides `worlds.<name>.*`, `light_offset_hack` (ignored, 1.20.1 only) | yes | done |
| `generate_new_chunks: false`: only chunks present on disk (region file exists) or loaded; else dummy chunk or "No LOD available" | yes | done for vanilla dimensions' folders |
| Real-time updates: touched LODs refreshed every `lod_refresh_interval` s and pushed (`FullDataPartialUpdate`) to DH players within `real_time_update_radius` | every committed block change (audit bus) and newly generated chunks touch their section; the `update_events` list is not read, all block mutations count | done |
| `/dhs status [player] | reload | worlds | pregen start|stop|status | pause | unpause | trim | bench | config set|get|unset`, `/dh` help text, `distant_horizons.admin` | all of them, same texts; extra `/dhs worldid <dimension> <uuid>` | done |
| Ad message to players without DH after 10 s, `enable_dh_command_help_text` | yes | done |
| bStats, update check | not ported (no outbound telemetry) | dropped on purpose |

## What the ENGINE must (and does not yet) provide

- Block reads of any loaded level: `Host::level_block_state` (used; one call per block, so a section takes several
  ticks). Chunks are requested with `chunk_load_request` and used once loaded.
- **Light and biome of another level than the one being ticked**: `Host::light` / `Host::biome` only read the level in
  place. Other levels get sky light 15 above the surface (0 in Nether/End) and block light 0, and a dimension default
  biome. A bulk "read the chunk's light/biome/height maps" API would fix this and also make building faster.
- **The vanilla world border** is not readable by plugins: `use_vanilla_world_border` finds nothing; use
  `worlds.<name>.border_center_x/z`, `border_radius`.
- **The world UUIDs**: the live `data.sqlite` is keyed by Bukkit world UUIDs. Horizon has none. Map each dimension with
  `/dhs worldid <dimension> <uuid>` (UUIDs of the 7 live worlds are in the DB: `select worldId, count(*) from lods group by 1`).
  Without a mapping a stable derived id is used and LODs are built fresh.
- No LZMA encoder: LODs are stored uncompressed inside valid xz streams (roughly 5-10x bigger than the Java ones).
- Cutover: copy `data.sqlite` on the host (do not commit it), set `database_path` to it (or place it at
  `<config>/hplug/dhsupport/data.sqlite`), map the world ids, keep `generate_new_chunks: false`.

## What the tests prove

- 23 unit tests: frames/bytes of every message, request parsing, the config merge, section position packing against a
  real row, xz writer against `xz4rust` (CRC checks, sizes up to 200 kB), the LOD builders on flat worlds, a **real LOD
  of the live database decoded with our decoder** (columns, runs from top to 0, mapping strings), SQLite repository
  incl. a database with the Java schema, config import of the live YAML.
- `hp test dhsupport`: the full exchange over the real plugin channel (level init, config merge, a LOD request that
  builds a section from the running world and stores it, a repeated request served from the database, a current-timestamp
  request answered without data, a detail-5 request refused, a protocol-14 client told it is outdated) plus the `/dhs`
  commands. NOT tested: a real DH client.

## Test evidence

- hp test dhsupport: `[PASS] dhsupport` (2 scripts, 35 assertions incl. a section built from the running world and served from SQLite) on 21/11/2026; unit tests 23/23.
- Test tool: `hp-client` ops `payload`, `expect-payload`, `expect-payload-none`, `payload-dump` (engine-patches/mp-g4b).
- Pitfall found by the tests: the engine delivers a plugin message at the next tick, so a test must `wait 1` between a `payload` and a command that depends on it.
