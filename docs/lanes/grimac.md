# GrimAC parity (lane mp-grim, 19/11/2026)

Prod runs **GrimAC 2.3.74** on Paper 26.2 (fedora). Horizon's server has its own anticheat
([docs/anticheat.md](../anticheat.md), crate `horizon-anticheat`). This lane (1) audits the two, (2) adds a
GrimAC-compatible alert/log/command layer (plugin `grimcompat`), (3) adds the checks Horizon lacks, in
log-only mode, (4) reports false-positive testing. **Nothing here is validated with real players.**

## Method and a rule I followed
Horizon's CONTRIBUTING/docs/anticheat.md forbid reading, copying or paraphrasing another anticheat's source
or decompiled jar (Grim named). So the GrimAC jar was **not decompiled**. The check list comes from what prod
itself shows: `punishments.yml` (every check group), `config.yml` (per-check settings), `messages.yml`, and
the live history database (`history.v1.db`: 108,381 violations of 276 players, by check name, read-only
`sqlite3` aggregate, no player data copied). Horizon's new checks are written from vanilla 26.3's rules.

## What prod really does (read 19/11/2026, read-only)
* `punishments.yml` rules are `<violations>:<interval> <command>`. Everything is `[alert]` + `[log]`, and four
  groups also **kick**: Simulation (150:0), BadPackets (40:0), Reach (10:0), Misc (40:0) with the message
  "Unexpected movement detected / Connection error. Please reconnect." So prod is **not** purely monitor-only:
  it kicks at high VL (the log of prod shows alerts up to x90; flags per group reset after 300 s).
  `alerts.print-to-console: true`, `verbose.print-to-console: false`, Discord webhook disabled, proxy alerts off.
* **Tempban worker**: `mc-grim-tempban-worker.service` (`/opt/mc-host-maintenance/grim-tempban-worker.py`,
  enabled, running since 15/09) tails `logs/latest.log` for `[GRIM-TEMPBAN] <player> 1d <reason>` and, if the
  1-minute TPS is >= 17, runs `ban <player> <reason> [auto tempban 1d]` by RCON, recording it in
  `grim_tempbans.json`, and `pardon`s after 24 h. **Nothing in the current Grim config can emit that marker**
  (no `[GRIM-TEMPBAN]` anywhere in `punishments.yml`, its 03/10 backup differs only by the NoSlow group, no hits
  in the logs searched, `grim_tempbans.json` = `{"bans": {}}`). Verdict: the worker is armed but **inert**; Grim
  issues no bans today. Not ported; ban policy stays disabled. If someone wires a punishment line that logs the
  marker, the worker (a Python log tailer on fedora, outside Horizon) would work unchanged only if Horizon's console
  log kept the marker line and RCON `ban` existed (Horizon has no RCON in horizon-server: see PAPER_MAPPING).
* What actually flags on prod (violation rows by check, 19/11): Simulation 70,596 (+709 legacy), FastBreak 8,257,
  PositionBreakB 7,450, Reach 4,139, TimerLimit 2,854, GroundSpoof 2,724, TickTimer 2,398, NoSlow 2,017, Post 1,374,
  BadPacketsA 1,334, RotationPlace 757, AirLiquidBreak 522, AntiKB 456, Hitboxes 395, AirLiquidPlace 360,
  MultiActionsC 288, BadPacketsN 240, AntiExplosion 172, WrongBreak 171, SprintA 156, PacketOrderB 155,
  AimDuplicateLook 147, Timer 138 ... (full list in `lanes/mp/grim/prod/history-summary.txt`). Most rows are
  Simulation (movement prediction), i.e. the same family as Horizon's `prediction`.
* Console alert line (real): `Grim » <name> failed Simulation (x50) <verbose>` (the brief's
  `[GrimAC] ... VL:n` form is not what prod prints; the plugin uses the real one). Alert chat
  format `%prefix% &f%player% &bfailed &f%check_name%%experimental% &f(x&c%vl%&f) &7%verbose%`, prefix
  `&bGrim &8»`. Console shows only the rule hits (x50, x70, x90 for `50:20`), `/grim verbose` shows every flag.

## Check table: GrimAC check -> Horizon
Status: **have** (native, same intent), **new** (added by this lane, log only), **partial**, **missing**, **n/a**.
"Acts" = what the native check does by default.

| GrimAC check (prod name) | Horizon | Status / notes |
|---|---|---|
| Simulation (movement prediction: speed, fly, jesus, step, liquid, ladder...) | `prediction` (replays every client tick with the client's own movement code) | have; logs only (setback/alert/kick 0) |
| GroundSpoof, NoFall | `ground` | have; drops false ground claim, kicks 30, bans on 2nd |
| Timer, TickTimer, TimerLimit, NegativeTimer, VehicleTimer | `timer` (client tick-end balance) | have, logs only. Vehicle timer / ping-abuse limits not separate |
| Knockback (AntiKB), Explosion | inside `prediction` (server velocity/explosion knockback applied to the replay) | have, not separately named; vertical/horizontal split not reported |
| Reach | **`reach`** (eye to box distance vs the held weapon's reach + 0.5 + movement) | new, log only. Vanilla only drops attacks beyond reach + 3 |
| Hitboxes | **`hitbox`** (view ray vs target box + 0.3 + movement) | new, log only |
| MultiActions (attack without swing, two targets, ...) | `combat` (no swing, two targets in one tick) | have, acts (drops attacks, kick 20, ban on 2nd). Other MultiActions variants (act while using item/digging): missing |
| Aim (AimModulo360, AimDuplicateLook ...) | **`aim`** (pitch changes fit no mouse step) + **`badpackets`** (pitch beyond 90 / not a number) | new, log only. Not the same rules (no duplicate-look, no modulo checks); controller/touch players will trip `aim` |
| Autoclicker (placeholder in prod config) | **`autoclicker`** (attacks in 20 client ticks > 22) | new, log only |
| Place (RotationPlace, FarPlace, FabricatedPlace, PositionPlace, AirLiquidPlace, duplicate place) | **`place`** only counts block uses per second (> 24) | partial: rate only; the geometry checks (look vs face, reach to block, fabricated cursor) missing |
| Break (FastBreak, PositionBreak A/B, WrongBreak, AirLiquidBreak) | none | **missing** (FastBreak and PositionBreakB are #2 and #3 on prod). Vanilla's server validates dig distance and creative; no break-speed check |
| NoSlow | none (`prediction` covers a speed above the replay incl. item-use slowdown, only where the replay applies it) | partial, unproven |
| Sprint (SprintA...), Elytra (A/B), Vehicle | `prediction` replays sprint/elytra; riding is **not played** | partial; vehicles missing |
| Phase | `prediction` (collision in the replay) | partial |
| BadPackets A-Z (many: held item, abilities, flying order, invalid actions...) | `badpackets` only the rotation sanity; vanilla's server already kicks NaN, two positions in a tick, invalid selected slot... | partial |
| PacketOrder A-?, TransactionOrder, Post | none | **missing**. Post/Order rely on Grim's transaction (ping) pipeline; Horizon's replay uses its own ping/pong record |
| Crash, Exploit (book, creative crash), Chat | vanilla's checks + Horizon's chat filter (`[chat_filter]`); no named equivalent | partial/n/a |
| Baritone | none | **missing** (needs path-pattern heuristics; high FP risk) |
| Velocity setback, `grim.nosetback`/`nomodifypacket`/`exempt` perms | exemptions only via `[anticheat] bedrock_prefix/bedrock_exempt` and the plugin's `grim.exempt` | partial |
| Client brand checks, forge blacklist, ViaBackwards vehicle warning | no brand in Horizon's protocol | n/a |
| Experimental checks flag | none | n/a |
| Disabler checks (packet spam etc.) | none | missing |

## Config mapping (`config.yml` / `punishments.yml` / `messages.yml` -> Horizon)
| GrimAC | Horizon |
|---|---|
| `punishments.yml` groups, `remove-violations-after`, `<vl>:<interval> [alert]/[log]` | plugin `grimcompat` `config/hplug/grimcompat.json` `punishments` (defaults are prod's values) |
| `[alert]` | chat to online players with alerts on + console `Grim » ...` line |
| `[log]` | `logs/grimcompat.log` (`[time] Name failed Check (xN) verbose`); every flag also goes to `config/hplug/grimcompat-history.jsonl` for `/grim history` |
| `kick <player> ...` in a group | suppressed by default (`execute-punishments: false`): written to the log as `punishment suppressed (monitor mode): kick ...` so a trial shows what prod would have done |
| `[webhook]`, `[proxy]` | not implemented (both off on prod) |
| `messages.yml` | `messages` / `prefix` / `alerts-format` keys, same names and defaults |
| `alerts.print-to-console`, `verbose.print-to-console` | `alerts.print-to-console`, `verbose.print-to-console` |
| `Simulation.threshold/setback...`, `TimerA.drift`, `Reach.threshold`... | native `[anticheat.<check>]` tables in server.toml (`tolerance`, `tolerance_ms`, `margin`, `max_per_second`, `setback/alert/kick/decay/ban_after`); numbers are not comparable |
| `grim.exempt`, Floodgate handling | `grim.exempt` in permissions.json (not given by op); server.toml `bedrock_prefix = "."`, `bedrock_exempt = [...]` (engine-side, no VL) and the plugin's `bedrock` block |
| database / history (`grim_violations`, sessions) | JSONL history; `/grim history <player> [page]`, `... session <n>` |
| `/grim sendalert, spectate, stopspectating, profile, verbose, alerts, brands, reload, version, history, debug/perf/log` | all present; `debug`, `perf`, `log`, `brands` answer "not available" (no prediction debug pipeline, no brand in Horizon) |

## The seam (engine/sdk additions, additive)
* `engine:` hook `anticheat_flag` (fragment `tools/native-hook-fragments/anticheat_flag.json`; `Game::native_anticheat_flag`),
  fed by a new `HostEvent::AnticheatFlag` from `Hub::flag_to` for **every** flag (also below alert thresholds, with
  the native VL and what was done). The native log and console warnings stay.
* `sdk:` `Plugin::on_anticheat_flag` / `hplug::AnticheatFlag`.
* New native checks `reach hitbox aim autoclicker place badpackets` (config tables like the others, all log only) and
  `[anticheat] bedrock_prefix` / `bedrock_exempt`.
* Deploy note: set `[anticheat] alerts = false` when grimcompat is installed, or ops get both the native and the Grim line.

## What is proven / not
See the end of this file (updated after the tests ran).
