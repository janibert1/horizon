//! Committed audit event bus. Subscriptions must enqueue only; they run on the mutating thread.
pub use horizon_client::audit::*;
/// Attribute a synchronous plugin block edit (including Host::edit_blocks) to its player.
/// Keep the returned guard alive through the edit. Writes are recorded automatically.
pub fn for_plugin(player: Option<u128>, name: &str, plugin: &str) -> ActorScope {
    actor_scope(Actor {
        uuid: player,
        name: name.into(),
        cause: plugin.into(),
    })
}
/// Explicit logging for external mutations which never go through resident world writes.
/// Do not call this for edits the engine already observes.
pub fn log_block(
    dimension: &str,
    pos: [i32; 3],
    before: BlockSnapshot,
    after: BlockSnapshot,
    mut actor: Actor,
) {
    if before != after && enabled() {
        actor.cause = format!("api:{}", actor.cause);
        emit(Event {
            dimension: dimension.into(),
            pos,
            actor,
            mutation: Mutation::Block { before, after },
        });
    }
}
pub use horizon_client::mod_api::{Compound as NbtCompound, Tag as NbtTag, parse_snbt};

/// Cuboid selection interoperability without making audit plugins depend on WorldEdit's crate.
pub type Selection = (String, [i32; 3], [i32; 3]);
static SELECTION: std::sync::RwLock<Option<fn(u128) -> Option<Selection>>> =
    std::sync::RwLock::new(None);
pub fn install_selection_provider(provider: fn(u128) -> Option<Selection>) {
    *SELECTION.write().unwrap_or_else(|p| p.into_inner()) = Some(provider);
}
pub fn selection(player: u128) -> Option<Selection> {
    let provider = *SELECTION.read().unwrap_or_else(|p| p.into_inner());
    provider.and_then(|f| f(player))
}
