# Committed non-mob decoration and vehicle snapshots

Reuse the existing EntityPlaced/EntityKilled observer payload for armor stands,
frames, paintings, boats, minecarts and kept entities. Capture only while an audit
scope is active. Placement snapshots follow complete item/NBT application;
destruction snapshots are captured before removal and emitted after acceptance.
Frame support loss/explosions, armor stand breaks and boat destruction use the
same paths. Command/native summons report the completed root.

Add `Host::audit_remove_entity(dimension, uuid, kind)` for identity-checked,
loot-free rollback removal in any loaded level. It refuses players and unsupported
entity kinds. Existing public remove methods keep their previous semantics.
