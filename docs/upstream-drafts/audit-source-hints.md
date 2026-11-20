# Draft: preserve accepted mutation sources through nested world calls

Follow-up to audit-block-observer.md. No upstream filing. Nested scopes for the same world and actor
share their position-local source hints; a committed mutation consumes its hint exactly once. A different
actor or dimension gets a new hint map. This keeps a bucket/entity callback's cause when the actual write
enters Game::with_level, while preventing the next unrelated write from inheriting an old cause.

Accepted native_bucket_empty/native_fill_bucket callbacks mark bucket sources; accepted
native_entity_change_block_v2/v3 mark entity changes (falling_block maps to block-movement). Cancelled
callbacks add no hint. An accepted hint alone still emits no row: the resident change must commit.
Actor UUIDs survive the hint; environmental names identify their entity type. No subscription means no
snapshot allocation, and dynamic entity names are formatted only inside the active-observer guard.

The existing committed-observer unit now checks nested hint propagation and single-use consumption.
Per-source configuration policy has pure tests. Protocol coverage and honest attribution/lineage limits
are recorded in docs/lanes/coreprotect.md.
