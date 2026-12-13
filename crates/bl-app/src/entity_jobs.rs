//! Entities in the background: one worker thread with
//! its own library connection. It downloads the model the first time, then
//! walks the library and runs the model on every chapter not yet done, one
//! book at a time. The reader chose this to run on its own, unlike study
//! jobs; `BL_NO_ENTITIES=1` turns it off.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bl_entities::{LABELS, detect::Detector, model};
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
}

impl EntityJobs {
    /// No database file (tests in memory), or turned off: nothing runs.
    pub fn disabled() -> Self {
        EntityJobs { status: Arc::default() }
    }

    /// `db` is the library; the model goes in the folder beside it.
    pub fn start(db: PathBuf) -> Self {
        if std::env::var("BL_NO_ENTITIES").is_ok_and(|v| v == "1") {
            return Self::disabled();
        }
        let status: Arc<Mutex<Status>> = Arc::default();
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
            let library = store.library().unwrap_or_default();
            let books = library.len();
            for (i, entry) in library.into_iter().enumerate() {
                let book = entry.book;
                let r = bl_entities::process_book(&mut store, &detector, &book.id, &book.file_path, LABELS, now_ms, |chapter, of| {
                    set(Phase::Working { title: book.title.clone(), book: i + 1, books, chapter, of });
                    st2.lock().unwrap().finished += 1;
                });
                if let Err(e) = r {
                    // One book that fails does not stop the others.
                    eprintln!("entities: «{}»: {e}", book.title);
                }
            }
            set(Phase::Done);
        });
        EntityJobs { status }
    }

    pub fn snapshot(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}
