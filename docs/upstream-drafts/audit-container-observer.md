# Draft: committed container deltas and compare-and-set audit services

Target: arismoko/horizon; not filed. Player menu commits publish physical block/slot before/after stack SNBT.
Hopper eject/pull publish deltas only after the transfer succeeds, not a temporary take that is put back after
rejection. Double chests resolve the real physical half. The opt-in observer bus is shared with block auditing.

Host `audit_container(dimension,pos)` reads exact slots of one physical container. Host
`audit_replace_slot(dimension,pos,slot,expected,replacement)` compares full stacks, including components,
then marks the container dirty. It refuses conflicting contents, missing slots, clients and unloaded levels.
These additive helpers are catalogued in `tools/native-hook-fragments/audit_services.json`.

Coverage limits: decorated-pot saved slots, vehicle container placeholder positions, arbitrary plugin direct
slot mutation, dispenser paths and every autonomous machine are not yet comprehensively instrumented.
Validation: package cargo check; successful/failed transfer and rollback protocol tests still required.
