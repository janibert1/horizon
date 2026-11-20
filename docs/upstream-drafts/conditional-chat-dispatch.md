# Preserve modifiers before guest chat commands

The signed-message fast path resolved the executable leaf of any guest command
and broadcast it immediately when that leaf was say/me/msg. Consequently
`execute if block ... run say ...` broadcast even when the condition was false.
Restrict this fast path to direct message commands and their vanilla aliases;
wrapped commands continue through the existing command executor.

CoreProtect's real protocol fixture includes a positive conditional marker and
an absent false-condition marker. No new hook or public API is introduced.
