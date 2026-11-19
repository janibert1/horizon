# Draft: accepted messages and committed item transfer audit

Follow-up to the opt-in audit observer bus; target arismoko/horizon, not filed.

`Mutation::Chat` is published after secure-chat validation, built-in filtering and both cancellable
player-chat hooks, before the accepted message is broadcast. `Mutation::Command` is published after the
cancellable command hook for a normal typed guest command, including commands which later fail parsing.
Consumers must redact authentication secrets before persistence. Quiet command batches remain a gap.

`Mutation::Item` reports full stack SNBT and the actual accepted quantity. Player drops publish only after
the cancellation gate and the item was thrown. Full/partial pickups publish only after inventory insertion;
refused pickups and full inventories emit no event. The local/integrated player and network guest paths are
covered; callbacks must enqueue only. No subscription means no stack cloning or encoding.

Verification: package cargo check; real protocol item/chat tests pending off-peak shared target.
