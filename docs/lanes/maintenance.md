# Maintenance (hplug port)

Source: live jar `Maintenance-Paper-5.1.0.jar` (kennytv; the server log says 5.1.1), decompiled with CFR; live
`plugins/Maintenance/{config.yml, language-en.yml, WhitelistedPlayers.yml}` read over ssh (no webhook is configured: `url: ''`).
Crate: `hplug/plugins/maintenance`. Data: `config/hplug/maintenance.json` = `config` (config.yml's tree), `whitelist` (uuid -> name),
`language` (overrides of language-en.yml). The first start imports the three live files (the default config and `language-en.yml` of the
jar are embedded). The live file keeps `maintenance-enabled: false`.

## Commands (`/maintenance`, alias `/mt`) and permissions

`maintenance.command` plus one node per subcommand; `maintenance.admin` gives all; `.bypass`, `.joinnotification`. Ops pass; other
players go through hplug's `permissions.json`. The command is registered for everybody and checks inside (as Paper does), the
console may do everything.

| Subcommand (aliases) | node | Horizon |
|---|---|---|
| `help [page]` | - | done (8 per page, header, hidden `debug`) |
| `reload` | reload | takes the data file's current text; note: it does not re-import the yaml files after the first start |
| `on [mode]`, `off` | toggle | done: "already enabled/disabled", mode change while on, mode normalisation |
| `status` | status | done incl. the timer variants |
| `starttimer|start <t>`, `endtimer|end <t>`, `scheduletimer|schedule <in> <for>`, `aborttimer|abort` | timer | done: `<t>` is minutes when digits only, else `1h5m`/`1d2h`/`30s`; < 28 days, rejects <= 0 with the jar's whisper; broadcasts at `timer-broadcast-for-seconds`; a schedule starts its end timer when it fires |
| `whitelist`, `add <name|uuid> [name]`, `remove <name|uuid>` | whitelist.list/add/remove | done; names resolve through online players, `usercache.json` and the plugin's own list |
| `setmotd [timer] [mode] <index> <1|2> <text>`, `removemotd`, `motd [timer] [mode]` | setmotd, motd | done with the jar's index/line/`<br>` rules and error texts |
| `setreason <text|none|clear|->` | setreason | done (`%REASON%`) |
| `update`, `forceupdate` | update | not ported: answers `updateFailed` (there is no jar to replace) |
| `dump` | dump | prints a summary to the sender instead of uploading to pastes.dev |
| `debug` | debug | toggles; when on it prints the motd the server list now shows (extra, used by the test) |

## Behaviour

| Java | Horizon | Status |
|---|---|---|
| `PlayerLoginEvent`: refuse unless `maintenance.bypass`/admin or whitelisted UUID, with `kickmessage` (`%REASON%` etc.) | `on_login` | done |
| `send-join-notification`, webhook `blocked_join` | done (broadcast to `joinnotification` holders; webhook by `curl`) | done / webhook untested |
| enabling kicks online players (`kick-online-players`) except bypass/whitelisted | `Ctx::kick` | done |
| `commands-on-maintenance-enable/disable` | console commands | done |
| webhook events `maintenance_status, starttimer_started, endtimer_started, blocked_join` | `curl` POST (needs curl) | done, not run (no webhook configured) |
| `continue-endtimer-after-restart` | done | not run end-to-end |
| ping message (random among the mode's list, `timer-messages` while an end timer runs and `enable-timer-specific-messages`; `%TIMER% %REASON% %MODE% %ONLINE% %MAX%`) | engine patch `Host::set_motd` (list-ping only, not written to server.properties); refreshed every second, re-rolled every 10 s | done (MiniMessage colours go to the 16 legacy colours; gradients per character) |
| player-count text (`player-count-message`) and hover lines (`player-list-hover-message`) | engine patch `Host::set_ping_extras` (version text with protocol -1, replaced sample list) | done |
| `custom-maintenance-icon` | not possible: Horizon has one favicon from its config, no per-ping override | gap |
| ServerListPlus / ProtocolSupport / LuckPerms hooks, bStats | not ported | n/a |
| tab completion | none (usage kinds only) | gap |
| MiniMessage in messages | converted to `§` colours (formats are dropped in chat because hplug's text only keeps colours) | differs |

## Tests

* `cargo test -p hplug-plugin-maintenance`: the YAML subset reader on the live config (`testdata/live-config.yml`), whitelist and language file; Java
  `Duration.parse` rules; time formatting; the motd line editor; mode tables; MiniMessage -> legacy (named, hex -> nearest of 16, gradient, close restores the outer colour).
* `hp test maintenance` (fixture imports `plugins/Maintenance/*`): see Evidence. It proves status, whitelist add/remove/duplicates, setreason, motd list/set/remove with error texts,
  help paging, timers (start, status, broadcast at 3/2/1, firing, abort, too long, already running), enabling, the server-list motd changing and coming back
  (`debug`), a stranger refused at login with the kick message while the op and a whitelisted name get in, and the stranger admitted after `off`.
  It does **not** prove the ping bytes a real server-list client sees (no ping client in the harness; `Host::motd()` is what `debug` reads), the webhook, the icon, or
  restart continuation.

## Evidence

`hp test maintenance` 21/11/2026: `[PASS] maintenance` (5 scripts, 37 assertions): imported fixture config, whitelist add/remove/duplicate/unknown, setreason, motd list/set/remove and their
error texts, help paging, timers (start, status, 3-2-1 broadcast, fire, abort, too long, already running), on/off, the server-list motd (read back through `debug`: "Currently under maintenance"
while on, "A Minecraft Server" after off), a stranger refused with the kickmessage, a whitelisted name admitted, the op switching it off and the stranger admitted.
Found while testing: hplug passes a `text` argument as separate words, so the command rebuilds its words from all of them.
