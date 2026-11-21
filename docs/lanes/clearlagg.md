# ClearLagg = ClearLag++ 1.14.4 (hplug port)

Source: live `ClearLagg.jar` (ClearLag++ by fernsehheft, plugin.yml name `ClearLag`, decompiled with CFR) and `plugins/ClearLag/{config.yml,messages.yml,playerdata.yml}`
(config layout 1.8.0, read over ssh; no webhook configured). Crate `hplug/plugins/clearlagg`. Data `config/hplug/clearlagg.json`: `config`, `messages`, `prefs`;
the first start imports the three live files, the jar's defaults sit under them (`defaults/`), keys and messages keep their names.

Live state worth knowing: auto-clear every 300 s, items only, 31 protected items (netherite, diamond, ...), entities PIG/SHEEP/COW/CHICKEN/COPPER_GOLEM excluded,
`messages.broadcast-enabled: false` (no countdown is sent live), death-item-protection 600 s, mob-spawn-limiter 30 hostile / 20 passive per 4 chunks, redstone/farm/
fast-clock/hopper/tnt optimisations on, boss bar on, dynamic view distance on; everything else off.

## Commands (`/clearlag`, alias `/cl`; permissions `clearlag.all|<sub>`; ops and console pass)
| Sub | Status |
|---|---|
| (none) help, `info`, `reload`, `nextclear`, `topworld`, `specs`, `cpu`, `ram` | done (cpu/ram from `/proc`, RAM = this process's RSS, "total" = machine memory; history 1 s samples, 1 h) |
| `clear <items/entity/all> [--preview]` | done: auto/manual lists, death-item protection, named/bred/tagged exclusions, preview with top types and worlds |
| `killmobs <evil/good/all>` | done (same hostile list as the jar; exclusions named/bred/tagged) |
| `nuke [radius]` | done (cube like `getNearbyEntities`); differs: displays, interaction/marker and mannequin entities are never removed (other Horizon plugins keep them) |
| `chunkfinder <n>` | done, synchronous |
| `togglemessages`, `togglesound`, `togglemessage` (CHAT/TITLE/ACTIONBAR), per-player prefs | done, saved in `prefs` |
| `timerules`, `worldprofiles` (+ `world <w> on|off|status`), `validate`, `snapshot` | done (snapshot writes a log line; validate checks the main ranges/lists, not every key) |
| `history <30m/24h/7d>` | done in memory while `metrics-history.enabled` (no sqlite file) |
| `gui` | chat summary instead of the chest menu |
| `web`, `profile` | answer with the jar's `web.disabled` / `profiler.spark-missing` texts (no dashboard, no Spark) |
| `unloadchunk`, `bossbar` | gap: the engine offers neither a forced chunk unload nor a boss bar to plugins; they answer `unloadchunk.fail` / a notice |

## Behaviour
| Java | Horizon |
|---|---|
| auto-clear timer, countdown at `countdown-messages-at`, chat/title/action bar, sounds (`Sound` constants mapped to ids), success line, skip-if-empty, excluded worlds, per-world profiles, time rules (day/night/event, multipliers, `max-removals-per-cycle`), recent-activity protection | done |
| clear selection: items by list (black/white), entities by list, never players, fishing hooks, armor stands, item frames, COPPER_GOLEM | done; plus Horizon-only immunity of displays/interaction/marker/mannequin |
| death-item-protection (items dropped within 3 blocks and 3 s of a death get a `clearlag_death_<ms>` tag, kept `protection-duration-seconds`) | done (Paper tags item metadata at the death event) |
| `mob-spawn-limiter` (hostile/passive per 3x3 chunks, cancel the spawn) | done through `on_entity_join`; counts come from a table refreshed each second (spawn reasons, per-world/WorldGuard overrides and `per-type-mob-caps` are not read) |
| performance-warnings (TPS below threshold -> staff with `clearlag.warnings.receive`, log) | done (TPS from `Host::tick_stats`) |
| tnt-no-drops, redstone limiter, fast-clock detector, hopper cooldown (8 = vanilla), farm limiter, liquid/fire limiters, dynamic view distance, bossbar meter | not ported: no Horizon hook (`BlockRedstone`, explosion yield, block growth type) or API |
| mob stacking, AI optimisation, villager throttle, item merge, XP merge, projectile limiter, anti-physics, vehicle/tile-entity/spawner/piston/breeding/dispenser limiters, auto-unload, anti-crash items, packet limiter, web dashboard, Discord webhook, auto-updater, hooks for other plugins | not ported (all off live except what is listed above); their config keys are kept |

Engine/SDK used: `Plugin::on_entity_join` (+ `hplug::entity_info`) from the lane's `sdk:` commit; `Host::level_entities`, `levels`, `set_item_entity`, `remove_mob`, `title`, `play_sound_to`, `tick_stats`.
Tests: `cargo test -p hplug-plugin-clearlagg` (colour/hex translation, time formats, sound ids, hostile list, list modes, day window, chunk ranking, /proc readers, live config reading, validation, spawn limiter table);
`hp test clearlagg` (commands, preview, manual clear with excluded diamond, killmobs with named/cow controls, nuke, an auto cycle, spawn cap). Does NOT prove: countdown broadcasts, titles/sounds, per-world profiles and time rules end to end.

## Evidence
`hp test clearlagg`: last run 21/11 passed all checks except the kill-mobs control (cows are bred-excluded like Java); test changed to bats, rerun pending in the manager chain - NOT yet PASS.
