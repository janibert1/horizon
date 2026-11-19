# SDK region rules: growth and entities

This additive SDK adapter uses existing native cancellable hooks; it adds no engine hook.
Growth is classified from its resulting state (grass/mycelium/vines/mushrooms/dripstone/amethyst/sculk/crops), with separate leaf decay. Entity block changes distinguish enderman, ravager, snow golem, wither and dragon. Trampling, sleeping, mounting, hunger decrease and healing dispatch region rules as well.

New entities dispatch mob-spawning/deny-spawn, vehicle-place or tnt rules. Loaded entities are deliberately excluded. Native entity-join can occur between tick phases for some kinds, so this is not a promise that every entity was cancelled before entering a list. The existing potential-spawns hook still prevents natural spawning before generation. The generic healing hook has no heal cause: the adapter exposes health-regen, while exact natural-health-regen enforcement requires cause information.

No listeners means native behavior remains unchanged. WorldGuard subscribes through the existing region-rule callback. Runtime and integration validation are pending the shared warm engine build; do not interpret this draft as test evidence.
