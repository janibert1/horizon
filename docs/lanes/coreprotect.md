# CoreProtect lane — 19/11/2026

**Status: partial port; NOT cutover-ready.** The expanded six-script dedicated protocol suite passes on 20/11/2026, with 30 passing pure tests and an isolated 24-patch consumer build. Remaining Java parity gaps are listed below.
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
| `/co`, `/core`, `/coreprotect` | Registered; original permission nodes/defaults checked | Real protocol aliases, absent-user and permission-denial controls passed |
| lookup, `l`, page, `l <page>` | FIFO asynchronous queries, seven rows/page, saved filters, stable row ordering | Unit store/injection checks and real seven-row pagination passed |
| inspect toggle and click inspect | Cancels left/right interaction while enabled; exact block/container/sign lookup | Real click-inspect cancellation/toggle passed; permission revocation needs checking |
| rollback / restore | Worker prepares durable operation journal; tick applies at most 64 steps / 5 ms; conflicts skipped | Real block/container round trips, world-state markers and intervening-container conflict protection passed |
| undo | Persistent prior applied transitions, inverse operation and rollback-bit marking | Persistent journal tests and real undo/world-state round trip passed |
| purge | Old records in bounded summary-only chunks; indexed orphan snapshot/entity cleanup; no tick-thread SQLite | Synthetic chunked purge plus real no-op purge passed; cannot purge read-only history |
| near | Cuboid nearby lookup, default 5 horizontal/vertical | Parser implemented; real game proof pending |
| status / stats / version | Worker ready, queue, writes, rejection/failure counts and pause state | Counters exercised by queue test |
| consumer | Console-only pause/resume with aliases; status/flush extension | FIFO test; long pauses can exhaust bounded buffers |
| reload / help | YAML config reload; original keys retained; translated-message foundation | DB path/prefix/history changes refused on reload and require restart; MySQL explicitly rejected |
| `u: t: r: a: i: e: world: c:` | Users/UUIDs/exclusions, compound times/ranges, xyz radii, global/world/named-world/WE forms, action aliases, includes/excludes | Parser test + parameter binding negative control; not a complete command-parser parity suite |
| `#count`, `#sum`, `#preview`, verbose/silent | Deadline-bounded counts; retained preview plans, viewer-only block ghosts, apply/cancel/expiry | Real BlockUpdate and independent authoritative-world assertions pass for cancel/apply, including absent-preview negative control. Non-block changes have summary/plan preview, no client entity/inventory simulation |
| `r:#we` | SDK selection callback -> inclusive cuboid bounds, no WorldEdit crate dependency | Requires WorldEdit to install the provider; non-cuboid precision not supported |
| block break/place | Successful resident and bulk writes in server/player/plugin scopes, canonical states and before/after block-entity SNBT | Engine observer unit test and real dedicated writes passed |
| explosion/fire/liquid/piston/growth | Raw committed writes observed; explosion scopes and position-local fire/fluid/piston hints | Bounded 65,536-entry process-local source ownership propagates fluid/fire/piston hints and synchronous feature branches. Attribution after restart/eviction and full Bukkit source parity remain incomplete; expanded observer proof pending |
| normal container add/remove | Committed player menu deltas at physical slots, double chest halves; hopper successful push/pull | Real dedicated chest shift-click, quantity rollback/restore and named-chest conflict checks passed; pots/vehicle placeholders/other machines/direct plugin mutations incomplete |
| spawn-egg entity placement | Player block/fluid/offspring and dispenser paths after entity data application; reversible UUID snapshots | Accepted frame/painting/armor-stand/boat placement and command entity load observed; real armor-stand precise-position recreation/removal passes. Player/dispenser minecart placement and accepted destruction/removal are observed; natural/other spawn sources remain incomplete |
| killed mobs | Post-cancellation snapshot with stable UUID and living health; delayed player-killer UUID where available | Real cow kill lookup, precise-position UUID recreation and removal passed; supported non-mob command/direct-damage removal snapshots and loot-free UUID/type-matched removal added; real armor-stand protocol proof passes. Full passenger references, player deaths and other autonomous removal and all damage causes need work |
| chat/command | Accepted hook path, then asynchronous log; auth command passwords redacted | Real accepted chat, auth command redaction passed; muted/cancelled-message proof pending |
| signs | Post-filter/post-cancellation rewritten text and side in `co_sign`; block snapshots retain sign NBT | Sign placement/break and both-side protocol checks pending |
| login/logout | Join/quit records in `co_session`, cached location | Real reconnect lookup includes login and previous logout; stop flush exercised by harness |
| item drops/pickups | Actual accepted amount with full item SNBT and CoreProtect drop/pickup action codes | UUID-bound item and container-to-player quantity rollback, inventory-bit flags, snapshot CAS undo, and atomic historical main/ender transfer reversal added. Pure plans and real inventory/drop rollback, restore, undo and conflict controls pass; not every Java inventory source is observed |
| username changes | Join queues username observation independently of session logging; writer deduplicates consecutive names and preserves UUID/name identities | Synthetic rename/name-reuse test; cross-database renamed-name lookup should use UUID |
| CoreProtect API / WorldEdit | Shared opt-in Rust observer bus, `for_plugin`, `log_block`, selection callback | External log_block origin respects api-enabled; for_plugin attributes automatically observed writes; Java/Bukkit API itself is not applicable |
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
complete engine-canonical item identity. Leather/wolf RGB color, basic potion/map fields, rich written/writable books, known tooltip flags and keyed/UUID attribute modifiers are also converted. Unknown fields, other specialized item types, internal compressed NBT,
nested inventories and unsupported flags refuse the whole conversion and remain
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

Offline importer (run later at cutover, not on fedora). See [the cutover rehearsal plan](coreprotect-import-plan.md) for source acquisition, preflight, verification, disk planning and operational limits:

```sh
# Build through the lane wrapper. No default features avoids linking the game.
/home/jan/horizon-port/scripts/nc_hp.sh cargo build -p hplug-plugin-coreprotect --no-default-features --bin coreprotect-import
# Read-only bounded preflight; creates no destination.
target/debug/coreprotect-import --dry-run SOURCE.db 100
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

## Validation

- `nc_hp.sh cargo test -p hplug-plugin-coreprotect --no-default-features --lib`:
  **27 passed; 0 failed** (0.12 s; parity-unit4.log). Covers parser negatives, source/config gates,
  canonical dictionaries/state, journal/flags and cross-table same-second commit order,
  conservative Bukkit conversion/refusal, immutable history overlays, pagination/count,
  orphan cleanup, queue/query bounds and resumable import with byte-identical source.
- Strict pure all-target Clippy: **PASS** (1.76 s, warnings denied; parity-clippy.log).
- Full-feature Clippy remains blocked by an existing `horizon-core` unknown lint
  `clippy::chunks_exact_to_as_chunks`; no unrelated source was changed to bypass it.
  The full engine/plugin feature combination compiled in the protocol run.
- Queue admission, 20,000 events: **0.390 microseconds/event**, rejected=0, unoptimized netcup build.
  This excludes canonical snapshot encoding, database latency and live server load.
- Final committed-observer unit: **1 passed; 0 failed; 2279 filtered out**. Includes
  failed/unchanged/suppressed writes and single-use hints across nested world scopes.
- `HP_ONLY=coreprotect nc_hp.sh hp test coreprotect`:
  **`[PASS] coreprotect`** (20/11/2026, incremental build 4.98 s; three scripts,
  one headless client at a time). Scratch server:
  `/tmp/hp-test-coreprotect-i1d9gz8b/server.log`. Proves block rollback/restore/undo,
  inspect cancellation, pagination, real chest shift-click quantity rollback/restore,
  named-chest conflict preservation/chain rollback, permission denial, reconnect
  sessions, preview non-mutation, cow kill/recreation at exact coordinates/removal,
  auth-command redaction and no-op purge. Status asserts rejected=0.
- The fixture retains a false conditional-marker control. It found an existing guest
  chat shortcut bypassing execute conditions, fixed separately in `82363eb71d`.
  Captured SystemChat announcement translation and fresh-response controls are
  isolated in SDK/tool patch `f92dab9edc`. These fixes make positive world markers
  meaningful; earlier failing runs are not counted as validation.
- Final actual formatter metrics: plain **108,722 samples, mean 0.900 us,
  max 1650.013 us**; block entity **22 samples, mean 48.102 us, max 120.250 us**.
  The block-entity fixture includes ten full 27-slot custom-item chest deletions.
  These are per-snapshot formatter costs, excluding dispatch/admission/database;
  a block event can encode before and after. Full-inventory captures and scheduler
  tails exceed 50 us. This does **not** prove the whole-event overhead target under
  production load, nor a per-event latency ceiling.
- Original fourteen engine/SDK patches checked/applied and **cargo check passed** (3m22s) on pinned `ti-nov12b` (`784ab350b6`), copying only the PR plugin and no shared SDK. Expanded 22-patch series applies sequentially to that isolated checkout; its **cargo check passes** (1m12s; isolated-expanded-build.log). Patch04 excludes the unrelated WorldEdit module line; patch19 context excludes unrelated test-client fields.
- Expanded full-feature `cargo check -p hplug-plugin-coreprotect`: **PASS** (34.86s; parity-check2.log). Four-script protocol suite **passes** (parity-hp2.log;3.60s incremental build).
- Synthetic offline importer: **PASS**, 25,000 block rows +1,000 item rows +5 dictionary/user/world rows, 2,953,216-byte source. Batch250, stop after3 chunks (`rows=500 complete=false`), resume119 chunks (`rows=25505 complete=true`). All original rowid/value/BLOB table digests match, checkpoints complete and source SHA-256 unchanged (import-rehearsal.log). Empty-table chunks count toward the limit; no production database was used. This is correctness evidence, not a 5.1 GiB throughput benchmark.
- No production data writes/imports or service restarts; no cutover-readiness claim.

Synthetic Java serialization fixtures can be regenerated with the stdlib-only developer tool under the
plugin's `tools/`. Tests check metadata conversion and refusal, malformed/cyclic streams, mapped entity
attributes, raw SQLite lookup conversion without BLOB mutation, read-only history flag overlays, exact
pagination/count and chunked purge, plus byte-limit reservation release. No production metadata is used.

`/co status` reports separate plain/block-entity formatter samples and resident observer samples, mean microseconds and maximum
microseconds. The resident observer metric sums pre-write capture and post-write capture/actor hints/lineage/subscriber dispatch including queue admission. It excludes the world mutation, neighbour work and asynchronous database work; the buckets identify whether the pre-write snapshot contained block-entity data. Formatter metrics retain their narrower definition. No subscribers means no
formatting/timing work. Averages from the protocol fixture are not a representative full-server benchmark.

## Configuration compatibility limits

The original key names/defaults are shipped from the inspected live config. Event-enable keys are applied
where the corresponding committed hook is available. `block-movement`, `entity-change`, `buckets` and portal material writes are gated on supported source hints;
explicit `log_block` calls respect `api-enabled`. Position hints survive same-actor nested world scopes
and are consumed by the first committed write. `liquid-tracking` suppresses inherited fluid attribution when disabled. Bounded process-local source lineage is implemented, but `skip-generic-data` and source-specific parity remain incomplete; raw writes can still use a fallback category. Generic kill-cause suppression
cannot exactly match Bukkit until damage-cause data is carried by the committed death observation.
`verbose`/silent flags are parsed but detailed progress parity is incomplete. Donation, update checking,
networking remain unimplemented. Local bounded `language.yml` overrides support internal message keys and the original permission/inspector/lookup/reload/preview phrase aliases with positional/named parameters and pipe selectors; load/reload is atomic. Complete Java phrase coverage, all diagnostic translations and automatic language download are incomplete. MySQL fails explicitly. YAML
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

## Expanded rollback and preview constraints

Player-inventory rollback uses the historical UUID, never a currently matching display name. Container inventory actions are independently marked with rollback bit2, preserving bit1 for physical-container rollback. Quantity planning matches complete canonical item identity in the 36 main slots and preserves armour/offhand. Historical ender actions compare and replace both inventories together. Undo stores the full transition actually applied and refuses intervening slot changes. Missing UUIDs, invalid payloads, unknown items, insufficient quantity/capacity and conflicts preserve the current inventory. Existing engine player eligibility guards apply. Offline player-file access follows the synchronous engine Host inventory API and has no measured tick-latency bound.

Preview holds the exact prepared steps for five minutes, at most four plans /4096 steps /8 MiB per plan. Authoritative world data is unchanged until `/co apply`, which checks the original rollback/restore permission again and applies the retained plan with normal conflict guards. `/co cancel`, replacement and expiry enqueue authoritative resends. Active ghosts plus pending resets are bounded to16,384 positions and tick work is capped at64 sends /5ms; overloaded replacement is refused. Only loaded blocks in the viewer's dimension are sent. Ghost blocks refresh; block-entity visuals, entity recreation and inventory contents are not simulated on the client. Apply/cancel packet and independent server-world assertions pass in the expanded protocol fixture.

## Expanded protocol proof —20/11/2026

`HP_ONLY=coreprotect HP_JOBS=1 nc_hp.sh hp test coreprotect`: **[PASS] coreprotect**, all four scripts; `COREPROTECT_PROTOCOL_EXIT=0` (`parity-hp2.log`, scratch server `/tmp/hp-test-coreprotect-ag8efuve/server.log`). In addition to the original cases, real chest transfers prove player-inventory rollback/restore, full-snapshot undo and intervening-slot conflict preservation. A real drop is looked up as `drop minecraft:diamond` and quantity reversal returns exactly four diamonds. Actual BlockUpdate packets prove ghost air, authoritative emerald-block preservation, cancel resends and apply; absent-preview apply fails. Armor stands are logged/recreated at precise positions and removed on restore without loot. Final rejection count is0. The first expanded run failed only because its lookup assertion expected the parameter spelling `-item` instead of the actual row label `drop`; it is not counted as a passing suite.

Expanded pure suite: **27 passed,0 failed** (0.11s); strict pure all-target Clippy: **PASS** (1.76s); source-lineage committed-observer unit: **1 passed,0 failed**,2,279 filtered (1m13s build). The22 exported patches and plugin compile from pinned base without shared SDK copying (1m12s).

Actual final formatter:108,184 plain snapshots, mean 0.843us /max298.348us;22 block-entity snapshots, mean 63.328us /max 171.929us, including the full27-slot custom-item chest fixture. The complete **resident plain observer** metric is54,092 events, mean 2.606us /max 303.985us, including both snapshots, lineage and synchronous subscribers. This sampled mean meets the50us amortized target for that resident path; scheduler tails exceed it. Bulk-edit block-entity snapshots bypass the resident span and this run recorded0 resident block-entity spans, so a full-event BE/bulk-overhead claim remains unproved. Database work is asynchronous and outside these spans. Initial2-job full compilation hit the6GiB cap; retry with1 compiler job completed successfully under the same cap. No production-load or worst-case latency guarantee is made.

## Further event coverage — six-script protocol proof

Engine commit `1b60157292` adds committed personal ender-menu transfer deltas and minecart player/dispenser placements, accepted destruction, void removals and TNT/arrow removal paths; dispenser boat placement is also observed. TNT priming alone produces no death observation. CoreProtect writes original `co_item` actions 4/5 and plans main/ender reversal as one paired snapshot operation. The new real ender test checks deposit, rollback, restore, undo and an intervening ender-slot conflict; a cart test checks accepted damage, cargo recreation/removal and a non-lethal negative control. All six scripts pass in `parity-hp5.log` (`COREPROTECT_PROTOCOL_EXIT=0`), scratch server `/tmp/hp-test-coreprotect-n9kfm7x9/server.log`. Both new scenarios emit independent world/inventory/cargo markers; the non-lethal kill lookup returns no results.

Legacy conversion additionally accepts known cat/wolf/fox/panda/mooshroom/parrot variant layouts and unscoped permanent attribute modifiers, preserving stable modifier ids, finite amounts and operations. Unknown variants, scoped entity modifiers and unresolved tamed-owner names still refuse conversion. Tests use newly generated synthetic Java-serialization fixtures. Current pure suite: **29 passed, 0 failed** (0.12s); strict pure Clippy: **PASS** (1.94s). Expanded 23-patch isolated plugin build: **PASS** (43.32s). A stale fast gameplay cache required a targeted rebuild; a later functional failure exposed the UUID lookup issue below. Neither failing run counts as a pass.


## UUID recreation and message-catalog follow-up

The six-script `parity-hp4.log` run linked after a targeted cache rebuild but failed
cow/armor-stand restore: a stale remembered id could hide the live recreated UUID.
Engine `a803f92470` now skips stale holders when searching native UUIDs. A deterministic
resource-backed regression is added but has not been run separately. The fresh six-script
protocol run passes cow, armor-stand and cargo-minecart recreation/removal against this
fix; this is the measured gameplay proof.

Lookup row layout, action labels, rollback marker, count and reversible-count replies
now use local message keys. Worker replies carry numeric counts rather than English
text, so a reloaded language applies when the reply is displayed. `LOOKUP_ROWS_FOUND`
uses the original positional count and singular/plural selector. Internal keys cover
row fields and action labels; arbitrary diagnostic text and the complete Java phrase
catalog remain incomplete. Default English lookup output is preserved.


Final six-script validation (`parity-hp5.log`): **[PASS] coreprotect**, wrapper exit0,
6m42s incremental gameplay rebuild, one compiler under the6GiB shared wrapper.
Current pure tests: **30 passed,0 failed** (0.15s); strict pure all-target Clippy:
**PASS** (1.46s); 24-patch clean consumer compile: **PASS** (15.30s), pinned base
plus exported patches and plugin only, no shared SDK/engine copy. Formatting and source
whitespace checks pass. The existing committed observer/lineage unit remains passing.
Final sampled resident plain observer:50,467 events, mean3.153us/max4039.176us;
formatter:100,934 plain snapshots mean0.943us/max585.788us and22 block-entity snapshots
mean73.046us/max202.654us. Resident block-entity count0: complete BE/bulk event overhead
remains unproved. Scheduler tails exceed50us; no production-load guarantee.


## Accepted interaction / sign follow-up — verification pending

Engine `c03e1ec6f0` adds an accepted-block-click observation after both cancellation
chains. CoreProtect now consumes it rather than recording its cancellable pre-hook,
limits normal click records to the original interactive material families/main hand,
and normalizes upper door halves. Final sign observations contain all eight stored
plain lines, front then back, preserving the opposite face after a side edit. Script7
covers a lever, ordinary-stone exclusion, inspector-cancelled click exclusion, formatted
sign input/opposite-face retention, waxed-edit refusal, near bounds and inspector
permission revocation. These new checks are not yet counted as passing proof.


Historical tamed-animal conversion now accepts an explicit reviewed mapping in
`horizon-owner-uuids: {HistoricalOwnerName: 'verified-uuid'}`. Names match exactly;
invalid/nil UUIDs, oversized maps and malformed entries reject configuration. Missing
mappings, missing historical owner names and unknown layouts preserve/refuse the
record. No current-name lookup, offline UUID synthesis or production evidence is
queried automatically. The mapping is reloadable and affects conversion on the writer
thread; original Java BLOBs stay byte-identical. This closes known-owner conversion
where the migration operator has independent identity evidence, while unresolved
owner identity remains a cutover blocker. New synthetic tests are queued.
