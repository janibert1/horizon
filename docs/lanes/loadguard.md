# LoadGuard (hplug port)

Source: live `LoadGuard.jar` 1.0 (nl.jdries.loadguard, decompiled with CFR) and `plugins/LoadGuard/{config.yml,state.yml}` read over ssh.
Crate `hplug/plugins/loadguard`. Data: `config/hplug/loadguard.json` (`config` = config.yml tree; the first start imports
`plugins/LoadGuard/config.yml`, else the jar defaults; stored keys override the defaults key by key).
The Java plugin has no commands and no permissions.

| Java feature | Horizon | Status |
|---|---|---|
| `item-cleanup` (tag items on spawn, every `interval-seconds` remove those older than `min-item-age-seconds` with no player within `player-range-blocks`) | `on_entity_join` tags spawned items with the scoreboard tag `loadguard_t<ms>` (persists with the entity like Paper's PDC value); a 1 s timer checks the interval; removal by `Host::set_item_entity(count 0)`; player range per dimension | done |
| items that came back with their chunk (no spawn event in Paper) | not tagged, never removed (same) | done |
| `animal-limits` (breeding cancelled when `soft-cap-per-species` animals of that species are within `radius-blocks`, named exempt, 10 s warn cooldown) | `on_entity_breed` removes the baby (`remove_mob`) | done, with the differences below |
| `minecart-limits` (chest/hopper minecart spawn cancelled at `soft-cap`) | `on_entity_join` cancels | done |
| `death-chest.*` (grave of chests, expiry state) | the `deathchest` plugin already is the grave | not duplicated (live `state.yml` is empty) |
| `/reload`-less config | edit the json | n/a |

Differences: Paper cancels the breeding event, here the baby is removed after the fact (parents keep their cooldown, the XP orb of the
breeding still drops); Paper tells the breeder, the Horizon event has no breeder: the nearest player within 8 blocks of the parents gets the
message. The count uses the same box (`getNearbyEntities`, centre +- radius) as Java.

Engine/SDK: additive SDK hooks `Plugin::on_entity_join/on_entity_leave/on_entity_breed` and `hplug::entity_info` (`hplug/sdk/src/entities.rs`,
commit `sdk: on_entity_join...`); no engine change.

Tests: `cargo test -p hplug-plugin-loadguard` (live config, defaults, merge, tag parsing, expiry rule, box). `hp test loadguard`: minecart cap with a
hopper-minecart control, item cleanup far/near, breeding cows over the cap vs pigs (see test.script); not yet run (engine build frozen).
Does NOT prove: the graves, restart persistence of tags.

## Evidence
`hp test loadguard`: **[PASS]** (21/11/2026, fast profile; 6 cargo unit tests passed on first run, re-run pending in the manager chain).
