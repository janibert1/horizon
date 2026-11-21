# Vivecraft Spigot Extension 1.3.15-1: Horizon port (`hplug/plugins/vivecraft`)

Source: `/home/jan/minecraft/plugins/VivecraftSpigotExtension.jar` + `Vivecraft-Spigot-Extension/config.yml`
(decompiled with CFR). The Velocity side (a separate Vivecraft Velocity extension jar on the proxy) is not part of this
plugin and stays on the proxy.

## Java feature -> Horizon

| Java | Horizon | status |
|---|---|---|
| Channel `vivecraft:data` (28 payload ids), all C2S/S2C codecs | `proto.rs` (bytes checked by tests; state/FBT layout; legacy `Vivecraft` clients' 3-packet data) | done |
| Handshake: VERSION, REQUESTDATA, CLIMBING, TELEPORT, survival teleport override, world scale override, third-person item overrides, CRAWL, ATTACK_WHILE_BLOCKING, VR_SWITCHING, DUAL_WIELDING, SERVER_VR_CHANGES, NETWORK_VERSION (protocol range 0..8, legacy mode) | same order and contents | done; **hp test sends a real VERSION and checks the replies byte by byte** |
| Per-player state: VR/seated, draw, world/height scale, active hand, crawl, damage-direction wish | kept per player | done |
| VR player state (head, hands, full-body trackers) forwarded to Vivecraft players in range (`(viewDistance+1)*16`, same dimension), `sendData`, `sendDataToOwner`, FBT only for clients that know it, position offset for pre-1.16 legacy clients | `tick` fan-out as UBERPACKET | done (one-client test: owner copy) |
| IS_VR_ACTIVE hot switch, `vrSwitching.enabled` | tracked, others told, groups updated | done |
| Teleport movement packet (`teleport.enabled`) | `tp` to the absolute position | done; **food exhaustion not applied (no engine API)** |
| Kicks after `messageAndKickDelay`: `vr_only`, `vive_only`, `minViveVersion`, `allow_op` | `kick_reason` rules + `join_check`; re-evaluated when those settings change | done, unit-tested; the live kick of a real client is NOT tested (an op is exempt and the test has one client) |
| Welcome / leave / death messages (`messages.*`, `&player`) | broadcasts | done except `deathByMob*` (the killer's name is not in the death hook; plain death lines are used) and replacing the vanilla death message (it is added) |
| Permission groups `vive.vivegroup` / `vive.non-vivegroup` (Vault) | edits `permissions.json` (the `perms` plugin) when the group exists | done, unit-tested |
| PvP matrix `pvp.*` + `vivecraft.no-pvp-*` nodes | `on_damage` (victim and attacker players) + cached node grants | done, unit-tested; note permission nodes are cached for a second |
| `/vivecraft-server-config` (`vive`, `vse`), op: `help [path]`, `list [withVersion]`, `reload`, `<path> get|set|reset|add|remove`; range/enum validation, `needsReload` note, per-setting update packets to clients, rejoin rule for old clients (`kickPlayersOnSettingUpdate`) | `config.rs` holds all 84 settings with defaults, ranges and enums; tooltips from the shipped language file | done; hp test drives it |
| Config file | `config/hplug/vivecraft.json`; first start imports the Paper `config.yml` (verified: the live file loads to exactly the defaults, except the legacy block list) | done |
| PlaceholderAPI `%vivecraft_mode%`, `VRAPI` | Rust functions `vivecraft::mode_of`, `is_vive_player`, `is_vr_player`, `send_haptic` for other plugins | API only (no PlaceholderAPI on Horizon) |
| Climbing/jumping packets (fall distance reset, hunger), crawl pose, dual-wielding item swap, aim override, projectile aim from the controller, dropped-item direction, bow/headshot multipliers, boots damage, roomscale shield blocking, attack-range and creeper/enderman changes, climbey recipes (claws/boots), debug particles, update check, spigot movement thresholds | **not ported**: they need engine hooks Horizon does not have (entity AI, projectile launch, damage amount change, item override, custom recipes, fall distance). The settings exist and are sent to clients where the Java plugin sends them | gap, listed here, nothing faked |

## What the tests prove

- 18 unit tests: payload bytes, FBT state round trips, version parsing/ordering, all kick rules, the PvP matrix,
  handshake order, update packets and the rejoin rule, group editing, config validation, language/help keys.
- `hp test vivecraft`: a real VERSION packet over the plugin channel, the reply bytes (version string, request data,
  teleport, crawl, attack-while-blocking, dual wielding, network version), `list`, the teleport request moving the
  player, VR state echo to the owner, seated switch, every config command path with its answers and packets, the
  hot switch to non-VR, and garbage packets that must not break anything.
- NOT proven with a real Vivecraft client (none exists for 26.3 here).

## Test evidence

- hp test vivecraft: `[PASS] vivecraft` (1 script, 34 assertions, real `vivecraft:data` bytes both ways) on 21/11/2026; unit tests 18/18.
- Test tool: `hp-client` ops `payload`, `expect-payload`, `expect-payload-none`, `payload-dump` (engine-patches/mp-g4b).
- Pitfall found by the tests: the engine delivers a plugin message at the next tick, so a test must `wait 1` between a `payload` and a command that depends on it.
