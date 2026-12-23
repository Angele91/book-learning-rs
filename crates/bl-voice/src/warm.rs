//! Preparing audio ahead of reading: "this chapter" or "the whole book" put
//! on disk before the voice needs it (v1's `audioLedger` job, one at a time).
//!
//! - Only the disk is touched: a sentence already in a cache counts as done,
//!   a missing one is made by Fish and stored; without a Fish key, by
//!   Kokoro (stored under its own key, `kokoro::cache_key`). Nothing is decoded, and the
//!   system voice is never used (its audio is not kept, so it prepares
//!   nothing).
//! - The voice goes first: while the synthesis queue has work for the
//!   playing voice, the preparers wait.
//! - One job at a time; starting another replaces it. Sentences can arrive
//!   in parts (`add`) while the book is still being read for them.
//! - `enqueue` adds to the running job instead (sections asked for one after
//!   another are made in that order), and `drop_groups` takes queued ones
//!   back out.
//! - Requests to Fish go through its gate (`fish::Priority::Ahead`): the
//!   account's limit of open requests, one place left for the voice.
//! - Without a Fish key, what is on disk still counts; the first missing
//!   sentences fail the job.
//! - Three failures in a row end the job with the last error: a Fish that is
//!   down, out of credit or refusing the key fails the next sentence too.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::{
    AudioCache, Request, SynthQueue, VoiceError,
    fish::{FishClient, Priority},
};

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
    /// What was asked for, in order, with its groups: names the job while
    /// any of it is left.
    asked: Vec<(String, Vec<usize>)>,
}

/// The job named after the first thing asked for that is not done yet, and
/// how many more are behind it.
fn relabel(st: &mut State) {
    let left: Vec<&String> = st
        .asked
        .iter()
        .filter(|(_, gs)| gs.iter().any(|g| st.status.groups.get(g).is_some_and(|(d, t)| d < t)))
        .map(|(l, _)| l)
        .collect();
    if let Some(first) = left.first() {
        st.status.label = match left.len() {
            1 => (*first).clone(),
            n => format!("{first} y {} más en cola", n - 1),
        };
    }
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
        Self::with_workers(cache, fish, voice, workers.max(1))
    }

    /// As `new`; with no workers nothing is ever taken from the queue (tests).
    fn with_workers(cache: AudioCache, fish: Option<FishClient>, voice: Option<Arc<SynthQueue>>, workers: usize) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            work: Condvar::new(),
            cache,
            fish,
            voice,
        });
        for n in 0..workers {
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
        st.asked.clear();
        st.status = WarmStatus {
            job,
            label: label.to_string(),
            phase: Phase::Running,
            ..Default::default()
        };
        job
    }

    /// Sentences already known, per group, behind whatever is running (or
    /// as a new job when nothing is). Returns the job they are in.
    pub fn enqueue(&self, label: &str, parts: Vec<(usize, Vec<Request>)>) -> u64 {
        let mut st = self.shared.state.lock().unwrap();
        if st.status.phase != Phase::Running {
            let job = st.status.job + 1;
            st.pending.clear();
            st.seen.clear();
            st.failures_in_row = 0;
            st.asked.clear();
            st.status = WarmStatus { job, phase: Phase::Running, ..Default::default() };
            // Everything is here: it is done once these are.
            st.sealed = true;
        }
        let groups = parts.iter().map(|(g, _)| *g).collect();
        st.asked.push((label.to_string(), groups));
        for (group, requests) in parts {
            st.status.groups.entry(group).or_default();
            for r in requests {
                if st.seen.insert(r.key.clone()) {
                    st.status.total += 1;
                    st.status.groups.entry(group).or_default().1 += 1;
                    st.pending.push_back((r, group));
                }
            }
        }
        relabel(&mut st);
        if st.status.label.is_empty() {
            st.status.label = label.to_string();
        }
        settle(&mut st);
        let job = st.status.job;
        drop(st);
        self.shared.work.notify_all();
        job
    }

    /// Takes `groups`' sentences not started yet out of the running job;
    /// false when none of them was waiting.
    pub fn drop_groups(&self, groups: &[usize]) -> bool {
        let mut st = self.shared.state.lock().unwrap();
        if st.status.phase != Phase::Running {
            return false;
        }
        let before = st.pending.len();
        st.pending.retain(|(_, g)| !groups.contains(g));
        if st.pending.len() == before {
            return false;
        }
        for g in groups {
            let working = st.status.working.get(g).copied().unwrap_or(0);
            if let Some((done, total)) = st.status.groups.get_mut(g) {
                // What is being made now still counts; the rest goes.
                let dropped = *total - *done - working;
                *total -= dropped;
                st.status.total -= dropped;
            }
            if st.status.groups.get(g).is_some_and(|(d, t)| *d == 0 && *t == 0) {
                st.status.groups.remove(g);
            }
        }
        st.asked.retain(|(_, gs)| !gs.iter().all(|g| groups.contains(g)));
        relabel(&mut st);
        settle(&mut st);
        true
    }

    /// Whether `group` has sentences waiting their turn in the running job.
    pub fn queued(&self, group: usize) -> bool {
        let st = self.shared.state.lock().unwrap();
        st.status.phase == Phase::Running && st.pending.iter().any(|(_, g)| *g == group)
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

    /// Whether `key` is in a cache, Fish's or Kokoro's (for showing what is
    /// ready).
    pub fn on_disk(&self, key: &str) -> bool {
        self.shared.cache.contains(key) || self.shared.cache.contains(&crate::kokoro::cache_key(key))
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
        let local = crate::kokoro::cache_key(&req.key);
        let fish = s.fish.as_ref().filter(|f| f.available());
        let outcome = if s.cache.contains(&req.key) || (fish.is_none() && s.cache.contains(&local)) {
            Ok(false)
        } else if fish.is_none()
            && let Some(k) = crate::kokoro::engine()
        {
            // The playing voice first: Kokoro is one model on the CPU.
            while s.voice.as_ref().is_some_and(|q| q.busy()) {
                std::thread::sleep(Duration::from_millis(200));
            }
            k.speak(&req.text, &req.lang).and_then(|wav| s.cache.put(&local, &wav)).map(|_| true)
        } else {
            // The playing voice first.
            while s.voice.as_ref().is_some_and(|q| q.busy()) {
                std::thread::sleep(Duration::from_millis(200));
            }
            match &s.fish {
                Some(f) => f
                    .speak_as(Priority::Ahead, &req.text, &req.voice, &req.model)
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
                    relabel(&mut st);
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
    fn asking_again_queues_behind_and_a_queued_part_can_be_taken_back() {
        // No workers: what is queued stays queued.
        let w = Warmer::with_workers(AudioCache::new(temp("queue"), vec![]), None, None, 0);
        let first = w.enqueue("«Uno»", vec![(1, vec![req("a"), req("b")])]);
        let second = w.enqueue("«Dos»", vec![(2, vec![req("c"), req("a")])]);
        assert_eq!(first, second, "the second goes in the same job");
        let s = w.status();
        assert_eq!((s.total, s.groups[&1], s.groups[&2]), (3, (0, 2), (0, 1)), "a sentence already queued counts once");
        assert_eq!(s.label, "«Uno» y 1 más en cola");
        assert!(w.queued(2));

        assert!(w.drop_groups(&[2]), "asked again while waiting: taken back");
        let s = w.status();
        assert_eq!((s.total, s.groups.contains_key(&2), s.label.as_str()), (2, false, "«Uno»"));
        assert!(!w.queued(2));
        assert!(!w.drop_groups(&[9]), "nothing waiting under that group");
        assert_eq!(w.status().phase, Phase::Running, "«Uno» is still to do");

        // Done (here: taken back), a new ask starts a new job.
        assert!(w.drop_groups(&[1]));
        assert_eq!(w.status().phase, Phase::Done);
        assert!(w.enqueue("«Tres»", vec![(3, vec![req("d")])]) > first);
    }

    #[test]
    fn the_label_names_what_is_left_and_how_much_is_behind() {
        let mut st = State::default();
        st.status.groups.insert(1, (2, 2));
        st.status.groups.insert(2, (0, 3));
        st.status.groups.insert(3, (0, 1));
        st.asked = vec![("«Uno»".into(), vec![1]), ("«Dos»".into(), vec![2]), ("«Tres»".into(), vec![3])];
        relabel(&mut st);
        assert_eq!(st.status.label, "«Dos» y 1 más en cola", "the finished one is not named");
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
