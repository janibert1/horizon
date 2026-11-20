# Viewer-only block previews

Add `Host::audit_preview_block(player, dimension, pos, state)` for one-viewer
BlockUpdate packets. `Some(state)` validates a canonical block state with the
existing command parser; `None` sends the current authoritative state. It never
edits the world, refuses unloaded columns and viewers in another dimension, and
supports parked loaded levels through the existing level swap helper.

CoreProtect keeps bounded, expiring preview plans and resends authoritative
states on cancel/apply. Block-entity contents are not changed by a preview.
