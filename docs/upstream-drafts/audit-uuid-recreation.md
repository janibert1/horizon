# Live UUID lookup after recreation

CoreProtect rollback recreates a removed entity with its historical UUID before the
engine's deferred persistence cleanup has removed the old id. `uuid_holder_here`
previously selected the first remembered UUID, then returned None if that id was
dead. Hash-map iteration made the recreated entity disappear from native UUID
lookup intermittently, preventing restore/removal despite its visible existence.

The lookup now continues past dead/unsupported remembered ids to find a live
holder. No API or gameplay mutation changes. A resource-backed engine test models
several stale holders before a living one and checks UUID lookup, accepted audit
removal and subsequent absence. Existing CoreProtect protocol fixtures independently
exercise cow and armor-stand kill/recreation/restore; the minecart fixture does too.

No subscribers means no extra audit cost; this change affects only explicit native
UUID queries. Lookup still scans the existing persistence map, with no new index
or per-tick work. Large-map query latency has not been benchmarked.
