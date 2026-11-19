# Committed audit observations: growth, fluid updates, spawn eggs, quiet commands

Additive follow-up to audit-block-observer.md and audit-entity-observer.md.

- Accepted `block_grow`, leaf decay and fluid-level pre-events attach position-local attribution hints.
  Observers still fire only at a successful resident write. Fire spread/burn, piston source/destination
  and explosion scopes use the earlier implementation. A hint alone never produces an audit record.
- `Mutation::EntityPlaced { kind, uuid, nbt }` reports successful player/block/fluid/offspring and dispenser
  spawn eggs after custom item/entity data has been applied, with the full mob tree. Spawn cancellation
  removes the mob before this observation. Non-mob entity placement is not covered by this follow-up.
- Accepted quiet command batches publish the same command observation as typed commands, after native
  cancellation. No chat output or cancellation behavior changes.
- Actual state and block-entity SNBT formatter cost is measured only when an observer is active.
  `snapshot_metrics()` returns separate cumulative plain/block-entity sample count, total ns and max ns.
  Disabled observers incur no timer or formatting work. These timings exclude dispatch and queue admission.

No upstream issue filed. CoreProtect protocol scripts exercise the enabled observer; measurements and exact
coverage limitations are recorded in docs/lanes/coreprotect.md after the shared runner is available.
