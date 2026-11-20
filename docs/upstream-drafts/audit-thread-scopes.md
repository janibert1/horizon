# Draft: keep audit scope guards on their originating thread

Follow-up to audit-block-observer.md, no upstream filing. `Scope` and `Suppression` restore
thread-local context/counters in Drop; they must not be movable to a different thread. A zero-sized
`PhantomData<Rc<()>>` makes both guards !Send/!Sync, matching the existing `ActorScope` guard.
The explosion actor scope is now created lazily only when a subscriber exists, avoiding actor strings
and thread-local work when the audit bus is disabled. No event or plugin-callable API changes.

Validation: committed-observer unit and protocol checks are recorded in docs/lanes/coreprotect.md.
