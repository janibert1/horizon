# Prepared legacy block-state lookup for schematic imports

The old hplug port needs to read MCEdit `.schematic` files, whose block and metadata
arrays use numeric pre-flattening IDs. `native_upgrade_block_state` accepts names
and properties, so it cannot decode these IDs. The engine already owns the full
prepared `BlockStateData` table.

`horizon_world::datafix::legacy_schematic_block_state(id, metadata)` is an additive
Rust helper returning the table's 1.13 name/properties. It refuses custom numeric
IDs above 255, metadata above 15, and an unavailable prepared table. The importer
then runs the ordinary BlockState DataFixer from 1519 to the current version.
No table, game assets or Mojang files are included in the patch.

Validation: `nc_hp.sh cargo check -p hplug-plugin-worldguard` exercises the caller
and engine API. No new test mirrors the existing BlockStateData table; its parity
harness remains authoritative. Actual legacy placement still needs an hp fixture.
