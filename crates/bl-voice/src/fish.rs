//! Fish Audio: one sentence in, a WAV out. The request is v1's
//! (`speech/fishSpeech.ts`), so new audio sounds like the cached audio.

use std::time::Duration;

use crate::{VoiceError, wav};

const API: &str = "https://api.fish.audio/v1/tts";
const SAMPLE_RATE: u32 = 44_100;

#[derive(Clone)]
pub struct FishClient {
    key: String,
    http: reqwest::blocking::Client,
}

impl FishClient {
    pub fn new(key: String) -> Result<Self, VoiceError> {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| VoiceError::Fish(e.to_string()))?;
        Ok(FishClient { key, http })
    }

    /// Synthesises `text` with `voice` on `model`, at speed 1 (the player
    /// stretches), as a 44.1 kHz mono 16-bit WAV.
    pub fn speak(&self, text: &str, voice: &str, model: &str) -> Result<Vec<u8>, VoiceError> {
        let body = serde_json::json!({
            "text": text,
            "reference_id": voice,
            "format": "pcm",
            "sample_rate": SAMPLE_RATE,
            "prosody": { "speed": 1, "volume": 0 },
            "normalize": true,
            "latency": "normal",
        });
        let res = self
            .http
            .post(API)
            .bearer_auth(&self.key)
            .header("model", model)
            .json(&body)
            .send()
            .map_err(|e| VoiceError::Fish(format!("did not answer: {e}")))?;
        let status = res.status();
        if !status.is_success() {
            let detail = res.text().unwrap_or_default();
            return Err(VoiceError::Fish(format!("{status}: {}", detail.chars().take(200).collect::<String>())));
        }
        let pcm = res.bytes().map_err(|e| VoiceError::Fish(e.to_string()))?;
        if pcm.len() < 2 {
            return Err(VoiceError::Fish("no audio in the answer".into()));
        }
        Ok(wav::from_pcm16(&pcm, SAMPLE_RATE))
    }
}
