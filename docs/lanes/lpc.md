# LPC (hplug port)

Source: live `LPC.jar` 3.7.2 (PM2; decompiled with CFR, `com.infiniteplugins.lpc.LPC` + `PaperChatListener`) and `plugins/LPC/config.yml`.
Crate `hplug/plugins/lpc`; data `config/hplug/lpc.json` (`config` = config.yml tree, imported from `plugins/LPC/config.yml`; `/lpc reload` imports again).
Live config note: the file's `format:` / `log-console` / `chat-radius` / `use-display-name` keys are NOT read by the jar (it reads `chat-format`, `group-formats.<group>`,
`clear-chat-message`); the effective format is therefore the jar's default `{prefix}{name}&r: {message}`.

## What Horizon already gives (plugin `perms` + `hplug::refresh_display_name`, plugin `tab`)
The name in every chat line is `prefix + nickname + suffix` from `permissions.json` (LuckPerms stand-in), refreshed on join and on every `/lp` change. So prefix, suffix
and `meta` reach chat and Tab without LPC.

## Equal / not equal to the Paper plugin
| Java feature | Horizon | Status |
|---|---|---|
| line shape `[Prefix] Name: message` (`chat-format`, `group-formats`, `{prefix} {suffix} {prefixes} {suffixes} {world} {name} {displayname} {username-color} {message-color}`) | the engine renders every chat line as `<name> message` (vanilla `chat.type.text`); a plugin can only replace the message text | **not equal**: prefix/name/suffix are there, the brackets and the `: ` are `<` `>` and a space. `/lpc debug` prints what Paper's format would show (`Paper format would show: ...`). Closing the gap needs an engine change (a server-side chat type decoration), not a plugin |
| `lpc.colorcodes` (`&a`), `lpc.rgbcodes` (`&#rrggbb`, `&x&r&r...`): allowed or stripped, 4 combinations | `Plugin::on_chat_decorate` (new SDK wrapper of the engine hook `chat_decorate`) replaces the message text; hex is shown in full colour; the nodes default to false even for ops, as in plugin.yml | done (unit-tested matrix; the signed body stays the original) |
| `{message-color}` meta in the format | prefixed to the message when a configured format contains `{message-color}` | done |
| `/lpc reload` (`lpc.reload`), `/lpc clear` (`lpc.clearchat`: 100 empty lines + `clear-chat-message`), `/lpc debug <player>` (`lpc.debug`) | done; ops and the console pass, others need the node in `permissions.json`; anything else answers `Usage: /lpc <reload|clear|debug>` | done |
| PlaceholderAPI expansion in the format, warnings about other chat plugins, `chat-radius`, console message logging | not applicable | n/a |
| Tab completion | none (usage kinds only) | gap |

Tests: `cargo test -p hplug-plugin-lpc` (hex forms, colour/strip matrix, placeholders, group format pick, colour runs); `hp test lpc` (usage text, reload, debug unknown/known player incl. `Has lpc.colorcodes: false` for an op,
clear). Does NOT prove: that a coloured message reaches other players (the harness client shows chat as an untranslated key without arguments).

## Evidence
`hp test lpc`: **[PASS]** (21/11/2026).
