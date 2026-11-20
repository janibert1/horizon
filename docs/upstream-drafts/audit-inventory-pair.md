# Atomic main/ender inventory replacement

`Host::audit_replace_inventory_pair(uuid, expected, replacement, expected_ender, replacement_ender)` compares all 41 main/armour/offhand slots and all 27 ender slots before replacing either. Conflicts return false without changing either inventory. Live edits happen within one server turn; offline edits use one player-file write. Selected hotbar, cursor and crafting slots are preserved. Existing player eligibility and autosave guards apply.

This additive API supports conservative reversal of historical ender-chest transfers without duplicating items by updating only one side. It performs no work unless called. No claim of transactionality across a world save and a separate plugin journal is made.
