# Atomic player inventory rollback snapshots

Add `Host::audit_replace_player_inventory(uuid, ender, expected, replacement)`.
It uses the existing live/offline inventory transaction helper, compares every
slot before writing, and preserves selected slot, cursor and crafting contents.
It refuses incorrect snapshot lengths and conflicts without partial slot writes.
CoreProtect uses this for quantity rollback and durable undo; existing setInventory
semantics deliberately clear cursor/crafting and are unsuitable for that purpose.
