# Draft: committed dedicated container clicks and player command scope

Follow-up to audit-container-observer.md and audit-entity-observer.md; no upstream filing.
The real hp test exposed two additional authoritative paths. Normal dedicated chest clicks use the
hub container engine, bypassing Game::menu_session. Capture its existing before/after container
slots after container_click/away-menu completion, split double chests into physical halves, and
emit changed slots with the actual guest UUID/name. Canceled and unchanged transactions emit nothing.
Vehicle placeholder inventories are excluded. No subscriber: no new snapshots or actor allocation.

Manual guest command execution calls enter_guest directly, so it now establishes an audit scope
for command dispatch. Direct command mob deaths retain the command actor instead of the outer
world tick's environment actor. Finally, Game::menu_session commits its slot before notifying
observers; its additional ItemStack clone exists only for a subscribed changed physical slot.

Real protocol regressions cover chest add/remove rollback/restore and command cow death recreation.
The lane document records final results and the remaining non-mob/machine coverage limitations.
