//! The macOS system voice, for when Fish is unreachable or there is no key:
//! `say` writes the sentence to a WAV, which plays like any other. Other
//! systems have none here: Kokoro is their fallback (see `queue`).

#[cfg(target_os = "macos")]
use std::process::Command;

use crate::VoiceError;

/// A system voice for the language (`es…` or anything else → English).
pub fn voice_for(lang: &str) -> &'static str {
    if lang.to_ascii_lowercase().starts_with("es") {
        "Mónica"
    } else {
        "Samantha"
    }
}

/// Synthesises `text` with the system voice into a 16-bit WAV.
#[cfg(target_os = "macos")]
pub fn speak(text: &str, lang: &str) -> Result<Vec<u8>, VoiceError> {
    let path = std::env::temp_dir().join(format!(
        "bl-say-{}-{}.wav",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let status = Command::new("say")
        .args(["-v", voice_for(lang), "--file-format=WAVE", "--data-format=LEI16@22050", "-o"])
        .arg(&path)
        .arg("--")
        .arg(text)
        .status()
        .map_err(|e| VoiceError::System(e.to_string()))?;
    let bytes = std::fs::read(&path).map_err(|e| VoiceError::System(e.to_string()));
    let _ = std::fs::remove_file(&path);
    if !status.success() {
        return Err(VoiceError::System(format!("say exited with {status}")));
    }
    bytes
}

/// Reached only when Kokoro could not read either.
#[cfg(not(target_os = "macos"))]
pub fn speak(_text: &str, _lang: &str) -> Result<Vec<u8>, VoiceError> {
    Err(VoiceError::System(
        "none on this system: download the local voice (Kokoro) in Settings".into(),
    ))
}
