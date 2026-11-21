# Serverwars 1.4.0 (serverwars.net): Horizon port (`hplug/plugins/serverwars`)

Source: `/home/jan/minecraft/plugins/Serverwars-1.4.0.jar` (Kotlin, Paper plugin, decompiled with CFR) and its data
(`config.yml`, `lang/`). The "minigame" is not in the jar: Serverwars is a **client of the external service**
`https://serverwars.net/sunset/v1`. The plugin keeps one lobby per server, queues it on the service, and moves the
players to a game server of the service with the vanilla `transfer` command. The port is the same client.

## Java feature -> Horizon

| Java | Horizon | status |
|---|---|---|
| `/serverwars` (alias `/sw`), brigadier tree | `serverwars [args:text]` + alias `sw`, own subcommand parser; a node whose requirement fails answers "Unknown or incomplete command" like Brigadier hides it | done |
| `config reload` (`serverwars.commands.config.reload`) | leaves the queue, reloads config + language, re-fetches game types and the server | done (also refetches game types when none are known) |
| `lobby` menu (54 slots), creator stepper (access, then game), game/access selectors | virtual chest menus (`open_menu`), same slots, items, names, lore, 8-tick click cooldown | done, **not clicked in a test** (hp-client has no menu click for plugin menus here) |
| `lobby create <access> <game>`, `set access|game`, `invite <p>`, `invite accept|decline`, `uninvite <p>`, `join [p]`, `leave`, `kick <p>`, `delete [confirm]` | same, same checks, same language keys, messages and arguments | done; 11 hp checks + unit tests of every rule |
| `queue enter|leave`, `tournament ready|unready`, `match enter [p]` | same; API calls on threads (`curl`), SSE streams (`queue/<uuid>` 10 s idle, `matches/<uuid>/status` 2 min idle) | done; API failure paths tested, **a live match was NOT played** (needs a secret + a real opponent) |
| Queue cooldowns (30/80 ticks, 50 for tournament), queue timer action bar (mm:ss), lobby status action bar (40 ticks) | same | done |
| Match open -> `transfer <slug>.<host> 25565 <name>` for everyone, then the lobby is deleted | same (`transfer_on_match_ready`), slug/host/name sanitised as in Java | done; `transfer` is the engine's vanilla command, `accept-transfers` is read from server.properties for `transferIP` |
| Join: open-lobby announcement, "match active" notice; quit: leave the lobby | same | done |
| Sounds (UI click, toasts, beacon, end portal, goat horn) | `playsound` through the console at the player | done |
| MiniMessage language files `lang/en_US|nl_BE.properties` | embedded; `mm.rs` handles color/hex, bold, underline, click (run_command, open_url...), hover show_text, newline, shadow (ignored); `java.text.MessageFormat` quote and `{n}` rules; error/success prefix | done, 5 unit tests |
| Permissions tree (`serverwars.commands.*`, defaults) | children chain checked by the permission file; `default: true` nodes honoured | done |
| `config.yml` (`locale`, `server_secret`, `transfer_on_match_ready`, `server_ip`) | `config/hplug/serverwars.json`; missing keys are read from the old `plugins/Serverwars/config.yml`; the secret is never logged | done |

Extra config keys (not in Java): `backend_url`, `minecraft_server_ip` (the plugin.properties values) and the test aids
`game_types_override`, `server_override`.

## Differences and gaps (honest)

- Cooldown overlays on the menu items (`player.setCooldown(material, ticks)`): no engine API; the cooldown itself works.
- Unconfirmed `delete`: the warning text comes from the language key; Java's CFR output lost the message arguments of
  several messages, they were reconstructed from the `{n}` placeholders of each template (invite messages: invitee,
  inviter; join/leave/kick: name, count, 10).
- A message key the language file lacks (`command.lobby.error.not_a_player`) shows the key, as Java does.
- No compression or TLS stack in the engine: HTTP is `curl` on a thread (same as the other plugins), so `curl` must exist.
- The Java invite self-check never matches (it compares a Participant with a UUID); inviting yourself ends at "already in
  the Serverwar". Kept.

## What the tests prove

- `cargo test -p hplug-plugin-serverwars --lib`: 18 tests: MiniMessage/MessageFormat, every lobby rule, queue
  preconditions, transfer line sanitising, API body/response parsing (the game-type JSON is the live API's answer of
  19/11/2026), language keys, menu items parse as real items.
- `hp test serverwars` (`test.script`, `test2.script`): see the PR for the result lines. The backend in the fixture is
  `127.0.0.1:9`: queue entry must fail with "Something went wrong" (negative path), game types and the fake server
  come from `game_types_override` / `server_override`.
- NOT proven: a real queue/match against serverwars.net, the menus by clicking, SSE parsing against a live stream.

## Test evidence

- hp test serverwars: `[PASS] serverwars` (2 scripts, 37 assertions incl. negative controls) on 21/11/2026, fast profile, scratch homes; unit tests 18/18.
- Test tool: `hp-client` ops `payload`, `expect-payload`, `expect-payload-none`, `payload-dump` (engine-patches/mp-g4b).
- Pitfall found by the tests: the engine delivers a plugin message at the next tick, so a test must `wait 1` between a `payload` and a command that depends on it.
