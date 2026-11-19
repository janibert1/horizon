# Draft: committed resident/bulk block audit observers

Target: arismoko/horizon old hplug branch, no upstream filing yet. CoreProtect requires committed transitions,
not cancellable intent events. `horizon_client::audit::subscribe` receives canonical state strings and saved
block entity SNBT before/after resident `World::set` and bulk `World::edit_runs` writes inside an authoritative
scope. `Game::with_level`, `tick_world`, `as_guest_with_host` and plugin bulk edits establish the scope.
Failed, out-of-height, unloaded, cancelled-before-write and unchanged writes emit nothing. No subscription:
one enabled branch, no formatting, allocation or NBT capture. Observers cannot cancel and must only enqueue.

Scopes restore on unwind, callbacks isolate panics, `suppress()` prevents recursive rollback logging.
Fire/fluid/piston pre-events attach position-local attribution hints; no record is emitted unless a write commits.
A plugin can use `hplug::audit::for_plugin` to attribute its synchronous edits or `log_block` for external edits.
Do not emit manually for engine-observed writes. Arbitrary edits outside an authoritative scope are not observed.
Placement adds a second transition if applying item data changes the newly placed block entity.

Validation: package cargo check; render audit unit tests and hp protocol proof pending the permitted off-peak build.
The queue benchmark measures admission only; full event/NBT timing is not yet measured.
