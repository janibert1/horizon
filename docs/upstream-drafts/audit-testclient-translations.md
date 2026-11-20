# Headless conditional announcement assertions

Captured `execute ... run say` results use a SystemChat component with the
vanilla `chat.type.announcement` translation and two arguments. hp-client's
empty language table flattened this to the key, losing the actual marker.
Provide the vanilla announcement pattern for this headless client.

The additive `clear-chat` script operation discards already received responses
before a command whose acknowledgement repeats earlier text. Existing scripts
retain their assertion behavior. CoreProtect uses it before mutation commands
so an earlier operation-completed response cannot satisfy a new operation.
