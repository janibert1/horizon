# Asynchronous pristine chunk generation

Adds `Host::pristine_chunk(dimension, chunk, callback) -> bool`. It uses the open level's terrain generator on the existing native task pool, produces a decorated column without installing/saving/loading it, and returns a palette, vertical block runs and block entity SNBT on the server thread. The client, a different dimension, absent generator, and out-of-world coordinates are refused.

WorldEdit requests one column at a time and applies only selected positions via budgeted, protected, audited edits; undo remains ordinary block/NBT history. Cancelling an edit drops the result receiver after its worker finishes. The API generates a 5x5 proto neighbourhood and decorates the target's nine neighbours, retaining feature spill. Structures, feature order parity with arbitrary past generator versions, entities and biome replacement need further parity evidence. No claim of those outcomes follows from compilation alone.

The native helper compiled in the shared engine build. Its additive Host fragment is registered, and `nc_hp.sh cargo check -p hplug-plugin-worldedit -p hplug-plugin-worldguard` passes (20 November). A real generation/undo protocol fixture is queued. The feature is not considered proved until those results pass. No concurrent engine build was launched by this lane.
