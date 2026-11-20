# Native audit Host registrations

The `audit_services.json` generator fragment exposes the new engine methods as additive `Host` helpers: `audit_replace_player_inventory`, `audit_replace_inventory_pair`, `audit_preview_block`, and `audit_remove_entity`. Each maps to the engine method documented in the companion drafts; no whole SDK source copy is required. Registration is necessary in addition to the engine's `@API` documentation markers.
