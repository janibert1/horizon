# Real preview packets and item drops in protocol fixtures

Add `clear-blocks` and `expect-block X Y Z STATE_ID` / `expect-block-not` to
hp-client. These observe actual BlockUpdate packets; absence does not satisfy
the not-equal assertion. CoreProtect pairs them with authoritative server-side
conditions so a preview cannot be mistaken for a real world mutation.

Add `drop` for the real serverbound drop-one-item player action. This exercises
accepted item logging and inventory rollback without calling plugin internals.
