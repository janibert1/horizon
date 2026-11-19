# WorldGuard lane (mp-worldedit)

Reference installed on fedora, read-only inspection 2026-11-19:
**WorldGuard 7.0.19+2400-f395a16**, with WorldEdit 7.4.6. Status: **in progress;
not full parity, not deployment-ready**. No live server writes/restarts occurred.

## Region model and commands

| Java feature | Horizon status |
|---|---|
| `/rg define/redefine/remove/list/info/select` | Implemented; cuboid/polygon/global regions, WorldEdit selection bridge |
| `/rg flag`, all standard persisted flag values | State/value flags and flag-groups implemented; imports preserve unknown flags too. Some standard flag names/value validation remain to audit |
| add/remove member and owner | Names, UUIDs, `g:group`, inherited membership; known offline names use usercache, unknown names error |
| setpriority/setparent | Implemented; explicit child values precede parent values, highest defined priority wins, deny wins state ties; missing/cyclic parents rejected |
| teleport/move/load/save; `/wg reload/version` | Implemented; JSON persistence, region translation, stored/center teleport. Exact Java teleport safety and argument options are not complete |
| `__global__` | Fallback flags when no local region supplies the queried flag; exhaustive BuildFlag edge-case parity is unproven |
| Permissions | `worldguard.*` command/bypass checks; exhaustive own/member/per-region and flag-specific Java permission model is still incomplete |

Claims is the **only `/rg` registrar**. When WorldGuard is linked, claims delegates
its handler; without WorldGuard it keeps the original spawn-only behavior.
Claims retains spawn membership for SpawnStone and automatic non-AFK grants.
WorldGuard imports spawn geometry/members into that shared authority and reads it
back for region evaluation. Personal golden-shovel claims remain enforced by claims;
WorldEdit also checks them. There is no second independent spawn member database.
Group-based spawn access and the SpawnStone UUID-only helper still need a full
integration audit.

Ori's exact console command `rg addmember -w world spawn <name>` remains accepted;
`-w` can occur anywhere. Unknown regions/players return errors, and add/remove
replies retain the existing compatibility text. Existing claims scripts are
unchanged and must pass in the eventual combined hp run.

## Enforcement and gaps

| Flag(s) | Current enforcement |
|---|---|
| build, block-break, block-place | Real break/start-dig, use/placement paths, native `can_build`, WorldEdit writes; personal claims remain separate |
| use, interact, chest-access, lighter | Action/container hooks. Container fallback and mob interaction sometimes use player position, so exact remote target behavior remains unproven |
| pvp, mob-damage, invincible, fall-damage | Attack/damage hooks with per-tick player snapshots; tests for projectile/secondary damage are still needed |
| creeper-explosion, tnt, ghast-fireball, wither-damage, breeze-charge-explosion, other-explosion | Native blast block list filtered according to the actual source kind. This **does not cancel explosion entity damage or every priming path** |
| fire-spread, lava-fire | Cancellable fire hooks; detailed cause parity remains to verify |
| water-flow, lava-flow | Existing-fluid changes and initial spread; new read-only state-name helper distinguishes water from lava |
| pistons | Cancellable piston hook checks moved, destroyed and destination positions |
| snow-fall/melt, ice-form/melt, frosted-ice-form/melt, coral-fade, copper-fade | Cancellable block form/fade hooks classified by block names |
| crop-growth | Existing cancellable block-grow hook; category-specific growth distinctions need review |
| mob-spawning | Cancellable **natural** potential-spawn selection. Spawners, summon, breeding, reinforcements and every plugin spawn path are **not covered** |
| item-drop, item-pickup | Cancellable item-drop-v2 and pickup hooks |
| entry, exit, exit-via-teleport | Teleports cancelled synchronously; walking uses next-tick correction because this API lacks a cancellable authoritative player-move callback |
| greeting/farewell, game-mode, send-chat, blocked/allowed-cmds | Tick transitions, chat/command hooks; full titles/message formatting/options remain missing |
| deny-message | Stored text used on denied actions |
| remaining standard flags | Persisted/queryable but **not enforced**: receive-chat (no recipient filter), health/feed timers and natural regeneration/hunger settings (not wired), weather/time locks (not wired), deny-spawn sets for all spawn paths, sleep, vehicle flags, potion splash, item-frame rotation, anvil/dripleaf, trampling, rock/sculk/grass/mycelium/vine growth and leaf decay, several mob grief flags. Some hooks exist but adapters still need implementation; these are not all engine gaps |

The flags above marked implemented have compiled adapters, **not a blanket runtime
proof**. WorldGuard's broader global config, blacklist/database loggers, protections,
weather/gameplay rules and every command option are not fully ported.

## Persistence and real data migration

Runtime files: `<config-dir>/hplug/worldguard/config.yml` and `regions.json`.
`/rg import` reads **every** `<config-dir>/hplug/worldguard/import/<world>/regions.yml`
into a temporary store, validates all regions/parents, then replaces storage.
An empty store auto-imports that tree at startup. Writes use a temporary JSON file
and rename. Source YAML is never edited. The CLI converter is independent of the
engine:

```sh
nc_hp.sh cargo run -p hplug-plugin-worldguard --no-default-features \
  --bin worldguard-import -- /copied/WorldGuard/worlds /new/regions.json
```

Default names map `world`/Nether/End to vanilla dimensions and custom names to
`worlds:<name>`, matching the existing Worlds plugin's default namespace. Custom
namespace overrides require a mapping enhancement.

The actual four live region files were read and converted privately to
`/home/jan/horizon-port/lanes/mp/mp-worldedit/imported-regions.json`:

| Horizon dimension | Regions |
|---|---:|
| minecraft:overworld | 2 (spawn and global) |
| minecraft:the_nether | 0 |
| minecraft:the_end | 1 (global) |
| worlds:contest | 10 (nine plots and global) |

The tracked fixture preserves the real shapes/flags and replaces player UUIDs with
synthetic values. The fixture's `op-permissions: false` deliberately makes the
single op test client subject to region protection. Production default remains
true. No live player records or secrets were copied into tracked tests/docs.

## Evidence and pending checks

- First pure region test: **1 passed** (live-shaped spawn/contest import, denied
  actions, priority, inheritance, member groups, parent-cycle rejection).
- All-worlds migration test: **1 passed**, including the empty Nether file and
  all contest plots; total WorldGuard pure tests: **2 passed**.
- CLI conversion succeeded: 13 regions across four worlds, including all plots.
- Runtime adapter `cargo check` passes at the checkpoint.
- `test.script` exercises real denied/allowed breaking, flag groups, memberships,
  Ori command/replies, negatives and persistence. **Not run yet.**
- Required combined run after warm-target notice: `HP_ONLY=worldedit,worldguard,claims
  nc_hp.sh hp test worldedit worldguard claims`. No hp PASS result or PR is claimed
  before that run succeeds. Pure tests do not prove live protection coverage,
  every Java permission/flag default, movement correction or multiworld packets.
