//! Region protection and WorldGuard YAML migration.
pub mod regions;
#[cfg(feature = "plugin")]
mod server;
#[cfg(feature = "plugin")]
pub use server::plugin;
