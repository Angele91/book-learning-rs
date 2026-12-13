//! Preparing audio ahead of reading: "this chapter" or "the whole book" put
//! on disk before the voice needs it (v1's `audioLedger` job, one at a time).
//!
//! - Only the disk is touched: a sentence already in a cache counts as done,
//!   a missing one is made by Fish and stored. Nothing is decoded, and the
//!   system voice is never used (its audio is not kept, so it prepares
//!   nothing).
//! - The voice goes first: while the synthesis queue has work for the
//!   playing voice, the preparers wait.
//! - One job at a time; starting another replaces it. Sentences can arrive
//!   in parts (`add`) while the book is still being read for them.
//! - Without a Fish key, what is on disk still counts; the first missing
//!   sentences fail the job.
//! - Three failures in a row end the job with the last error: a Fish that is
//!   down, out of credit or refusing the key fails the next sentence too.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::{AudioCache, Request, SynthQueue, VoiceError, fish::FishClient};

/// Failures in a row that end a job.
const GIVE_UP_AFTER: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    /// Sentences are being checked or made.
    Running,
    Done,
    Stopped,
    Failed,
}

/// What the job has done so far, for the reader's status line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WarmStatus {
    /// Increases with every `start`; a caller can tell its job from a newer one.
    pub job: u64,
    pub label: String,
    pub phase: Phase,
    /// Sentences known so far (grows while the book is being read).
    pub total: usize,
    /// On disk now: found there or made.
    pub done: usize,
    /// Of `done`, made by Fish during this job.
    pub made: usize,
    pub error: Option<String>,
    /// (on disk, total) per group: the reader's chapters.
    pub groups: BTreeMap<usize, (usize, usize)>,
    /// Groups with a sentence being checked or made right now.
    pub working: BTreeMap<usize, usize>,
}

#[derive(Default)]
struct State {
    status: WarmStatus,
    pending: VecDeque<(Request, usize)>,
    /// Keys seen in this job, so a sentence repeated in the book is one.
    seen: HashSet<String>,
    /// No more sentences will be added.
    sealed: bool,
    in_flight: usize,
    failures_in_row: usize,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    work: Condvar,
    cache: AudioCache,
    fish: Option<FishClient>,
    voice: Option<Arc<SynthQueue>>,
}

pub struct Warmer {
    shared: Arc<Shared>,
}

impl Warmer {
    /// `voice` is the playing voice's queue: preparing waits while it is busy.
    pub fn new(cache: AudioCache, fish: Option<FishClient>, voice: Option<Arc<SynthQueue>>, workers: usize) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            work: Condvar::new(),
            cache,
            fish,
            voice,
        });
        for n in 0..workers.max(1) {
            let s = shared.clone();
            std::thread::Builder::new()
                .name(format!("bl-warm-{n}"))
                .spawn(move || worker(&s))
                .expect("warm worker");
        }
        Warmer { shared }
    }

    /// Begins a job (ending any other); returns its number for `add`/`seal`.
    pub fn start(&self, label: &str) -> u64 {
        let mut st = self.shared.state.lock().unwrap();
        let job = st.status.job + 1;
        st.pending.clear();
        st.seen.clear();
        st.sealed = false;
        st.failures_in_row = 0;
        st.status = WarmStatus {
            job,
            label: label.to_string(),
            phase: Phase::Running,
            ..Default::default()
        };
        job
    }

    /// More sentences for job `job`, counted under `group` (ignored once the
    /// job is over or replaced).
    pub fn add(&self, job: u64, group: usize, requests: Vec<Request>) {
        let mut st = self.shared.state.lock().unwrap();
        if st.status.job != job || st.status.phase != Phase::Running {
            return;
        }
        for r in requests {
            if st.seen.insert(r.key.clone()) {
                st.status.total += 1;
                st.status.groups.entry(group).or_default().1 += 1;
                st.pending.push_back((r, group));
            }
        }
        drop(st);
        self.shared.work.notify_all();
    }

    /// No more sentences for `job`: it is done once these are.
    pub fn seal(&self, job: u64) {
        let mut st = self.shared.state.lock().unwrap();
        if st.status.job == job {
            st.sealed = true;
            settle(&mut st);
        }
    }

    /// Ends the job; what is on disk stays.
    pub fn stop(&self) {
        let mut st = self.shared.state.lock().unwrap();
        st.pending.clear();
        if st.status.phase == Phase::Running {
            st.status.phase = Phase::Stopped;
        }
    }

    /// Whether `key` is in a cache (for showing what is ready).
    pub fn on_disk(&self, key: &str) -> bool {
        self.shared.cache.contains(key)
    }

    pub fn status(&self) -> WarmStatus {
        self.shared.state.lock().unwrap().status.clone()
    }
}

impl Drop for Warmer {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().shutdown = true;
        self.shared.work.notify_all();
    }
}

/// Done when sealed and nothing is left or out.
fn settle(st: &mut State) {
    if st.status.phase == Phase::Running && st.sealed && st.pending.is_empty() && st.in_flight == 0 {
        st.status.phase = Phase::Done;
    }
}

fn worker(s: &Shared) {
    loop {
        let (req, group, job) = {
            let mut st = s.state.lock().unwrap();
            loop {
                if st.shutdown {
                    return;
                }
                if st.status.phase == Phase::Running
                    && let Some((r, group)) = st.pending.pop_front()
                {
                    st.in_flight += 1;
                    *st.status.working.entry(group).or_default() += 1;
                    break (r, group, st.status.job);
                }
                st = s.work.wait(st).unwrap();
            }
        };
        let outcome = if s.cache.contains(&req.key) {
            Ok(false)
        } else {
            // The playing voice first.
            while s.voice.as_ref().is_some_and(|q| q.busy()) {
                std::thread::sleep(Duration::from_millis(200));
            }
            match &s.fish {
                Some(f) => f
                    .speak(&req.text, &req.voice, &req.model)
                    .and_then(|wav| s.cache.put(&req.key, &wav))
                    .map(|_| true),
                None => Err(VoiceError::NoKey),
            }
        };
        let mut st = s.state.lock().unwrap();
        st.in_flight -= 1;
        if st.status.job == job
            && let Some(n) = st.status.working.get_mut(&group)
        {
            *n -= 1;
            if *n == 0 {
                st.status.working.remove(&group);
            }
        }
        if st.status.job == job {
            match outcome {
                Ok(made) => {
                    st.failures_in_row = 0;
                    st.status.done += 1;
                    st.status.groups.entry(group).or_default().0 += 1;
                    if made {
                        st.status.made += 1;
                    }
                }
                Err(e) => {
                    st.failures_in_row += 1;
                    if st.failures_in_row >= GIVE_UP_AFTER && st.status.phase == Phase::Running {
                        st.status.phase = Phase::Failed;
                        st.status.error = Some(e.to_string());
                        st.pending.clear();
                    }
                }
            }
            settle(&mut st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(key: &str) -> Request {
        Request {
            key: key.into(),
            text: key.into(),
            voice: "v".into(),
            model: "m".into(),
            lang: "es".into(),
            rate: 1.0,
        }
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("bl-warm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn wait_for(w: &Warmer, phase: Phase) -> WarmStatus {
        for _ in 0..200 {
            let s = w.status();
            if s.phase == phase {
                return s;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("never reached {phase:?}: {:?}", w.status());
    }

    #[test]
    fn sentences_already_on_disk_finish_the_job_without_fish() {
        let cache = AudioCache::new(temp("disk"), vec![]);
        let wav = crate::wav::from_pcm16(&[1, 0, 2, 0], 44_100);
        cache.put("a", &wav).unwrap();
        cache.put("b", &wav).unwrap();
        // A client that is never called: both sentences are on disk.
        let fish = FishClient::new("unused".into()).unwrap();
        let w = Warmer::new(cache, Some(fish), None, 2);
        let job = w.start("este capítulo");
        w.add(job, 7, vec![req("a"), req("b"), req("a")]);
        w.seal(job);
        let s = wait_for(&w, Phase::Done);
        assert_eq!((s.total, s.done, s.made), (2, 2, 0), "a repeated sentence counts once");
        assert_eq!(s.groups.get(&7), Some(&(2, 2)), "counted under its chapter");
        assert!(s.working.is_empty(), "nothing is being made once done");
    }

    #[test]
    fn without_a_key_what_is_on_disk_counts_and_the_rest_fails() {
        let cache = AudioCache::new(temp("nokey"), vec![]);
        cache.put("a", &crate::wav::from_pcm16(&[1, 0, 2, 0], 44_100)).unwrap();
        let w = Warmer::new(cache, None, None, 1);
        let job = w.start("libro");
        w.add(job, 0, vec![req("a"), req("x"), req("y"), req("z"), req("w")]);
        w.seal(job);
        let s = wait_for(&w, Phase::Failed);
        assert_eq!(s.done, 1, "the sentence on disk is counted");
        assert!(s.error.is_some());
    }

    #[test]
    fn a_new_job_replaces_the_old() {
        let w = Warmer::new(AudioCache::new(temp("replace"), vec![]), None, None, 1);
        let first = w.start("libro");
        let second = w.start("libro");
        assert!(second > first);
        w.add(first, 0, vec![req("x")]);
        assert_eq!(w.status().total, 0, "sentences for an old job are ignored");
    }
}
