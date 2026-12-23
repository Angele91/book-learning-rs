//! Kokoro, the local voice: text to phonemes written in this crate (Spanish
//! by rule, English from a pronouncing dictionary), phonemes to audio with
//! the Kokoro-82M ONNX model.

pub mod en;
pub mod engine;
pub mod es;
pub mod numbers;

/// Where Kokoro's audio for a sentence is kept: beside Fish's, under its
/// own key, so a key added later still gets Fish's voice.
pub fn cache_key(fish_key: &str) -> String {
    format!("{fish_key}.kokoro")
}

pub use engine::{Kokoro, download_status, engine, ready, set_data_dir, start_download};
