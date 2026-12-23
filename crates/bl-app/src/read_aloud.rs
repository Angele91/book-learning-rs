//! Read-aloud in the reader: which sentences a chapter has, which one is
//! playing, and keeping the player fed.
//!
//! The plan is every utterance of the chapter, in order (v1's sentences, cut
//! and cleaned identically, so most are already in the cache). Playing keeps
//! up to `AHEAD` clips queued in the player and precaches `PRECACHE` more;
//! `tick` (every 50 ms while playing) appends what is ready and reports the
//! sentence being heard.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use bl_core::speech::{fish_cache_key, utterances};
use bl_epub::{Chapter, anchors::blocks_with_elements};
use bl_voice::{
    Player, SynthQueue, Ticket,
    queue::{Priority, Request, Source},
};

/// Clips queued in the player beyond the one playing.
const AHEAD: usize = 2;
/// Sentences synthesised (or read from disk) before they are needed.
const PRECACHE: usize = 12;

/// One sentence of the chapter.
#[derive(Debug, Clone)]
pub struct Spoken {
    pub anchor: String,
    /// Bytes of the anchor's text.
    pub range: Range<usize>,
    pub text: String,
    pub key: String,
}

/// The voice settings (v1's, imported).
#[derive(Debug, Clone)]
pub struct VoiceSettings {
    pub model: String,
    pub voice_es: String,
    pub voice_en: String,
    pub rate: f32,
    /// v1's `transcriptOpen`: the strip starts open.
    pub transcript_open: bool,
}

/// The utterances of a chapter, in reading order.
pub fn plan(chapter: &Chapter, settings: &VoiceSettings, lang: &str) -> Vec<Spoken> {
    let voice = if lang.to_lowercase().starts_with("es") {
        &settings.voice_es
    } else {
        &settings.voice_en
    };
    let mut out = Vec::new();
    for (el, block) in blocks_with_elements(&chapter.body) {
        let pre = el.local_name().eq_ignore_ascii_case("pre");
        for u in utterances(&block.text, pre) {
            out.push(Spoken {
                anchor: block.anchor_id.clone(),
                key: fish_cache_key(&settings.model, voice, &u.text),
                range: u.range,
                text: u.text,
            });
        }
    }
    out
}

/// The synthesis requests for `sentences` (preparing them ahead).
pub fn requests(sentences: &[Spoken], settings: &VoiceSettings, lang: &str) -> Vec<Request> {
    let voice = if lang.to_lowercase().starts_with("es") {
        &settings.voice_es
    } else {
        &settings.voice_en
    };
    sentences
        .iter()
        .map(|s| Request {
            key: s.key.clone(),
            text: s.text.clone(),
            voice: voice.clone(),
            model: settings.model.clone(),
            lang: lang.to_string(),
            rate: 1.0,
        })
        .collect()
}

/// What `tick` saw.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// Sentence `index` of the plan is playing (or about to).
    Sentence(usize),
    /// Waiting for audio that is not ready yet.
    Waiting(usize),
    /// The chapter is over.
    End,
}

pub struct ReadAloud {
    queue: Arc<SynthQueue>,
    player: Player,
    volume: f32,
    settings: VoiceSettings,
    lang: String,
    pub plan: Vec<Spoken>,
    /// Plan indices in the player, in play order (front = playing).
    in_player: VecDeque<usize>,
    /// The next plan index to append.
    next: usize,
    tickets: std::collections::HashMap<usize, Ticket>,
    pub active: bool,
    /// The last clip came from the system voice (shown to the reader).
    pub fallback: bool,
    pub error: Option<String>,
    /// How far into the front sentence the voice was at the last tick.
    front_progress: f32,
    /// The player holds clips the plan does not know of (logged once).
    off_step: bool,
}

impl ReadAloud {
    /// The voice's loudness, 0 to 1.
    pub fn set_volume(&mut self, v: f32) {
        self.volume = v;
        self.player.set_volume(v);
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn new(queue: Arc<SynthQueue>, player: Player, settings: VoiceSettings, lang: String) -> Self {
        ReadAloud {
            queue,
            player,
            volume: 1.0,
            settings,
            lang,
            plan: Vec::new(),
            in_player: VecDeque::new(),
            next: 0,
            tickets: Default::default(),
            active: false,
            fallback: false,
            error: None,
            front_progress: 0.0,
            off_step: false,
        }
    }

    fn request(&mut self, index: usize, priority: Priority) {
        let Some(s) = self.plan.get(index) else { return };
        let voice = if self.lang.to_lowercase().starts_with("es") {
            &self.settings.voice_es
        } else {
            &self.settings.voice_en
        };
        let ticket = self.queue.request(
            Request {
                key: s.key.clone(),
                text: s.text.clone(),
                voice: voice.clone(),
                model: self.settings.model.clone(),
                lang: self.lang.clone(),
                rate: self.settings.rate,
            },
            priority,
        );
        self.tickets.insert(index, ticket);
    }

    /// Starts reading `plan` at sentence `from`.
    pub fn start(&mut self, plan: Vec<Spoken>, from: usize) {
        self.stop();
        self.plan = plan;
        self.next = from.min(self.plan.len());
        for i in self.next..(self.next + AHEAD + 1).min(self.plan.len()) {
            self.request(i, Priority::Now);
        }
        for i in (self.next + AHEAD + 1)..(self.next + PRECACHE).min(self.plan.len()) {
            self.request(i, Priority::Later);
        }
        self.player.resume();
        self.active = true;
    }

    pub fn stop(&mut self) {
        self.player.stop();
        self.queue.cancel_pending();
        self.in_player.clear();
        self.tickets.clear();
        self.front_progress = 0.0;
        self.active = false;
    }

    pub fn toggle_pause(&mut self) {
        if self.player.is_paused() {
            self.player.resume();
        } else {
            self.player.pause();
        }
    }

    /// The speed clips are made at (1.5 = v1's default).
    pub fn rate(&self) -> f32 {
        self.settings.rate
    }

    /// A new speed for the clips asked for from now on.
    pub fn set_rate(&mut self, rate: f32) {
        self.settings.rate = rate;
    }

/// How far into the sentence that is playing the voice is, 0 to 1: the
    /// player's position over the clip's length (clips are stretched to the
    /// reading speed, so both are in the same time).
    pub fn progress(&self) -> Option<f32> {
        let &i = self.in_player.front()?;
        let (clip, _) = self.tickets.get(&i)?.try_get()?.ok()?;
        let total = clip.duration_ms() as f32;
        (total > 0.0).then(|| (self.player.position().as_millis() as f32 / total).clamp(0.0, 1.0))
    }

    /// The length of the front sentence's clip.
    fn front_ms(&self) -> u64 {
        self.in_player
            .front()
            .and_then(|i| self.tickets.get(i)?.try_get()?.ok())
            .map_or(0, |(clip, _)| clip.duration_ms())
    }

    pub fn is_paused(&self) -> bool {
        self.player.is_paused()
    }

    /// Feeds the player and says which sentence is being heard.
    pub fn tick(&mut self) -> Heard {
        // Clips that finished leave the front.
        let queued = self.player.queued();
        // Both out-of-step cases are written to voice.log: the highlight
        // follows `in_player`, so either one shows as a wrong highlight.
        let off_step = queued > self.in_player.len();
        if off_step && !self.off_step {
            crate::voice_log::note(&format!(
                "out of step: the player holds {queued} clips, the plan knows of {} (front {:?})",
                self.in_player.len(),
                self.in_player.front()
            ));
        }
        self.off_step = off_step;
        let finished = self.in_player.len().saturating_sub(queued);
        if finished > 1 || (finished == 1 && self.front_progress < 0.5 && self.front_ms() >= 1000) {
            crate::voice_log::note(&format!(
                "cut short: {finished} sentence(s) from {:?} ended between two beats, the first last seen at {:.0}% of {} ms",
                self.in_player.front(),
                self.front_progress * 100.0,
                self.front_ms()
            ));
        }
        for _ in 0..finished {
            if let Some(done) = self.in_player.pop_front() {
                self.tickets.remove(&done);
            }
        }
        // Append what is ready, in order, keeping AHEAD queued.
        while self.in_player.len() <= AHEAD && self.next < self.plan.len() {
            if !self.tickets.contains_key(&self.next) {
                self.request(self.next, Priority::Now);
            }
            let Some(outcome) = self.tickets.get(&self.next).and_then(Ticket::try_get) else {
                break;
            };
            match outcome {
                Ok((clip, source)) => {
                    self.fallback = source == Source::System;
                    self.error = None;
                    if self.player.append(&clip).is_ok() {
                        self.in_player.push_back(self.next);
                    }
                }
                // A sentence no voice could make is skipped, and said so.
                Err(e) => self.error = Some(e.to_string()),
            }
            self.next += 1;
            // Keep the precache window ahead of what is queued.
            let window_end = (self.next + PRECACHE).min(self.plan.len());
            if window_end > 0 && !self.tickets.contains_key(&(window_end - 1)) {
                self.request(window_end - 1, Priority::Later);
            }
        }
        self.front_progress = self.progress().unwrap_or(0.0);
        match self.in_player.front() {
            Some(&i) => Heard::Sentence(i),
            None if self.next >= self.plan.len() => Heard::End,
            None => Heard::Waiting(self.next),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Plays the first sentences of a chapter v1 read aloud (so its audio is
    /// in v1's cache), silently and at 6x, and checks the sentences advance in
    /// order, from the cache. Skipped without v1's library.
    #[test]
    fn plays_a_cached_chapter_in_order_silently() {
        let Some(v1) = crate::legacy::v1_dir() else { return };
        let Ok(conn) = rusqlite::Connection::open_with_flags(
            v1.join("library.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ) else {
            return;
        };
        let setting = |k: &str| -> Option<String> {
            conn.query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| r.get::<_, String>(0))
                .ok()
                .map(|v| v.trim_matches('"').to_string())
        };
        let settings = VoiceSettings {
            model: setting("fishTtsModel").unwrap_or_else(|| "s2.1-pro-free".into()),
            voice_es: setting("fishVoiceEs").unwrap(),
            voice_en: setting("fishVoiceEn").unwrap(),
            rate: 6.0,
            transcript_open: false,
        };
        // "Los seis pilares de la autoestima": 88% cached.
        let path: String = conn
            .query_row("SELECT file_path FROM books WHERE title LIKE 'Los seis pilares%'", [], |r| r.get(0))
            .unwrap();
        let epub = bl_epub::Epub::open(&path).unwrap();
        let queue = Arc::new(SynthQueue::new(
            bl_voice::AudioCache::new(std::env::temp_dir().join("bl-ra-test"), vec![v1.join("tts")]),
            None,
            4,
        ));
        // The first chapter whose first sentences are all cached.
        let (chapter, sentences) = (0..epub.spine.len())
            .find_map(|i| {
                let ch = epub.chapter(i).ok()?;
                let p = plan(&ch, &settings, "es");
                (p.len() >= 6 && p.iter().take(6).all(|s| queue.is_cached(&s.key))).then_some((i, p))
            })
            .expect("a cached chapter");
        let Ok(player) = bl_voice::Player::new() else {
            eprintln!("no audio device; skipped");
            return;
        };
        player.set_volume(0.0);
        let mut ra = ReadAloud::new(queue, player, settings, "es".into());
        ra.start(sentences, 0);
        let mut heard = Vec::new();
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(8) && heard.len() < 4 {
            if let Heard::Sentence(i) = ra.tick()
                && heard.last() != Some(&i)
            {
                heard.push(i);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        ra.stop();
        eprintln!("chapter {chapter}: heard {heard:?} in {:?}", started.elapsed());
        assert_eq!(heard, vec![0, 1, 2, 3], "sentences advance in order");
        assert!(!ra.fallback, "all from the cache, not the system voice");
        assert!(ra.error.is_none());
    }
}
