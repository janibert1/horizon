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

## Tests and what they prove (20/11/2026)
* `cargo test -p horizon-anticheat`: 30 tests (rules of reach/hitbox, the click/place window, the mouse-step rule
  incl. float error at every sensitivity, config parsing, bedrock exemption).
* `cargo test -p hplug-plugin-grimcompat`: 11 tests (rule firing `50:20` -> x50, x70, x90 as in the prod log, prod
  punishment table, store overrides, bedrock exemption, history sessions, dates).
* `HP_ONLY=grimcompat hp test grimcompat`: **[PASS]** (4 scripts, run twice). A real horizon-server with the plugin and
  the native anticheat: `/grim version|alerts|verbose|profile|history|sendalert|spectate|stopspectating|history ... session`; a client
  sending a pitch of 120 is flagged by `badpackets`, the plugin turns it into `Grim » Tester failed BadPacketsPitch (x1..x3)`
  in chat (with alerts on) and the console, writes `logs/grimcompat.log`, the third flag's `kick` rule is **suppressed and
  logged** (the player stays); a legal rotation is no flag (negative control); 40 block uses at once are flagged by `place`
  (PlaceRate); a Bedrock-named client (`.Alex`) sending the same bad pitch is forgiven by the engine (`(exempt)` in
  `logs/anticheat.log`, history shows 0 violations) while a Java-named one (`Steve`) is counted (1 violation).
* False-positive / control run with horizon-bots (`hplug/plugins/grimcompat/fp/run_fp.py`, monitor mode, fresh server):

| scenario | result |
|---|---|
| 4 legit Java bots, mixed walk/explore/idle, 30 s | **no flag of reach, hitbox, aim, autoclicker, place, badpackets, timer, ground, combat**; `prediction` 1718 (by design: bots send no keys, see docs/anticheat.md) |
| 3 Bedrock-named bots (`.Be`), same moves | same; no exempt lines needed |
| timer 1.5x | `timer` 32 flags (control) |
| attacks without swing | `combat` 27 flags, attacks dropped (control) |
| attacks with swing from 5 blocks above (creative reach 5) | `hitbox` 44 flags (control: the bot never looks at its target); no `reach` flag (5 blocks is inside creative reach + 0.5) |
| 80 block uses a second | `place` 5 flags (control). 100 packets a tick instead is kicked by Horizon's packet-rate limit first |
| 100 rotations a tick (valid ones) | no `aim`/`badpackets` flag |

## What is NOT proven
* **Real clients.** Nothing was run with a real Java or Bedrock client. Bots are perfect 20 Hz machines. Real-client
  validation is still required before any of the new checks gets a threshold above 0: especially `aim` (controllers,
  touch, Bedrock, smooth camera and spyglass sensitivity changes will trip it), `autoclicker` (22 attacks in 20 ticks is a
  guess), `reach`/`hitbox` margins (lag), and `place`.
* `reach` has only unit tests: the bots run in creative (reach 5). A survival run with `--attack` is open.
* `aim` has no end-to-end control (unit tests with float rounding at 4 sensitivities and a smooth aim bot only).
* False positives of `prediction`, `timer`, `ground` with real players are the earlier work's open question
  (docs/anticheat.md), unchanged here. Elevators, water, ice, ladders, elytra, vehicles and knockback are covered
  by `tools/anticheat_e2e.py --check prediction` with a real Horizon client (needs the horizon-client build, not
  run here: netcup builds are capped); nothing in this lane changed `prediction`.
* The alert path is `hook -> queue -> tick delivery`: the hook runs while the hub is out of the game, so tells and
  `online()` would be lost there (found by the test). An engine fix (call the hook with the hub restored, as the join
  hooks do) would let alerts go out in the same tick; today they arrive one tick later.
* `grim.exempt`, `grim.alerts.enable-on-join` read `permissions.json` once at login (and `/grim reload`).
* GrimAC's discord webhook, proxy alerts, `/grim brands` output and `/grim debug|perf|log` are not ported.
* The tempban worker on fedora: inert today, and Horizon has no RCON for it (see above).

## Deploying (suggestion, not done)
`server.toml`: `[anticheat] alerts = false`, `bedrock_prefix = "."`, `bedrock_exempt = ["timer","combat","hitbox","autoclicker","aim","place"]`;
plugin config `config/hplug/grimcompat.json` empty (prod defaults) and `execute-punishments` left false. Staff get
`grim.alerts` through `perms` (ops have all). Watch `logs/grimcompat.log` and `logs/anticheat.log` for a week before any threshold is set.
