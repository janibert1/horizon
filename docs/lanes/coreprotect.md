# CoreProtect lane — 19/11/2026

**Status: partial port; NOT cutover-ready.** Protocol tests wait for the manager's shared fast build.
Historical Bukkit metadata conversion is conservative and several engine coverage paths remain incomplete. This document intentionally distinguishes implemented code
from behaviour proved against a real game.

## Reference and ownership

The live `/home/jan/minecraft/plugins/CoreProtect.jar` reports **23.1**, not 5.x (`plugin.yml` read locally).
On 19/11/2026 the 5,406,633,984-byte SQLite history was inspected only with `nice sqlite3 -readonly .schema`
and small, bounded dictionary/first-row queries over SSH. No history file was copied, modified or imported
on fedora. The jar was copied read-only into the lane's private `src-jars/` folder and decompiled locally.
No jars, decompiled Java, real player records, credentials or production databases are committed.
The committed SQL schema reproduces the inspected schema, including its indexes.

Engine commit `23621512f8`: optional resident/bulk block observations, physical container slot deltas and CAS,
mob death snapshots, committed sign text. SDK commit `0dbc31e684`: `hplug::audit`, attribution and external
logging API plus a selection-provider bridge. Follow-up engine changes add accepted chat/command and actual
item drop/pickup observations (`d977693a9a`); these are separate from cancellable pre-events.
Engine follow-up `ed4c6f8096` adds growth/fluid/decay attribution, committed spawn-egg placement and quiet
command logging, container CAS observations and actual formatter timings. SDK shutdown wrapper dependency
`f97216dbca` was committed by its owner (mp-small1).

## Feature table

| Java feature | Horizon implementation | Evidence / outstanding work |
|---|---|---|
| `/co`, `/core`, `/coreprotect` | Registered; original permission nodes/defaults checked | Protocol negative-control script prepared, not run |
| lookup, `l`, page, `l <page>` | FIFO asynchronous queries, seven rows/page, saved filters, stable row ordering | Unit store/injection checks; protocol pagination proof pending |
| inspect toggle and click inspect | Cancels left/right interaction while enabled; exact block/container/sign lookup | Protocol script prepared; permission-revocation behaviour needs checking |
| rollback / restore | Worker prepares durable operation journal; tick applies at most 64 steps / 5 ms; conflicts skipped | Store rollback-bit test; real world round trip pending |
| undo | Persistent prior applied transitions, inverse operation and rollback-bit marking | Store journal round trip only; protocol proof pending |
| purge | Old records in bounded summary-only chunks; indexed orphan snapshot/entity cleanup; no tick-thread SQLite | End-to-end purge proof pending; cannot purge read-only history |
| near | Cuboid nearby lookup, default 5 horizontal/vertical | Parser implemented; real game proof pending |
| status / stats / version | Worker ready, queue, writes, rejection/failure counts and pause state | Counters exercised by queue test |
| consumer | Console-only pause/resume with aliases; status/flush extension | FIFO test; long pauses can exhaust bounded buffers |
| reload / help | YAML config reload; original keys retained; translated-message foundation | DB path/prefix/history changes refused on reload and require restart; MySQL explicitly rejected |
| `u: t: r: a: i: e: world: c:` | Users/UUIDs/exclusions, compound times/ranges, xyz radii, global/world/named-world/WE forms, action aliases, includes/excludes | Parser test + parameter binding negative control; not a complete command-parser parity suite |
| `#count`, `#sum`, `#preview`, verbose/silent | Deadline-bounded counts; textual operation preview | Preview ghost blocks and apply/cancel lifecycle not complete |
| `r:#we` | SDK selection callback -> inclusive cuboid bounds, no WorldEdit crate dependency | Requires WorldEdit to install the provider; non-cuboid precision not supported |
| block break/place | Successful resident and bulk writes in server/player/plugin scopes, canonical states and before/after block-entity SNBT | Engine observer unit test added; real game proof pending |
| explosion/fire/liquid/piston/growth | Raw committed writes observed; explosion scopes and position-local fire/fluid/piston hints | Attribution/secondary propagation not fully equivalent to Java; growth/fluid/decay hints added; tree ownership/liquid lineage not implemented |
| normal container add/remove | Committed player menu deltas at physical slots, double chest halves; hopper successful push/pull | Protocol proof pending; pots/vehicle placeholders/other machines/direct plugin mutations are incomplete |
| spawn-egg entity placement | Player block/fluid/offspring and dispenser paths after entity data application; reversible UUID snapshots | Non-mob placement (boats/frames/armor stands) and broader spawn sources incomplete |
| killed mobs | Post-cancellation snapshot with stable UUID and living health; delayed player-killer UUID where available | Full passenger references, player/non-mob deaths and all damage causes need work |
| chat/command | Accepted hook path, then asynchronous log; auth command passwords redacted | Muted/cancelled-message regression proof pending; quiet batches now observed; protocol coverage pending |
| signs | Post-filter/post-cancellation rewritten text and side in `co_sign`; block snapshots retain sign NBT | Sign placement/break and both-side protocol checks pending |
| login/logout | Join/quit records in `co_session`, cached location | Protocol script prepared; shutdown evidence pending |
| item drops/pickups | Actual accepted amount with full item SNBT and CoreProtect drop/pickup action codes | Post-event engine path added; item rollback/player-inventory rollback incomplete |
| username changes | Join queues username observation independently of session logging; writer deduplicates consecutive names and preserves UUID/name identities | Synthetic rename/name-reuse test; cross-database renamed-name lookup should use UUID |
| CoreProtect API / WorldEdit | Shared opt-in Rust observer bus, `for_plugin`, `log_block`, selection callback | Java/Bukkit API itself is not applicable; original api-enabled semantics need completion |
| Interaction click records | Inspector cancellation and click lookup; ordinary interaction logging uses the existing SDK interaction callback | Cancellation by a later plugin can still suppress the action after this click record; needs a committed-interaction engine observation |
| MySQL/network debug/update/donation integrations | Original configuration names retained; MySQL fails explicitly | Not implemented; not claimed equivalent |

## Storage, import and state mapping

Original tables remain `co_block`, `co_user`, `co_world`, `co_material_map`, `co_blockdata_map`, `co_session`,
`co_chat`, `co_command`, `co_container`, `co_sign`, `co_item`, `co_entity`, `co_entity_map`, `co_skull`,
`co_art_map`, `co_username_log`, `co_version`, and `co_database_lock`. No historical material id is treated as
a Horizon state id. Material names resolve through their dictionary. `co_block.blockdata` holds UTF-8 comma
separated dictionary ids; those resolve to `key=value` pairs and reconstruct canonical state input. A NULL
blockdata value uses the named material's default. No unsupported block is silently replaced by air.

New `co_horizon_*` tables preserve exact Rust snapshots, link standard rows to complete changes, journal
operations/steps, checkpoint imports and overlay rollback flags for immutable history. Standard container
summary amounts are deltas, not full inventory snapshots. Opaque Java/Bukkit BLOBs are preserved byte-for-byte. A bounded, data-only Java serialization reader
converts CoreProtect's nested ItemMetaHandler lists/maps: custom/item names (including JSON rich text),
lore, enchantments/stored enchantments, damage, repair cost and unbreakable flags. Quantity changes match
complete engine-canonical item identity. Unknown fields, specialized item types, internal compressed NBT,
attribute modifiers, nested inventories and unsupported flags refuse the whole conversion and remain
visible as retained metadata, rather than producing incomplete replacement items.

Historical entity kills resolve `co_block.data` through the indexed `co_entity.id`. The seven-field Bukkit
layout supports age (without Bukkit age-lock/breed overrides), custom names, persistence/pickup flags,
base attributes with renamed registry ids, and simple creeper/golem/pig/sheep/slime/phantom/zombie/bee forms.
Tamed-owner name migration, attribute modifiers, villagers/trades, horses/equipment and other specialized
payloads are refused. Bukkit did not save the original entity UUID here; a stable world/record/time/type
derived replacement UUID makes repeated rollback/restore idempotent. It cannot recreate the original UUID.
The reader caps BLOB bytes, nesting, arrays, fields and reference expansion; cycles/externalizable classes
are refused and no Java classes execute. Historical command-block text and shulker inventories are also converted from BlockUtils metadata.
Java's shulker representation omits empty slot positions, so restored legacy contents are packed in source
order. Unknown block metadata (including banners) still refuses rollback. Plain historical container transactions can be planned atomically without overwriting custom
items; native slot CAS checks the entire physical container before applying the plan. Cross-half legacy
chest capacity needs further work. This is compatible storage/read-path work, not a claim that Java can
recreate every new Horizon extension record.

The writer owns SQLite on a dedicated thread, uses WAL/NORMAL and transactions of up to 512 events or 50 ms.
One FIFO queue means queries see previously accepted writes. SQLite VM plus row/decode deadlines and result byte limits bound queries; all values
are bound parameters. Hook callbacks enqueue only. A full/disconnected queue returns immediately, increments
rejection counters and emits rate-limited stderr alerts. The tick never waits for writer capacity. Persistent
write errors retain the batch up to the configured bound; exhausted buffers reject data visibly. Shutdown
joins the worker outside the tick loop to flush preceding events. Admission also caps an individual event at 1 MiB and queued plus retained event payloads at approximately
64 MiB without tick-thread serialization. At most 32 queries await replies and four mutation operations
are pending; this prevents reply-channel loss and unbounded prepared plans. Undo journal reads also enforce
deadline, row and byte limits; disconnected players release their inspector/lookup caches. This is bounded loss reporting, not a
promise of lossless logging during disk failure or unlimited bursts. A crash between a world write and its
journal acknowledgement may require manual reconciliation; prepared steps are retained.

Default paths are under the scratch/server directory, `plugins/CoreProtect/config.yml` and
`plugins/CoreProtect/database.db`. Set `horizon-history` to a **local frozen snapshot** to query existing
history read-only without converting it. Never point test runs at production player data.

Offline importer (run later at cutover, not on fedora):

```sh
# Build through the lane wrapper. No default features avoids linking the game.
/home/jan/horizon-port/scripts/nc_hp.sh cargo build -p hplug-plugin-coreprotect --no-default-features --bin coreprotect-import
# SOURCE must be a frozen, consistent snapshot. This command never changes SOURCE.
target/debug/coreprotect-import SOURCE.db DESTINATION.db 5000 20
# Resume by repeating; max-chunks=0 processes the rest.
target/debug/coreprotect-import SOURCE.db DESTINATION.db 5000 0
```

The destination must be dedicated and initially empty. Table/column contracts are checked; original rowids,
map ids, BLOBs and indexes are preserved. Data plus last-row checkpoint commits in one transaction per chunk.
Source path, size and modification timestamp guard resume against a different/changed source. There is no
Java deserialization/execution in the importer. It does not fix unsupported Bukkit metadata, merge independent
histories, or validate every reference in a 5 GiB database automatically.

## Validation recorded so far

- `nc_hp.sh cargo check -p hplug-plugin-coreprotect`: PASS (latest complete output 1.61 s; includes hp-client).
- `nc_hp.sh cargo test -p hplug-plugin-coreprotect --no-default-features --lib`:
  `test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`.
  The 18-test storage/metadata snapshot also passed using the isolated pinned-base dependency-series
  worktree manifest while an unrelated in-progress Vivecraft manifest prevented workspace loading.
  The final shared-workspace run includes empty-world-file inheritance and passes all 19 tests.
  Covers parser negatives, canonical dictionary/state round trip, parameter injection control, journal/flags,
  nested stack summary fields, capacity/conflict planning, FIFO query visibility, bounded admission and
  chunked resume with byte-identical source and opaque BLOB preservation.
- Standalone Clippy (no default features, all targets, warnings denied): PASS (2.40 s).
- Full-feature Clippy: BLOCKED by existing `horizon-core/src/density/interpolation.rs:100` unknown lint
  `clippy::chunks_exact_to_as_chunks`; no unrelated source was changed to work around it.
- Queue admission example, 20,000 events: **0.390 microseconds/event**, rejected=0, unoptimized build on netcup.
  This excludes canonical state/NBT snapshot encoding, database latency and a live server load; the full
  <0.05 ms hook-overhead target is **not proved**.
- Resident/bulk committed-observer unit test: PASS (1 passed, 2279 filtered out).
- `HP_ONLY=coreprotect nc_hp.sh hp test coreprotect`: **NOT RUN**, manager owns the first full build; the
  shared fast target is not warm and an engine/SDK/runner/manifest freeze remains active. Readiness watchdog task `98511d26` registered; manager will also notify when ready. Prepared scripts include
  rollback/restore/undo, click-inspect preservation and absent-user / no-permission negative controls.
- No cutover-readiness claim. No production services restarted.

Synthetic Java serialization fixtures can be regenerated with the stdlib-only developer tool under the
plugin's `tools/`. Tests check metadata conversion and refusal, malformed/cyclic streams, mapped entity
attributes, raw SQLite lookup conversion without BLOB mutation, read-only history flag overlays, exact
pagination/count and chunked purge, plus byte-limit reservation release. No production metadata is used.

`/co status` reports separate plain/block-entity snapshot samples, mean microseconds and maximum
microseconds from the actual engine formatter. This includes canonical state and block-entity SNBT
encoding, but excludes observer dispatch, queue admission and database work. No subscribers means no
formatting/timing work. Averages from the protocol fixture are not a representative full-server benchmark.

## Configuration compatibility limits

The original key names/defaults are shipped from the inspected live config. Event-enable keys are applied
where the corresponding committed hook is available. `block-movement`, `entity-change`, `buckets`, `portals`,
`liquid-tracking`, `skip-generic-data` and `api-enabled` do not yet have complete source-specific behavior;
raw successful block writes can still be recorded under another category. Generic kill-cause suppression
cannot exactly match Bukkit until damage-cause data is carried by the committed death observation.
`verbose`/silent flags are parsed but detailed progress parity is incomplete. Donation, update checking,
networking and language.yml translation behavior are not implemented. MySQL fails explicitly. YAML
`worlds:` overrides and Java's sibling `<world>.yml` files are supported; file values override inline
world settings and inherit missing keys globally. Empty world files inherit all settings, and
`language.yml` is excluded from this loader. These limits
are part of the cutover blockers, rather than claims that retaining a setting implements its behavior.

Purge reads summaries without deserializing historical payloads and deletes entity metadata only after its
last kill-record reference is removed. A primary-only partial index on `co_block(data) WHERE action=3`
bounds those reference checks. Creating that new index on a large writable legacy DB can take time;
prefer building it during the offline streaming import. Read-only history is never indexed or modified.

## Repeating the protocol fixture safely

The hp driver creates a fresh server directory for saves. Its engine homes must also be isolated:

```sh
co_test_home=$(mktemp -d /tmp/coreprotect-protocol-homes.XXXXXX)
export HORIZON_HOME="$co_test_home/horizon" HORIZON_LAUNCHER_HOME="$co_test_home/launcher"
export XDG_DATA_HOME="$co_test_home/data" XDG_CONFIG_HOME="$co_test_home/config"
export HORIZON_LAUNCHER_NO_SELF_UPDATE=1 HORIZON_NO_AUDIO=1
export HORIZON_LAUNCHER_TRASH="$co_test_home/trash"
export HORIZON_LAUNCHER_CLIPBOARD="$co_test_home/clipboard"
export HORIZON_LAUNCHER_DESKTOP="$co_test_home/desktop"
HP_ONLY=coreprotect /home/jan/horizon-port/scripts/nc_hp.sh hp test coreprotect
```

The server runs from its scratch game directory. This does not read a live player database or import history.
