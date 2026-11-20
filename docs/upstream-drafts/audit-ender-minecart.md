# Committed personal ender transfers and minecart lifecycle

`audit::Mutation::EnderTransfer { withdrawn, stack, amount }` observes accepted ender-menu slot changes after the real click. Stack identity/count differences produce exact quantity deltas, with the acting player's UUID. CoreProtect records the original item action codes4 (withdrawal) and5 (deposit), and reverses both main and ender stores with its atomic paired snapshot API. No event is emitted for unchanged/cancelled clicks.

Extend existing EntityPlaced/EntityKilled observers to player/dispenser minecart placement, dispenser boats, accepted cart destruction, void removals and TNT/arrow detonation paths. TNT priming alone is not destruction. Snapshots are captured before removal and emitted after the transition; command removal already has its own observer and is not duplicated. There is no allocation or NBT encoding when audit observation is inactive.
