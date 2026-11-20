# Accepted block interaction and final sign snapshots

`audit::Mutation::Interaction { material, main_hand }` is emitted from the authoritative
shared hand path only after both right-click cancellation chains finish. A later
plugin's cancellation cannot leave an earlier CoreProtect click record. It describes
an accepted click, not a promise that vanilla subsequently changes a block. Door
upper halves normalize to the lower half. This is an observer; it cannot cancel.
CoreProtect restricts ordinary click records to its supported interaction group and
main hand, with player-interactions/per-world config gating.

SignChanged now carries eight final stored plain lines, front then back, after plugin
rewrites and formatting removal. `front` still identifies the edited side. This makes
co_sign's line_1 through line_8 match actual stored text instead of unfiltered input.
The change is additive except for this formerly undocumented side-only line payload;
CoreProtect is the only subscriber in the pinned shared tree.

Disabled observation adds no formatting/allocation and only the opt-in branch. The
material name is cloned only when active. Whole-hand latency is not measured; the
existing snapshot/observer metrics apply to block mutations rather than clicks.
Protocol coverage is pending: lever, cancelled lever, plain-stone exclusion, final
sign formatting/both-face storage and waxed-edit refusal will be checked independently.
