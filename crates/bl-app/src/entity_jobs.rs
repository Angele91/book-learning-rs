//! Entities in the background: one worker thread with
//! its own library connection. It downloads the model the first time, then
//! walks the library and runs the model on every chapter not yet done, one
//! book at a time. Then Haiku writes, book by book, the techniques of each
//! chapter and a description of each entity shown. The reader chose this to
//! run on its own, unlike study jobs; `BL_NO_ENTITIES=1` turns it all off,
//! `BL_NO_ENTITY_WRITING=1` only Haiku's part.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bl_entities::{detect::Detector, model};
use bl_store::Store;

use crate::measure::now_ms;

/// What the worker is doing, for the screens to show: nothing happens out of
/// the reader's sight.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Downloading { done: u64, total: u64 },
    Working { title: String, book: usize, books: usize, chapter: usize, of: usize },
    /// Haiku writing a book's techniques or descriptions.
    Writing { title: String, book: usize, books: usize, what: String },
    /// Every book is done.
    Done,
    Failed(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub phase: Phase,
    /// Bumped after every chapter stored, so a screen knows to reload.
    pub finished: u64,
}

#[derive(Clone)]
pub struct EntityJobs {
    pub status: Arc<Mutex<Status>>,
    wake: Wake,
}

impl gpui::Global for EntityJobs {}

/// The worker sleeps between rounds; a kind added in Settings wakes it.
#[derive(Clone, Default)]
struct Wake(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl Wake {
    fn wait(&self, at_most: std::time::Duration) {
        let (lock, cv) = &*self.0;
        let woken = lock.lock().unwrap();
        let mut woken = cv.wait_timeout_while(woken, at_most, |w| !*w).unwrap().0;
        *woken = false;
    }

    fn ring(&self) {
        let (lock, cv) = &*self.0;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
}

impl EntityJobs {
    /// No database file (tests in memory), or turned off: nothing runs.
    pub fn disabled() -> Self {
        EntityJobs { status: Arc::default(), wake: Wake::default() }
    }

    /// `db` is the library; the model goes in the folder beside it.
    pub fn start(db: PathBuf) -> Self {
        if std::env::var("BL_NO_ENTITIES").is_ok_and(|v| v == "1") {
            return Self::disabled();
        }
        let status: Arc<Mutex<Status>> = Arc::default();
        let wake = Wake::default();
        let ring = wake.clone();
        let st = status.clone();
        let set = move |phase: Phase| st.lock().unwrap().phase = phase;
        let st2 = status.clone();
        std::thread::spawn(move || {
            let fail = |e: String| set(Phase::Failed(e));
            let Some(data) = db.parent().map(PathBuf::from) else { return };
            let Ok(mut store) = Store::open(&db) else { return fail("no se pudo abrir la biblioteca".into()) };
            let dir = model::dir(&data);
            if !model::files_ready(&dir) {
                let r = model::download(&dir, |done, total| set(Phase::Downloading { done, total }));
                if let Err(e) = r {
                    return fail(format!("no se pudo descargar el modelo: {e}"));
                }
            }
            // Half the cores: the reader keeps reading while it runs.
            let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).max(1));
            let detector = match Detector::load(&dir, threads) {
                Ok(d) => d,
                Err(e) => return fail(format!("no se pudo cargar el modelo: {e}")),
            };
            let writing_on = !std::env::var("BL_NO_ENTITY_WRITING").is_ok_and(|v| v == "1");
            let claude = bl_ai::Claude::from_keychain(Some(bl_ai::entities::MODEL.into()));
            let mut tried = std::collections::HashSet::new();
            let mut haiku_down: Option<String> = None;
            // Round after round: a new book, or a kind the reader added (which
            // makes every chapter be done again), is picked up by the next.
            loop {
                let custom = bl_entities::custom_labels(&store).unwrap_or_default();
                let labels = bl_entities::model_labels(&custom);
                let library = store.library().unwrap_or_default();
                let books = library.len();
                for (i, entry) in library.iter().enumerate() {
                    let book = &entry.book;
                    let r = bl_entities::process_book(&mut store, &detector, &book.id, &book.file_path, &labels, now_ms, |chapter, of| {
                        set(Phase::Working { title: book.title.clone(), book: i + 1, books, chapter, of });
                        st2.lock().unwrap().finished += 1;
                    });
                    if let Err(e) = r {
                        // One book that fails does not stop the others.
                        eprintln!("entities: «{}»: {e}", book.title);
                    }
                }
                if writing_on && haiku_down.is_none() {
                    for (i, entry) in library.iter().enumerate() {
                        let book = &entry.book;
                        let writing = |what: String| Phase::Writing { title: book.title.clone(), book: i + 1, books, what };
                        let r = bl_entities::writing::techniques_for_book(&mut store, &claude, &book.id, &book.file_path, now_ms, |c, of| {
                            set(writing(format!("técnicas, cap. {c}/{of}")));
                            st2.lock().unwrap().finished += 1;
                        })
                        .and_then(|_| {
                            set(writing("descripciones".into()));
                            bl_entities::writing::describe_book(&store, &claude, &book.id, &book.file_path, &mut tried, now_ms)
                        });
                        match r {
                            Ok(_) => st2.lock().unwrap().finished += 1,
                            // Claude unreachable: every book would fail the same way.
                            Err(bl_entities::Error::Ai(e)) => {
                                haiku_down = Some(e.to_string());
                                break;
                            }
                            Err(e) => eprintln!("entities: «{}»: {e}", book.title),
                        }
                    }
                }
                set(match &haiku_down {
                    Some(e) => Phase::Failed(format!("Haiku: {e}")),
                    None => Phase::Done,
                });
                wake.wait(std::time::Duration::from_secs(60));
            }
        });
        EntityJobs { status, wake: ring }
    }

    /// Starts the next round now (a kind was added or removed).
    pub fn wake(&self) {
        self.wake.ring();
    }

    pub fn snapshot(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}
