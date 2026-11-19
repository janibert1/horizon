# Draft: committed mob death snapshot and sign text observers

Target: arismoko/horizon; not filed. `Game::mob_died` emits after the cancellable death gate passes, with
world/position, stable UUID, entity kind and saved SNBT. Saved health is restored to the living maximum.
CoreProtect can recreate a killed entity with `summon_with_uuid` and refuses an already existing UUID.
Sign text emits after permission/wax/editor checks, chat filtering, cancellation and rewrites; cancelled
sign updates do not create audit rows. The observer records both the edited side and committed lines.

Remaining limits: complete killer attribution for delayed damage, passenger UUID references, player deaths
and non-mob entities need further validation/instrumentation. Scope attribution is the current cause when
no reliable killer snapshot has been supplied. No observer means no snapshot encoding.

Validation: package cargo check; death and sign protocol proof pending off-peak build.
