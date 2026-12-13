//! Study generation in the background: one worker thread, its own library
//! connection and its own Claude client, one job at a time. A job exists
//! only because the reader did something (finished a stretch, opened the
//! study screen); nothing walks the library on its own.

use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use bl_ai::Claude;
use bl_ai::study::{self, DueIdea, Refusal, UnitText, Written};
use bl_store::Store;
use bl_store::study::NewConcept;

use crate::measure::now_ms;

pub enum Job {
    /// A stretch the voice read to its end.
    Unit {
        book_id: String,
        chapter: i64,
        unit_key: String,
        text: UnitText,
    },
    /// Concepts that came due without exercises (v1's, or turned down).
    Exercises { concept_ids: Vec<String> },
}

/// What the worker is doing, for the screens to show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub queued: usize,
    pub running: Option<String>,
    pub last: Option<String>,
    /// Bumped after every job, so a screen knows to reload.
    pub finished: u64,
}

#[derive(Clone)]
pub struct StudyJobs {
    tx: Option<Sender<Job>>,
    pub status: Arc<Mutex<Status>>,
}

impl StudyJobs {
    /// No database file (tests in memory): jobs are dropped.
    pub fn disabled() -> Self {
        StudyJobs { tx: None, status: Arc::default() }
    }

    pub fn start(db: PathBuf, model: Option<String>) -> Self {
        let (tx, rx) = channel::<Job>();
        let status: Arc<Mutex<Status>> = Arc::default();
        let st = status.clone();
        std::thread::spawn(move || {
            let Ok(mut store) = Store::open(&db) else { return };
            let _ = store.fail_abandoned_jobs(now_ms());
            let claude = Claude::from_keychain(model);
            for job in rx {
                let label = match &job {
                    Job::Unit { text, .. } => format!("escribiendo preguntas de «{}»", text.section_title),
                    Job::Exercises { concept_ids } => format!("preparando {} ejercicios", concept_ids.len()),
                };
                {
                    let mut s = st.lock().unwrap();
                    s.queued = s.queued.saturating_sub(1);
                    s.running = Some(label);
                }
                let note = run(&mut store, &claude, job);
                let mut s = st.lock().unwrap();
                s.running = None;
                s.last = Some(note);
                s.finished += 1;
            }
        });
        StudyJobs { tx: Some(tx), status }
    }

    pub fn submit(&self, job: Job) {
        if let Some(tx) = &self.tx
            && tx.send(job).is_ok()
        {
            self.status.lock().unwrap().queued += 1;
        }
    }

    pub fn snapshot(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}

fn record(store: &Store, book_id: &str, ids: &[(String, String)], refused: &[Refusal], now: i64) {
    for r in refused {
        let concept = ids.iter().find(|(claim, _)| *claim == r.claim).map(|(_, id)| id.as_str());
        let _ = store.record_failure(book_id, concept, r.kind, r.stage, &r.reason, now);
    }
}

fn run(store: &mut Store, claude: &Claude, job: Job) -> String {
    let now = now_ms();
    match job {
        Job::Unit { book_id, chapter, unit_key, text } => {
            if store.unit_studied(&book_id, chapter, &unit_key).unwrap_or(true) {
                return "ese tramo ya tenía preguntas".into();
            }
            let job_id = store.start_job("study-unit", Some(&book_id), now).ok();
            let rules = store.active_rules(&book_id).unwrap_or_default();
            let outcome = study::write_unit(claude, &text, &rules);
            let note = match outcome {
                Ok((written, refused)) => {
                    let concepts: Vec<NewConcept> = written.iter().map(to_new).collect();
                    match store.store_unit(&book_id, chapter, &unit_key, &concepts, study::PROMPT_VERSION, now_ms()) {
                        Ok(ids) => {
                            let pairs: Vec<(String, String)> =
                                written.iter().map(|w| w.claim.clone()).zip(ids).collect();
                            record(store, &book_id, &pairs, &refused, now_ms());
                            let live = written.iter().filter(|w| w.suspended.is_none()).count();
                            format!("«{}»: {live} ideas nuevas para estudiar", text.section_title)
                        }
                        Err(e) => format!("no se pudo guardar: {e}"),
                    }
                }
                Err(e) => format!("no se pudieron escribir preguntas: {e}"),
            };
            if let Some(id) = job_id {
                let failed = note.starts_with("no se");
                let _ = store.finish_job(&id, failed.then_some(note.as_str()), now_ms());
            }
            note
        }
        Job::Exercises { concept_ids } => {
            let concepts: Vec<_> = concept_ids.iter().filter_map(|id| store.concept(id).ok().flatten()).collect();
            let Some(first) = concepts.first() else { return String::new() };
            let book_id = first.book_id.clone();
            let language = store
                .book(&book_id)
                .ok()
                .flatten()
                .and_then(|b| b.language)
                .unwrap_or_default();
            let rules = store.active_rules(&book_id).unwrap_or_default();
            let ideas: Vec<DueIdea> = concepts
                .iter()
                .map(|c| DueIdea { claim: c.claim.clone(), topic: c.topic.clone(), problem: None })
                .collect();
            match study::write_exercises(claude, &ideas, &language, &rules) {
                Ok((written, refused)) => {
                    let pairs: Vec<(String, String)> =
                        concepts.iter().map(|c| (c.claim.clone(), c.id.clone())).collect();
                    record(store, &book_id, &pairs, &refused, now_ms());
                    let mut ready = 0;
                    for (c, w) in concepts.iter().zip(&written) {
                        if let Some(reason) = &w.suspended {
                            let _ = store.suspend_concept(&c.id, reason, now_ms());
                            continue;
                        }
                        let _ = store.mark_judged(&c.id, now_ms());
                        // Ideas without exercises get their true/false; the
                        // card's question comes only with a chapter's writing.
                        if let Some(p) = &w.false_statement {
                            let _ = store.add_exercise(&c.id, "tf", p, study::PROMPT_VERSION, now_ms());
                        }
                        ready += w.false_statement.is_some() as usize;
                    }
                    format!("{ready} ejercicios listos")
                }
                Err(e) => format!("no se pudieron preparar ejercicios: {e}"),
            }
        }
    }
}

fn to_new(w: &Written) -> NewConcept {
    NewConcept {
        anchor_id: w.anchor_id.clone(),
        claim: w.claim.clone(),
        context: w.context.clone(),
        topic: w.topic.clone(),
        source_quote: w.source_quote.clone(),
        importance: w.importance,
        false_statement: w.false_statement.clone(),
        question: w.question.clone(),
        why: w.why.clone(),
        suspended: w.suspended.clone(),
    }
}
