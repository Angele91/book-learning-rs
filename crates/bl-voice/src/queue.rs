//! The synthesis queue: one place that turns sentences into playable audio.
//!
//! - A request is answered from the app's cache, then v1's; otherwise Fish makes it
//!   (and it is cached); if Fish cannot, the system voice does (not cached, so
//!   Fish gets another chance next time).
//! - The audio is stretched to the reader's speed here, off the UI thread
//!   (~3% of the sentence's length), so playback only ever appends.
//! - What is about to play goes first; precaching waits. The same sentence
//!   requested twice is made once.
//! - `workers` requests run at a time (v1: 4 for Fish).

use std::collections::{HashMap, VecDeque};
use std::num::{NonZeroU16, NonZeroU32};
use std::sync::{Arc, Condvar, Mutex};

use crate::fish::{FishClient, Priority as FishPriority};
use crate::{AudioCache, Clip, VoiceError, system, wav};

/// One sentence to make audible.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The cache key (`bl_core::speech::fish_cache_key`).
    pub key: String,
    pub text: String,
    pub voice: String,
    pub model: String,
    /// The book's language, for the system voice.
    pub lang: String,
    /// Playback speed (1.5 = v1's setting); pitch is kept.
    pub rate: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// About to play: ahead of everything else.
    Now,
    /// Precaching.
    Later,
}

/// Where the source of a clip came from (shown to the reader when it is the
/// fallback voice).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Cache,
    Fish,
    /// Kokoro, on this machine.
    Local,
    System,
}

pub type Outcome = Result<(Arc<Clip>, Source), VoiceError>;

#[derive(Default)]
struct Slot {
    done: Mutex<Option<Outcome>>,
    ready: Condvar,
}

/// A request's answer, now or later.
#[derive(Clone)]
pub struct Ticket(Arc<Slot>);

impl Ticket {
    pub fn try_get(&self) -> Option<Outcome> {
        self.0.done.lock().unwrap().clone()
    }

    /// Blocks until answered (tests and tools; the app polls `try_get`).
    pub fn wait(&self) -> Outcome {
        let mut g = self.0.done.lock().unwrap();
        while g.is_none() {
            g = self.0.ready.wait(g).unwrap();
        }
        g.clone().unwrap()
    }
}

type Id = (String, u32);

fn id(r: &Request) -> Id {
    (r.key.clone(), (r.rate * 1000.0) as u32)
}

#[derive(Default)]
struct State {
    pending: VecDeque<(Request, Priority, Arc<Slot>)>,
    slots: HashMap<Id, Arc<Slot>>,
    /// Requests a worker is producing now.
    running: usize,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    work: Condvar,
    cache: AudioCache,
    fish: Option<FishClient>,
}

pub struct SynthQueue {
    shared: Arc<Shared>,
}

impl SynthQueue {
    pub fn new(cache: AudioCache, fish: Option<FishClient>, workers: usize) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            work: Condvar::new(),
            cache,
            fish,
        });
        for n in 0..workers.max(1) {
            let s = shared.clone();
            std::thread::Builder::new()
                .name(format!("bl-voice-{n}"))
                .spawn(move || worker(&s))
                .expect("voice worker");
        }
        SynthQueue { shared }
    }

    /// Asks for `req`; the same sentence asked again gets the same ticket.
    /// Asking `Now` for something queued `Later` moves it to the front.
    pub fn request(&self, req: Request, priority: Priority) -> Ticket {
        let mut st = self.shared.state.lock().unwrap();
        let key = id(&req);
        if let Some(slot) = st.slots.get(&key).cloned() {
            if priority == Priority::Now
                && let Some(pos) = st.pending.iter().position(|(r, _, _)| id(r) == key)
            {
                let (r, _, slot) = st.pending.remove(pos).unwrap();
                enqueue(&mut st.pending, (r, Priority::Now, slot));
            }
            return Ticket(slot);
        }
        let slot = Arc::new(Slot::default());
        st.slots.insert(key, slot.clone());
        enqueue(&mut st.pending, (req, priority, slot.clone()));
        drop(st);
        self.shared.work.notify_one();
        Ticket(slot)
    }

    /// Drops what has not started (the reader jumped elsewhere) and forgets
    /// finished answers beyond the most recent `keep`.
    pub fn cancel_pending(&self) {
        let mut st = self.shared.state.lock().unwrap();
        let dropped: Vec<Id> = st.pending.drain(..).map(|(r, _, _)| id(&r)).collect();
        for k in dropped {
            st.slots.remove(&k);
        }
        // Finished answers stay addressable until the next cancel; keep the
        // map from growing without bound across a long sitting.
        if st.slots.len() > 256 {
            st.slots.retain(|_, s| s.done.lock().unwrap().is_none());
        }
    }

    /// Whether anything is waiting or being made (preparing yields to it).
    pub fn busy(&self) -> bool {
        let st = self.shared.state.lock().unwrap();
        !st.pending.is_empty() || st.running > 0
    }

    /// Whether `key` is already on disk (no synthesis needed).
    pub fn is_cached(&self, key: &str) -> bool {
        self.shared.cache.contains(key)
    }
}

impl Drop for SynthQueue {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().shutdown = true;
        self.shared.work.notify_all();
    }
}

fn worker(s: &Shared) {
    loop {
        let (req, priority, slot) = {
            let mut st = s.state.lock().unwrap();
            loop {
                if st.shutdown {
                    return;
                }
                if let Some(job) = st.pending.pop_front() {
                    st.running += 1;
                    break job;
                }
                st = s.work.wait(st).unwrap();
            }
        };
        let outcome = produce(s, &req, priority);
        s.state.lock().unwrap().running -= 1;
        *slot.done.lock().unwrap() = Some(outcome);
        slot.ready.notify_all();
    }
}

/// `Now` goes after the other `Now` requests, in the order asked; `Later` last.
fn enqueue(pending: &mut VecDeque<(Request, Priority, Arc<Slot>)>, item: (Request, Priority, Arc<Slot>)) {
    match item.1 {
        Priority::Now => {
            let at = pending.iter().position(|(_, p, _)| *p == Priority::Later).unwrap_or(pending.len());
            pending.insert(at, item);
        }
        Priority::Later => pending.push_back(item),
    }
}

/// Precaching waits at Fish's gate like preparing ahead, leaving a place for what plays.
fn fish_priority(p: Priority) -> FishPriority {
    match p {
        Priority::Now => FishPriority::Now,
        Priority::Later => FishPriority::Ahead,
    }
}

/// Fish's audio on disk; else, with a key, Fish; else (or when Fish fails)
/// Kokoro's on disk, then Kokoro; the system voice last.
fn produce(s: &Shared, req: &Request, priority: Priority) -> Outcome {
    let local = crate::kokoro::cache_key(&req.key);
    let (bytes, source) = if let Some(b) = s.cache.get(&req.key) {
        (b, Source::Cache)
    } else {
        let fished = match &s.fish {
            Some(f) if f.available() => f.speak_as(fish_priority(priority), &req.text, &req.voice, &req.model),
            _ => Err(VoiceError::NoKey),
        };
        match fished {
            Ok(b) => {
                let _ = s.cache.put(&req.key, &b);
                (b, Source::Fish)
            }
            Err(_) => match s.cache.get(&local) {
                Some(b) => (b, Source::Cache),
                None => match crate::kokoro::engine().map(|k| k.speak(&req.text, &req.lang)) {
                    Some(Ok(b)) => {
                        let _ = s.cache.put(&local, &b);
                        (b, Source::Local)
                    }
                    _ => (system::speak(&req.text, &req.lang)?, Source::System),
                },
            },
        }
    };
    let clip = wav::decode(&bytes)?;
    Ok((Arc::new(stretch(clip, req.rate)?), source))
}

/// Tempo change with the pitch kept (WSOLA), as v1's player did with
/// `playbackRate`.
pub fn stretch(clip: Clip, rate: f32) -> Result<Clip, VoiceError> {
    if (rate - 1.0).abs() < 0.01 {
        return Ok(clip);
    }
    let r = NonZeroU32::new(clip.rate).ok_or_else(|| VoiceError::Audio("rate 0".into()))?;
    let c = NonZeroU16::new(clip.channels).ok_or_else(|| VoiceError::Audio("0 channels".into()))?;
    let samples = wsola::stretch(&clip.samples, r, c, rate).map_err(|e| VoiceError::Audio(format!("{e:?}")))?;
    Ok(Clip { samples, ..clip })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("bl-queue-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn req(key: &str, rate: f32) -> Request {
        Request {
            key: key.into(),
            text: "hola".into(),
            voice: "v".into(),
            model: "m".into(),
            lang: "es".into(),
            rate,
        }
    }

    /// One second of a 440 Hz tone, cached under `key`.
    fn cached_tone(dir: &std::path::Path, key: &str) {
        let pcm: Vec<u8> = (0..44_100)
            .flat_map(|i| {
                let s = ((i as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 8000.0) as i16;
                s.to_le_bytes()
            })
            .collect();
        std::fs::write(dir.join(format!("{key}.wav")), wav::from_pcm16(&pcm, 44_100)).unwrap();
    }

    #[test]
    fn a_cached_sentence_is_answered_from_disk_and_stretched() {
        let dir = temp("cached");
        cached_tone(&dir, "k");
        let q = SynthQueue::new(AudioCache::new(dir.clone(), vec![]), None, 2);
        let (clip, source) = q.request(req("k", 1.5), Priority::Now).wait().unwrap();
        assert_eq!(source, Source::Cache);
        // One second at 1.5x lasts about two thirds of a second.
        let ms = clip.duration_ms();
        assert!((640..=700).contains(&ms), "{ms} ms");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_same_sentence_twice_shares_one_ticket() {
        let dir = temp("dedupe");
        cached_tone(&dir, "k");
        let q = SynthQueue::new(AudioCache::new(dir.clone(), vec![]), None, 1);
        let a = q.request(req("k", 1.5), Priority::Later);
        let b = q.request(req("k", 1.5), Priority::Now);
        assert!(Arc::ptr_eq(&a.0, &b.0));
        // At another speed it is another clip.
        let c = q.request(req("k", 1.0), Priority::Now);
        assert!(!Arc::ptr_eq(&a.0, &c.0));
        a.wait().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_plays_next_is_made_first_and_ahead_waits_at_fish() {
        let mut pending = VecDeque::new();
        let slot = Arc::new(Slot::default());
        for (k, p) in [("later", Priority::Later), ("a", Priority::Now), ("b", Priority::Now), ("c", Priority::Now)] {
            enqueue(&mut pending, (req(k, 1.0), p, slot.clone()));
        }
        // Asking `Now` for the one queued `Later` puts it after the others asked `Now`.
        let pos = pending.iter().position(|(r, _, _)| r.key == "later").unwrap();
        let (r, _, s) = pending.remove(pos).unwrap();
        enqueue(&mut pending, (r, Priority::Now, s));
        let order: Vec<_> = pending.iter().map(|(r, _, _)| r.key.as_str()).collect();
        assert_eq!(order, ["a", "b", "c", "later"]);
        assert_eq!(fish_priority(Priority::Now), FishPriority::Now);
        assert_eq!(fish_priority(Priority::Later), FishPriority::Ahead);
    }

    #[test]
    fn without_cache_or_key_the_system_voice_speaks() {
        let dir = temp("system");
        let q = SynthQueue::new(AudioCache::new(dir.clone(), vec![]), None, 1);
        match q.request(req("missing", 1.0), Priority::Now).wait() {
            Ok((clip, source)) => {
                assert_eq!(source, Source::System);
                assert!(clip.duration_ms() > 100);
                assert!(!dir.join("missing.wav").exists(), "the fallback voice is not cached");
            }
            // A machine without the Spanish voice installed cannot run this.
            Err(VoiceError::System(e)) => eprintln!("system voice unavailable here: {e}"),
            Err(e) => panic!("{e}"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
