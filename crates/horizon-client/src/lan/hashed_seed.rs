//! The hashed world seed a player is told (login, respawn and level-change packets, `CommonPlayerSpawnInfo.seed`).
//! Vanilla sends the first eight bytes of the seed's SHA-256 to every player; a native mod can answer another number
//! for a player (AntiSeedCracker's fake seed), so the real hash never leaves the server. The client only feeds it to
//! its biome zoom, so a wrong one blurs biome edges differently on that client and nothing else.
use std::sync::OnceLock;

/// `player uuid -> the hashed seed to send`, or `None` for the real one.
pub type Provider = Box<dyn Fn(u128) -> Option<i64> + Send + Sync>;
static PROVIDER: OnceLock<Provider> = OnceLock::new();

/// Install the process-wide provider once; a second call keeps the first and returns false.
pub fn install(provider: Provider) -> bool {
    PROVIDER.set(provider).is_ok()
}
/// What `player` is sent: the provider's answer, else `real`.
pub fn for_player(player: u128, real: i64) -> i64 {
    PROVIDER.get().and_then(|p| p(player)).unwrap_or(real)
}

/// `(player uuid, the stronghold the eye would fly to) -> where it flies instead`, or `None` for the real one.
pub type EyeProvider = Box<dyn Fn(u128, [f64; 3]) -> Option<[f64; 3]> + Send + Sync>;
static EYE: OnceLock<EyeProvider> = OnceLock::new();
/// Install the eye-of-ender target provider once; false when one is installed already.
pub fn install_eye_target(provider: EyeProvider) -> bool {
    EYE.set(provider).is_ok()
}
/// Where `player`'s eye flies: the provider's answer, else `real`.
pub fn eye_target(player: u128, real: [f64; 3]) -> Option<[f64; 3]> {
    EYE.get().and_then(|p| p(player, real))
}
