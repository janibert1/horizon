# Draft: identify explicit external audit log calls

No upstream filing. hplug::audit::log_block preserves its signature and actor UUID/name, and prefixes the
cause with api: when emitting an external event. CoreProtect strips that prefix for source classification
and gates explicit API records with the original global api-enabled setting. Engine-observed edits and
for_plugin attribution retain their existing cause; callers still must not log an observed edit twice.
The helper exits before building an Event when no observer subscribes. The shared bus remains available
for other observers even when CoreProtect's own API gate is disabled.
