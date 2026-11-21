# Veinminer (hplug port)

Source: live `VeinMiner.jar` = Veinminer 2.13.0 (Miraculixx, Paper, Kotlin; decompiled with CFR) and `plugins/Veinminer/{settings,groups,blocks}.json`
(read over ssh). The live server runs it server-side only (no client mod, no enchantment add-on; `autoUpdate` false).
Crate `hplug/plugins/veinminer`. Data `config/hplug/veinminer.json` (`settings`, `groups`, `blocks`, `enabled`); the first start imports the three live files.
Live state: one group `Ores` (`#c:ores`, tools `#minecraft:pickaxes`), settings cooldown 20, mustSneak false, delay 0, maxChain 100, needCorrectTool,
searchRadius 1, decreaseDurability true, hunger 0.

| Java feature | Horizon | Status |
|---|---|---|
| vein search (`NormalStrategy` + `Veinmining`: BFS over the cube of `searchRadius` (1..5) around each found block, layered, `maxChain` total incl. origin) | `vein::collect` | done, unit-tested |
| groups with `blocks`/`tools` (ids and `#tags`), first group's `override`, `separateGroupMining`, global `blocks.json` | tags resolved from the game's `data/<ns>/tags/{block,item}/*.json` (`Host::data`) + the shipped `c:ores` pack | done |
| `mustSneak`, `cooldown` (ticks), `permissionRestricted` (`veinminer.use`), creative skips, ripe crops only | done | done |
| `needCorrectTool` (`getDrops(tool).isEmpty()`) | pickaxe-mineable blocks need a pickaxe whose tier is not in `incorrect_for_<tier>_tool` | approximation: other tools/blocks always drop |
| `decreaseDurability` (stop at 1 left; wear per block) | tier table of max damage (wood 59 ... netherite 2031, shears 238); wear is done by the game's own break | done; custom `max_damage` components are not read |
| breaking, drops, XP, stat | `Host::player_break_block` (survival break of the player; tool enchantments, events) 1 + `delay`*layer ticks after the first break | done; Paper breaks in the same tick, here one tick later |
| `/veinminer` help, reload, toggle, blocks, groups (list/create/remove/edit add/remove block/tool, presets), settings (+ `client`) | one command, permissions `veinminer.reload|toggle|blocks|groups|settings` (ops + console pass, others via permissions.json) | done; messages/colours as in the jar where the strings were readable, help text and per-group `override` editing are my wording |
| `mergeItemDrops`, `hungerPerBlock` > 0 extra exhaustion, `miningSpeedModifier` attribute | not applied (live values: false / 0 / 0) | gap |
| client mod protocol (key press, highlight, patterns), enchantment add-on, update checker, Modrinth/CurseForge links | not applicable | n/a |
| `reload` | clears the tag cache only (the data file is edited by the commands; hplug cannot re-read a file from disk) | differs |

Engine/SDK: none new (`Host::player_break_block`, `Host::data`, `entity_is_shift_key_down`, `block_property`).
Tests: `cargo test -p hplug-plugin-veinminer` (BFS layers/diagonals/maxChain, settings overrides, tool rule, durability, ripe crops, tag expansion).
`hp test veinminer` (not yet run: engine build frozen): commands, a real iron vein with an iron pickaxe, an isolated control, a diamond pair with a stone pickaxe
(no vein), toggle off. Does NOT prove: the block list tags of other presets, sneak mode, durability stop.

## Evidence
`hp test veinminer`: **[PASS]** (21/11/2026; commands, real iron vein broken by an iron pickaxe, isolated control kept, stone pickaxe on diamond makes no vein, toggle).
