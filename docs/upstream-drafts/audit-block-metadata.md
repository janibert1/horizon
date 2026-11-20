# Draft: retain container names and unrolled loot in committed block snapshots

Follow-up to audit-block-observer.md, no upstream filing. Block-entity models do not hold every saved
field. The audit formatter now merges `World.block_names` into `CustomName` and restores a saved
`RolledLoot` record into the tag, matching the authoritative block-entity read API. This is a read-only
view: it never rolls a loot table or changes world data. It still runs only for subscribed snapshots.

The protocol fixture changes a named chest after its block snapshot, verifies conflict protection,
then removes the intervening container change and rolls back the original block history. Remaining
sidecar limits (for example live hopper cooldown and transient piston data) are documented in the lane.
Validation and actual capture timings are recorded in docs/lanes/coreprotect.md.
