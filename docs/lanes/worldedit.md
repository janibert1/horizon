# WorldEdit lane (mp-worldedit)

Reference installed on fedora, read-only inspection 2026-11-19:
**WorldEdit 7.4.6+7648-00664b0**. This is the old ti-nov12b hplug port.
Status: **in progress; not full parity and not ready for deployment**. No live
server files or services were changed. The shared
manager's hp-warm build completed at 10:13 CET on 20 November. Runtime integration is now being checked with the serialized wrapper.

| Java feature | Horizon implementation / remaining difference |
|---|---|
| `//wand`, `//pos1`, `//pos2`, `//hpos1`, `//hpos2`, `//chunk` | Implemented; configurable wand item, coordinate and hit selections |
| `//sel` cuboid/poly/cyl/sphere | Region geometry and selectors implemented; polygon selection extends its Y bounds from its endpoint positions |
| `//expand`, `//contract`, `//shift`, `//outset`, `//inset`, `//size` | Implemented; shape-changing expansion currently produces a cuboid |
| `//set`, `//replace`, `//overlay`, `//walls`, `//outline`, `//naturalize`, `//hollow`, `//line` | Implemented; hollow currently uses cuboid wall distances. Overlay captures heights before modifying; line retains both original endpoints |
| Sphere/cylinder/pyramid, hollow variants, `//generate` | Implemented; integer radii, voxel shell, bounded expression parser. Not every WorldEdit option/coordinate mode is supported |
| `//fillr`, `//drain`, `//fixwater`, `//fixlava`, removeabove/below, replacenear, thaw/snow/green | Implemented (`//fill` is NOT registered: the SDK routes commands ignoring leading slashes, so it would shadow vanilla `/fill`; use `//fillr` or vanilla `/fill`); fillr uses a bounded frontier; fluid repair currently converts existing fluid cells to sources rather than reconstructing missing fluid volume |
| `//smooth`; smooth/gravity brushes | Captured terrain with height filtering / gravity compaction. Repeated 3x3 Gaussian passes, evaluated in bounded column batches; up to 100 passes per edit |
| `//copy`, `//cut`, `//paste`, `//rotate`, `//flip` | Per-player clipboard, offset, block states and block entities; axis flips and Y quarter turns. Entity copy/cut/paste (`-e`) and entity history are implemented in bounded batches; biomes are not pasted. Biome data now survives Sponge v2/v3 I/O and clipboard transforms (v2 stores columns). Entity positions, motion, facing, passenger data and rotations transform with the clipboard. Block-state transforms are incomplete for rails, block-entity internals and uncommon orientation properties; rail shapes, attachment sides, stair handedness and vertical flipping are handled |
| `//move`, `//stack` | Capture-before-write, then bounded source/destination passes, including overlapping regions |
| `//undo`, `//redo`, `//clearhistory`, `//clearclipboard` | Per-player block/NBT/entity history, reverse mutation order, configured edit count; extra `history.max-blocks` cap defaults to 1,000,000. Idle offline history expires using `history.expiration` (minutes); source history survives partial/failed undo. No persisted session/history import yet |
| Masks/patterns | Block properties, unions, intersections, negation, probability, tags, existing/solid/surface/angle, weighted blocks, clipboard and hand patterns. Solid/angle classification approximates Java materials. The complete WorldEdit grammar is not implemented |
| `//mask`, `//gmask`, `//limit`, `//fast`, `//perf` | Implemented; local mask is applied to brushes, global mask to scans. Fast controls neighbour updates. Inventory accounting, some config switches and unrestricted-limit permissions remain missing |
| `//butcher`, `//count`, `//distr`, `//searchitem` | Butcher uses at most 32 entity inspections / about 3 ms per tick; defaults preserve animals, pets, NPCs, golems, ambient mobs, named mobs, armor stands and water mobs. Supports `-pnbgatfrw`, per-category permissions, configured default/maximum radius and `-1`. Entity category parity is not exhaustive |
| Sphere/cylinder/smooth/gravity/clipboard brushes | Bound to held item type per player. Tools: selection/far wand, navigation, information/inspection, block replacer, connected flood fill, stacker, long-range build and connected tree deletion. Tree generation, cycling and other brush types remain missing; brushes accept use-in-air raycasts and hollow sphere/cylinder binding |
| `//schem load/save/list/delete/formats` | Gzip NBT, Sponge v2/v3 read/write, safe filenames, no symlinks. Save accepts `<name> [sponge.2|sponge.3]` and `[format] <name> [-f]`; nested folders remain missing. Loading and datafixing run on the native task pool |
| Legacy `.schematic` | Runtime uses engine prepared numeric block-state table and full DataFixer. Custom numeric IDs are refused. The no-engine codec has a limited fallback mapper for pure tests |
| `//regen` | Added asynchronous pristine-column API and a protected, audited, undoable batch adapter. Covered by `test5.script` (hp PASS); the additive Host fragment is now registered and the adapter enabled. Presently only the level being ticked with a generator is accepted |
| `//schem share` | EngineHub signed-paste request and base64 PUT run off the tick thread. A local HTTP fixture checks both stages. Uses the centralized EngineHub service address by default, with `sharing.endpoint` override; no public paste was uploaded during testing |
| Selection visualization / CUI | WorldEditCUI v0/v1 handshake and cuboid/polygon/cylinder/ellipsoid selection payloads are implemented. Legacy clients receive bounding cuboids. Area display currently reports bounding volume; vanilla particle outlines remain missing. Protocol and pure checks are queued |
| `worldedit.*` permission nodes | Command checks implemented, including broad namespaces; exhaustive Java permission/option parity is unproven and incomplete |

## Scheduling, protection and interoperability

A job scans at most 256 positions or about 3 ms before submitting a batch. The
native write's own cost is additional and has not been benchmarked. Scans are
chunk-major; a batch ends before changing chunks. The editor requests chunks
asynchronously, returns to subsequent server ticks while they load, holds one
chunk ticket at a time, and releases it on completion/cancel. A load taking over
30 seconds stops the job with its already-applied history retained. Custom-world
async chunk loading depends on the engine's dimension support.

Every changed position asks native `may_build`, personal claims, and WorldGuard's
registered policy. Writes use `edit_blocks` under `hplug::audit::actor_scope` with
the real player UUID/name, so CoreProtect records them once. The CoreProtect
selection provider returns WorldEdit's inclusive bounding box for `r:#we`.

Limits: 8,000,000 scanned blocks per region, 16,384 clipboard entities, 64 MiB decompressed NBT, bounded NBT
nodes/depth. Unloaded/out-of-height blocks that cannot be read are counted as
skipped. There is no promise of a particular blocks/second rate.

## Files, configuration and fixtures

Configuration: `<config-dir>/hplug/worldedit/config.yml`; schematics currently use
`<config-dir>/hplug/worldedit/schematics/`. Read options include wand item,
max-blocks-changed default/maximum, butcher-radius default/maximum, max-brush-radius, and history size/max-blocks/expiration, max radius, polygon points, disallowed blocks and schematic saving directory.
The real config is included as a non-secret fixture, but **not every key is acted
on**: inventory usage, logging customization, scripts, snapshots, CUI, navigation
wand options and persisted sessions still need completion.

The four small real `.schem` inputs supplied by Jan are copied into the fixture:
`medieval-house-astra`, `medieval-house-opus`, `medieval-house`, `cottage`.
No jars, decompiled code, exported game data or prepared resources are committed.

## Evidence

- `nc_hp.sh cargo test -p hplug-plugin-worldedit -p hplug-plugin-worldguard --no-default-features`: **11 WorldEdit tests passed, 0 failed** (20 November). Tests load all four real files, exercise both write
  formats, masks/expressions, geometry and clipboard transforms.
- `nc_hp.sh cargo check -p hplug-plugin-worldguard`: passes for both runtime
  adapters and their dependencies at the checkpoint.
- `HP_ONLY=worldedit HP_JOBS=1 nc_hp.sh hp test worldedit` (fast profile, fresh scratch
  `HORIZON_HOME`/`HORIZON_LAUNCHER_HOME`/`XDG_*`): **`[PASS] worldedit`** on 21 November
  (`lanes/mp/mp-worldedit/evidence/hp-worldedit-3.log`). This runs all six scripts
  (`test.script`..`test6.script`): set/replace/undo/redo/copy/paste/limits, a real house
  paste with an independently decoded dirt position (and a wrong-block negative control),
  path-traversal rejection, hollow/masks/move/stack/transforms/format-first saves/smoothing,
  entity copy/paste/cut and butcher (hostile-only default, explicit animals, rejected
  switches/radii), a pristine-generation edit plus undo, and the CUI plugin-channel handshake.
  Earlier runs 1 and 2 failed only the `//butcher` checks (the test drove a break action the
  engine rejected); fixed in `2c64876a29` by using the accepted native build action.
- Pure tests do not prove engine mutation, lighting, packet synchronization, chunk
  ticket behavior, permission parity, block-entity transformations, history under
  concurrent edits, large-edit latency or Java WorldEdit parity.

Separate support commits: `672f9a5e14` (SDK rules), `5d885d5785` (legacy state
lookup), `c59aee5691` (read-only level names/source-aware protection). CoreProtect's
own audit bridge is a dependency, not included in these plugin changes.

## Notes on the checks above

Sponge v3 offset handling was corrected against the live 7.4.6 writer/reader: Offset is already minimum minus copy origin; Metadata.WorldEdit.Origin is not subtracted again. Codec coverage now includes nonzero metadata origins, biome round trips and entity format normalization. Block entities and entities are datafixed on load. Additional hp scripts cover hollow, masks, overlapping move/undo, stack, transforms, format-first saves, smoothing and empty history.

The fourth hp script checks real entity copy/paste/cut, identity-aware undo/redo, the default hostile-only butcher behavior, explicit animal removal and rejected switches/radii. Every command/assertion pair clears prior chat so an old success cannot satisfy a later check. The real-house test also includes an independently wrong-block negative control.

`test5.script` exercises a real pristine-generation edit plus undo. `test6.script` sends the actual CUI plugin-channel handshake, checks malformed input produces no payload, and expects a cuboid response. Both are part of the passing run above.
