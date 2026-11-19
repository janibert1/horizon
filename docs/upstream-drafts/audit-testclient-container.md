# Protocol audit coverage: real container transactions

Add `click SLOT [BUTTON [MODE]]` and `close` to hp-client's existing real-window state tracking.
Click sends ContainerClick with the server-issued container/state ids; close sends ContainerClose.
Invalid syntax or no open window rejects click locally. Default button/mode are left-click/pickup;
mode 1 is a shift-click. The server remains authoritative over slot contents and carried items.

CoreProtect's protocol fixture shifts three diamonds from hotbar slot 0 into a chest and checks
lookup, rollback and restore against the physical chest contents. This avoids substituting a
synthetic plugin log call for an inventory event.
