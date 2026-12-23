//! Talking to Claude: the Anthropic API over HTTP with the reader's key, and
//! the reader's Claude subscription (`claude -p`) when the API cannot answer.
//! Every call asks for JSON against a schema; callers validate what comes
//! back before anything reaches the reader.

pub mod client;
pub mod dictionary;
pub mod entities;
pub mod keychain;
pub mod marking;
pub mod outline;
pub mod plain;
pub mod reasons;
pub mod study;
pub mod summary;

pub use client::{Claude, Structured};

#[derive(Debug, Clone, thiserror::Error)]
pub enum AiError {
    #[error("Anthropic API: {0}")]
    Api(String),
    #[error("the model declined ({0})")]
    Refused(String),
    #[error("the answer was cut off before it finished")]
    Truncated,
    #[error("the answer was not the JSON asked for: {0}")]
    BadJson(String),
    #[error("Claude subscription (claude -p): {0}")]
    Cli(String),
    #[error("no way to reach Claude: no API key stored and `claude` is not available")]
    Unavailable,
}
