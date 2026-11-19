# Registry names in read-only protection hooks

WorldGuard must distinguish water from lava in `block_spread`, which reports
`kind = "fluid"`. `LevelHost` previously exposed a numeric block-state ID but no
registry name. Add `LevelHost::block_name(state) -> Option<&str>` with a default
`None`, and implement it from `GameLevel`'s existing facts table. Existing host
implementations remain source-compatible.

The hplug `on_region_rule` adapter uses this for initial fluid spread and
snow/ice/coral/copper changes; it also exposes the existing cancellable piston
hook. `on_explosion_source` preserves the native explosion source kind so region
flags for creepers and TNT do not interfere with one another. No vanilla logic
or mutation order is changed.

Validation: `nc_hp.sh cargo check -p hplug-plugin-worldguard` passes. The lane hp
script checks block protection, but does not yet prove fluid, piston, environmental
or explosion behavior in a running server.
