# Bounded committed source lineage

Retain at most 65,536 observed source identities (dimension + position) while
subscribed. Fluid/fire spread hints carry their actual source's player UUID;
subsequent burn/level hints preserve it. Piston changes use the piston origin.
Commit-only updates prevent canceled or failed mutations creating ownership.

Add a default-none LevelAccess feature observer scope and hold its returned RAII
guard through configured-feature placement. The gameplay implementation uses the
sapling/fungus source actor, attributing all branch/leaf writes to that feature.
The guard restores attribution even on panic. No subscriber means no lineage
locks, copying, map allocation or observer guard allocation.

The bounded cache is process-local, not a persisted ownership database. Evicted
or pre-restart source identities fall back to environmental attribution. Only
loaded, observed source relationships are asserted; no nearby-player guessing.
