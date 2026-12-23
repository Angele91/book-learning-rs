//! Fish Audio: one sentence in, a WAV out. The request is v1's
//! (`speech/fishSpeech.ts`), so new audio sounds like the cached audio.
//!
//! Fish limits the requests an account has open at once (5 paying as you
//! go, 10 on Starter, 15 on Growth, 50 on Scale) and answers 429 past it.
//! Every request of the app goes through one gate of that size: the
//! playing voice may use all of it, preparing ahead leaves it one, and a 429
//! is waited out (1, 2, 4… seconds) instead of counted as a failure.

use std::sync::{Condvar, Mutex, RwLock};
use std::time::Duration;

use crate::{VoiceError, wav};

const API: &str = "https://api.fish.audio/v1/tts";
const SAMPLE_RATE: u32 = 44_100;

/// Requests open at once paying as you go, Fish's smallest plan.
pub const DEFAULT_CONCURRENCY: usize = 5;
/// Fish's largest plan short of a custom one (Scale).
pub const MAX_CONCURRENCY: usize = 50;
/// A 429 is tried again this many times, waiting longer each time.
const RETRIES_AFTER_429: u32 = 5;

/// Who asks: the playing voice, or the preparer working ahead of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Priority {
    Now,
    Ahead,
}

struct Gate {
    /// (open now, at most).
    state: Mutex<(usize, usize)>,
    freed: Condvar,
}

static GATE: Gate = Gate { state: Mutex::new((0, DEFAULT_CONCURRENCY)), freed: Condvar::new() };

/// How many requests the app keeps open at once (the account's plan).
pub fn set_concurrency(n: usize) {
    GATE.state.lock().unwrap().1 = n.clamp(1, MAX_CONCURRENCY);
    GATE.freed.notify_all();
}

pub fn concurrency() -> usize {
    GATE.state.lock().unwrap().1
}

/// How one request went, short of a WAV.
enum Attempt {
    /// 429: the account has as many open as its plan allows.
    Busy,
    Failed(VoiceError),
}

/// A request's place in the gate, given back when dropped.
struct Permit;

impl Permit {
    fn take(p: Priority) -> Permit {
        let mut st = GATE.state.lock().unwrap();
        loop {
            let (open, max) = *st;
            // Ahead of the voice, one place stays free for it.
            let room = if p == Priority::Ahead && max > 1 { max - 1 } else { max };
            if open < room {
                st.0 += 1;
                return Permit;
            }
            st = GATE.freed.wait(st).unwrap();
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        GATE.state.lock().unwrap().0 -= 1;
        GATE.freed.notify_all();
    }
}

/// The app's key, changed from Settings while it runs.
static KEY: RwLock<Option<String>> = RwLock::new(None);

/// The key `FishClient::shared` clients use from now on (`None`: no Fish).
pub fn set_key(key: Option<String>) {
    *KEY.write().unwrap() = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
}

pub fn has_key() -> bool {
    KEY.read().unwrap().is_some()
}

#[derive(Clone)]
pub struct FishClient {
    /// Its own key, or `None` for the app's (`set_key`).
    key: Option<String>,
    http: reqwest::blocking::Client,
}

impl FishClient {
    pub fn new(key: String) -> Result<Self, VoiceError> {
        Self::build(Some(key))
    }

    /// A client on the app's key, whatever it is when a sentence is asked
    /// for: without one, every request fails with `NoKey`.
    pub fn shared() -> Result<Self, VoiceError> {
        Self::build(None)
    }

    fn build(key: Option<String>) -> Result<Self, VoiceError> {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| VoiceError::Fish(e.to_string()))?;
        Ok(FishClient { key, http })
    }

    /// There is a key to ask Fish with.
    pub fn available(&self) -> bool {
        self.key().is_some()
    }

    fn key(&self) -> Option<String> {
        self.key.clone().or_else(|| KEY.read().unwrap().clone())
    }

    /// Synthesises `text` with `voice` on `model`, at speed 1 (the player
    /// stretches), as a 44.1 kHz mono 16-bit WAV: for the playing voice.
    pub fn speak(&self, text: &str, voice: &str, model: &str) -> Result<Vec<u8>, VoiceError> {
        self.speak_as(Priority::Now, text, voice, model)
    }

    /// As `speak`, through the gate with `priority`; a 429 is waited out.
    pub fn speak_as(&self, priority: Priority, text: &str, voice: &str, model: &str) -> Result<Vec<u8>, VoiceError> {
        let Some(key) = self.key() else { return Err(VoiceError::NoKey) };
        let mut wait = Duration::from_secs(1);
        for attempt in 0..=RETRIES_AFTER_429 {
            let permit = Permit::take(priority);
            let r = self.request(&key, text, voice, model);
            drop(permit);
            match r {
                Err(Attempt::Busy) if attempt < RETRIES_AFTER_429 => {
                    std::thread::sleep(wait);
                    wait *= 2;
                }
                Err(Attempt::Busy) => break,
                Err(Attempt::Failed(e)) => return Err(e),
                Ok(wav) => return Ok(wav),
            }
        }
        Err(VoiceError::Fish("429: too many requests at once for the plan, even after waiting".into()))
    }

    /// One request: `Busy` when Fish says too many are open.
    fn request(&self, key: &str, text: &str, voice: &str, model: &str) -> Result<Vec<u8>, Attempt> {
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
            .bearer_auth(key)
            .header("model", model)
            .json(&body)
            .send()
            .map_err(|e| Attempt::Failed(VoiceError::Fish(format!("did not answer: {e}"))))?;
        let status = res.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(Attempt::Busy);
        }
        if !status.is_success() {
            let detail = res.text().unwrap_or_default();
            return Err(Attempt::Failed(VoiceError::Fish(format!(
                "{status}: {}",
                detail.chars().take(200).collect::<String>()
            ))));
        }
        let pcm = res.bytes().map_err(|e| Attempt::Failed(VoiceError::Fish(e.to_string())))?;
        if pcm.len() < 2 {
            return Err(Attempt::Failed(VoiceError::Fish("no audio in the answer".into())));
        }
        Ok(wav::from_pcm16(&pcm, SAMPLE_RATE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ahead_of_the_voice_one_place_is_left_for_it() {
        set_concurrency(2);
        let a = Permit::take(Priority::Ahead);
        // A second one ahead would wait; the voice gets in.
        let now = std::thread::spawn(|| {
            let _p = Permit::take(Priority::Now);
        });
        now.join().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _p = Permit::take(Priority::Ahead);
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "the second one ahead waits");
        drop(a);
        assert!(rx.recv_timeout(Duration::from_secs(1)).is_ok(), "and goes once the first is done");
        set_concurrency(DEFAULT_CONCURRENCY);
    }
}
