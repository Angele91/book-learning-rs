//! Read-aloud: the audio cache (the app's own, then v1's), Fish Audio, the macOS
//! system voice as a fallback, a synthesis queue, and playback at the reader's
//! speed with the pitch kept.

pub mod cache;
pub mod fish;
pub mod keychain;
pub mod kokoro;
pub mod player;
pub mod queue;
pub mod system;
pub mod warm;
pub mod wav;

pub use cache::AudioCache;
pub use player::Player;
pub use queue::{Request, SynthQueue, Ticket};
pub use warm::{Warmer, WarmStatus};
pub use wav::Clip;

#[derive(Debug, Clone, thiserror::Error)]
pub enum VoiceError {
    #[error("Fish Audio: {0}")]
    Fish(String),
    #[error("no Fish Audio key is stored (run `bl-app set-fish-key`)")]
    NoKey,
    #[error("system voice: {0}")]
    System(String),
    #[error("audio: {0}")]
    Audio(String),
    #[error("cache: {0}")]
    Cache(String),
    #[error("local voice: {0}")]
    Kokoro(String),
}
