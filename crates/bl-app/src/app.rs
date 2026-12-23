//! The window's root: the library, or a book being read. Esc goes back.

use std::{cell::RefCell, path::Path, rc::Rc, sync::Arc};

use bl_epub::css::ReaderVars;
use bl_store::Store;
use bl_voice::{AudioCache, SynthQueue, Warmer, fish::FishClient, keychain};
use gpui::{Context, Entity, Subscription, Task, Window, div, prelude::*};

use crate::{
    book::OpenBook as Book,
    chapter_map::{ChapterMap, MapClosed, OpenChapter},
    library::{Library, OpenBook, OpenMap, OpenSettings, OpenStats, OpenStudy},
    settings_view::{OpenThemeEditor, SettingsClosed, SettingsView},
    theme_editor::{EditorClosed, ThemeEditor},
    stats_view::{StatsClosed, StatsView},
    read_aloud::{ReadAloud, VoiceSettings},
    reader::{CloseBook, Reader},
    study_jobs::StudyJobs,
    session_end::{SessionReport, SessionSummary, StudySession, SummaryClosed},
    study_view::{Scope, StudyClosed, StudyView},
};

enum Screen {
    Library,
    Reader(Entity<Reader>),
    Stats(Entity<StatsView>),
    Study(Entity<StudyView>),
    Map(Entity<ChapterMap>),
    Settings(Entity<SettingsView>),
    ThemeEditor(Entity<ThemeEditor>),
    Summary(Entity<SessionSummary>),
}

pub struct Root {
    store: Rc<RefCell<Store>>,
    /// One synthesis queue for the whole app (four requests at a time, as v1).
    voices: Voices,
    /// Characters per book, computed once per run (for "how much is read").
    book_chars: std::collections::HashMap<String, i64>,
    library: Entity<Library>,
    screen: Screen,
    /// Study generation in the background, for the whole app.
    study: StudyJobs,
    _subscriptions: Vec<Subscription>,
    /// Looks at the themes folder every second, so a theme file saved in an
    /// editor shows at once.
    _theme_watch: Option<Task<()>>,
}

/// The reader's type as the reader set it in v1 (its keys, as imported), if
/// it set any: the built-in themes take it, so importing changes nothing.
pub fn stored_reader_vars(store: &Store) -> Option<ReaderVars> {
    let mut v = ReaderVars::default();
    let mut any = false;
    let num = |k: &str| store.setting(k).ok().flatten().and_then(|s| s.trim_matches('"').parse::<f32>().ok());
    if let Some(size) = num("fontSize") {
        v.font_size = size;
        any = true;
    }
    if let Some(lh) = num("lineHeight") {
        v.line_height = lh;
        any = true;
    }
    if let Some(family) = store
        .setting("fontFamily")
        .ok()
        .flatten()
        .and_then(|s| s.strip_prefix('"')?.strip_suffix('"').map(String::from))
    {
        v.font_family = family;
        any = true;
    }
    any.then_some(v)
}

/// The voice settings from the store (v1's keys, as imported).
pub fn voice_settings(store: &Store) -> Option<VoiceSettings> {
    let text = |k: &str| {
        store
            .setting(k)
            .ok()
            .flatten()
            .map(|s| s.trim_matches('"').to_string())
    };
    Some(VoiceSettings {
        model: text("fishTtsModel").unwrap_or_else(|| "s2.1-pro-free".into()),
        voice_es: text("fishVoiceEs")?,
        voice_en: text("fishVoiceEn")?,
        rate: crate::prefs::tts_rate(store),
        transcript_open: text("transcriptOpen").is_some_and(|v| v == "true"),
    })
}

/// Threads preparing audio ahead: enough for Fish's larger plans; the gate in
/// `bl_voice::fish` keeps them within the account's.
const WARM_WORKERS: usize = 16;

/// The playing voice's queue and the preparer that fills the disk ahead of it.
#[derive(Clone)]
pub struct Voices {
    pub queue: Arc<SynthQueue>,
    pub warmer: Arc<Warmer>,
}

/// The queue: the app's audio cache (with the original app's as a read-only
/// fallback, under `legacy-import`), Fish when a key is in the Keychain; and
/// the preparer, on the same cache and key.
pub fn synth_queue(data_dir: &Path) -> Voices {
    let mut older = Vec::new();
    if let Some(v1) = crate::legacy::v1_dir() {
        older.push(v1.join("tts"));
    }
    let cache = AudioCache::new(data_dir.join("tts"), older);
    // The Keychain's own key, else the one v1 uses (read from v1's library).
    // The key can change from Settings: the clients read it per sentence.
    bl_voice::fish::set_key(keychain::fish_key().or_else(crate::legacy::v1_fish_key));
    let fish = FishClient::shared().ok();
    let queue = Arc::new(SynthQueue::new(cache.clone(), fish.clone(), 4));
    // The gate in bl_voice::fish keeps Fish within the plan; workers past it wait.
    let warmer = Arc::new(Warmer::new(cache, fish, Some(queue.clone()), WARM_WORKERS));
    Voices { queue, warmer }
}

impl Root {
    pub fn new(
        store: Rc<RefCell<Store>>,
        voices: Voices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let themes_dir = store.borrow().path().and_then(|db| db.parent().map(|d| d.join("themes")));
        crate::theme::init(themes_dir.clone(), &store.borrow(), cx);
        let theme_watch = themes_dir.map(|_| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| crate::theme::reload_if_changed(cx)).is_err() {
                        break;
                    }
                }
            })
        });
        let library = cx.new(|cx| Library::new(store.clone(), window, cx));
        let sub = cx.subscribe_in(&library, window, |this, _, event: &OpenBook, window, cx| {
            this.open(&event.0, window, cx);
        });
        let read_sub = cx.subscribe_in(&library, window, |this, _, e: &crate::library::OpenAndRead, window, cx| {
            this.open(&e.0.clone(), window, cx);
            if let Screen::Reader(r) = &this.screen {
                r.update(cx, |r, cx| r.start_voice(window, cx));
            }
        });
        let stats_sub = cx.subscribe_in(&library, window, |this, _, _: &OpenStats, window, cx| {
            this.show_stats(window, cx);
        });
        let study_sub = cx.subscribe_in(&library, window, |this, _, _: &OpenStudy, window, cx| {
            this.show_study(window, cx);
        });
        let map_sub = cx.subscribe_in(&library, window, |this, _, e: &OpenMap, window, cx| {
            this.show_map(e.0.clone(), window, cx);
        });
        let settings_sub = cx.subscribe_in(&library, window, |this, _, _: &OpenSettings, window, cx| {
            this.show_settings(window, cx);
        });
        let hit_sub = cx.subscribe_in(&library, window, |this, _, e: &crate::library::OpenHit, window, cx| {
            this.open(&e.book_id, window, cx);
            if let Screen::Reader(r) = &this.screen {
                r.update(cx, |r, cx| r.go_to_match(e.chapter, e.anchor.clone(), e.range.clone(), window, cx));
            }
        });
        let study = {
            let st = store.borrow();
            let model = st.setting("anthropicModel").ok().flatten().map(|m| m.trim_matches('"').to_string());
            match st.path() {
                Some(db) => StudyJobs::start(db, model),
                None => StudyJobs::disabled(),
            }
        };
        let mut root = Root {
            study,
            store,
            voices,
            book_chars: Default::default(),
            library,
            screen: Screen::Library,
            _subscriptions: vec![sub, stats_sub, study_sub, map_sub, settings_sub, read_sub, hit_sub],
            _theme_watch: theme_watch,
        };
        // Development: BL_SCREEN=stats opens the statistics screen.
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "stats") {
            root.show_stats(window, cx);
        }
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "study") {
            root.show_study(window, cx);
        }
        // Development: BL_SCREEN=toc opens the most recent book with its
        // contents panel showing.
        // BL_SCREEN=prepare opens it, starts preparing the book's audio and
        // shows the contents.
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "prepare") {
            let first = root.store.borrow().library().ok().and_then(|l| l.first().map(|e| e.book.id.clone()));
            if let Some(id) = first {
                root.open(&id, window, cx);
                if let Screen::Reader(r) = &root.screen {
                    r.update(cx, |r, cx| {
                        r.prepare_book(&crate::reader::PrepareBook, window, cx);
                        r.toggle_toc(&crate::reader::ToggleToc, window, cx);
                    });
                }
            }
        }
        // BL_SCREEN=settings shows the settings.
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "settings") {
            root.library.update(cx, |_, cx| cx.emit(OpenSettings));
        }
        // BL_SCREEN=map shows the most recent book's chapter map.
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "map") {
            let first = root.store.borrow().library().ok().and_then(|l| l.first().map(|e| e.book.id.clone()));
            if let Some(id) = first {
                root.show_map(id, window, cx);
            }
        }
        // BL_SCREEN=moment opens it reading, with the end-of-stretch card.
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "moment") {
            let first = root.store.borrow().library().ok().and_then(|l| l.first().map(|e| e.book.id.clone()));
            if let Some(id) = first {
                root.open(&id, window, cx);
                if let Screen::Reader(r) = &root.screen {
                    r.update(cx, |r, cx| r.dev_moment(window, cx));
                }
            }
        }
        // BL_SCREEN=recap shows the weekly recap.
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "recap") {
            root.library.update(cx, |l, cx| l.show_recap(&crate::library::ShowRecap, window, cx));
        }
        // BL_SCREEN=closing shows the summary for the most recent book.
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "closing") {
            let first = root.store.borrow().library().ok().and_then(|l| l.first().map(|e| e.book.id.clone()));
            if let Some(id) = first {
                root.library.update(cx, |l, cx| l.show_closing(&id, window, cx));
            }
        }
        // BL_SCREEN=marks opens it with its highlights listed.
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "marks") {
            let first = root.store.borrow().library().ok().and_then(|l| l.first().map(|e| e.book.id.clone()));
            if let Some(id) = first {
                root.open(&id, window, cx);
                if let Screen::Reader(r) = &root.screen {
                    r.update(cx, |r, cx| r.toggle_highlight_list(&crate::reader::ToggleHighlightList, window, cx));
                }
            }
        }
        // BL_SCREEN=end opens it and turns past its last page.
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "end") {
            let first = root.store.borrow().library().ok().and_then(|l| l.first().map(|e| e.book.id.clone()));
            if let Some(id) = first {
                root.open(&id, window, cx);
                if let Screen::Reader(r) = &root.screen {
                    r.update(cx, |r, cx| {
                        r.go_to_end(window);
                        window.dispatch_action(Box::new(crate::reader::NextPage), cx);
                    });
                }
            }
        }
        if std::env::var("BL_SCREEN").is_ok_and(|v| v == "toc") {
            let first = root.store.borrow().library().ok().and_then(|l| l.first().map(|e| e.book.id.clone()));
            if let Some(id) = first {
                root.open(&id, window, cx);
                if let Screen::Reader(r) = &root.screen {
                    r.update(cx, |r, cx| r.toggle_toc(&crate::reader::ToggleToc, window, cx));
                }
            }
        }
        // Development: BL_AUTOPLAY opens the most recent book and reads aloud.
        if std::env::var_os("BL_AUTOPLAY").is_some() {
            let first = root.store.borrow().library().ok().and_then(|l| l.first().map(|e| e.book.id.clone()));
            if let Some(id) = first {
                root.open(&id, window, cx);
                let transcript = std::env::var("BL_AUTOPLAY").is_ok_and(|v| v == "transcript");
                if let Screen::Reader(r) = &root.screen {
                    r.update(cx, |r, cx| {
                        if transcript {
                            r.show_transcript();
                        }
                        r.start_voice(window, cx)
                    });
                }
            }
        }
        root
    }

    fn open(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_at(id, None, window, cx);
    }

    /// Opens a book where it was left, or at the start of `chapter`.
    fn open_at(&mut self, id: &str, chapter: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.borrow();
        let Ok(Some(book)) = store.book(id) else { return };
        let progress = store.progress(id).ok().flatten();
        let vars = crate::theme::reader_vars();
        let settings = voice_settings(&store);
        drop(store);
        let Ok(open) = Book::open(&book.file_path, vars) else {
            eprintln!("cannot open {}", book.file_path);
            return;
        };
        let (chapter, anchor) = match chapter {
            Some(c) => (c, None),
            None => progress.map(|p| (p.chapter_index.max(0) as usize, p.block_id)).unwrap_or((0, None)),
        };
        let store = self.store.clone();
        let id = id.to_string();
        let lang = book.language.clone().unwrap_or_default();
        let volume = crate::prefs::tts_volume(&self.store.borrow());
        let voice = settings.and_then(|s| {
            let player = bl_voice::Player::new().ok()?;
            let mut r = ReadAloud::new(self.voices.queue.clone(), player, s.clone(), lang);
            r.set_volume(volume);
            // Development: BL_VOLUME=0 reads silently (for screenshots and checks).
            if let Some(v) = std::env::var("BL_VOLUME").ok().and_then(|v| v.parse().ok()) {
                r.set_volume(v);
            }
            Some((r, s))
        });
        let jobs = self.study.clone();
        let warmer = self.voices.warmer.clone();
        let reader = cx.new(|cx| {
            let mut r = Reader::new(open, id, Some(store), chapter, anchor, voice, window, cx);
            r.set_study(jobs);
            r.set_warmer(warmer);
            r
        });
        let sub = cx.subscribe_in(&reader, window, |this, reader, _: &CloseBook, window, cx| {
            let id = reader.read(cx).book_id().to_string();
            this.show_library(window, cx);
            this.library.update(cx, |l, cx| l.show_closing(&id, window, cx));
        });
        self._subscriptions.push(sub);
        let sub = cx.subscribe_in(&reader, window, |this, _, _: &crate::reader::StudyFromBook, window, cx| {
            this.show_study(window, cx);
        });
        self._subscriptions.push(sub);
        let sub = cx.subscribe_in(&reader, window, |this, _, e: &crate::reader::SessionEnded, window, cx| {
            this.show_session_summary(e.0.clone(), window, cx);
        });
        self._subscriptions.push(sub);
        self.screen = Screen::Reader(reader);
        cx.notify();
    }

    fn show_stats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let mut cache = std::mem::take(&mut self.book_chars);
        let view = cx.new(|cx| StatsView::new(store, &mut cache, window, cx));
        self.book_chars = cache;
        let sub = cx.subscribe_in(&view, window, |this, _, _: &StatsClosed, window, cx| {
            this.show_library(window, cx);
        });
        self._subscriptions.push(sub);
        self.screen = Screen::Stats(view);
        cx.notify();
    }

    fn show_study(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_study_of(None, window, cx);
    }

    /// The study screen; with `scope`, only that reading session's ideas.
    fn show_study_of(&mut self, scope: Option<Scope>, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let jobs = self.study.clone();
        let view = cx.new(|cx| {
            let mut v = StudyView::scoped(store, jobs, scope, window, cx);
            v.dev_show(window, cx);
            v
        });
        let sub = cx.subscribe_in(&view, window, |this, _, _: &StudyClosed, window, cx| {
            this.show_library(window, cx);
        });
        self._subscriptions.push(sub);
        self.screen = Screen::Study(view);
        cx.notify();
    }

    /// The end of a reading session: its summary (Claude's, written in the
    /// background), then its exercises or the library.
    fn show_session_summary(&mut self, report: SessionReport, window: &mut Window, cx: &mut Context<Self>) {
        let written = (!report.heard_text.trim().is_empty()).then(|| {
            let model = self.store.borrow().setting("anthropicModel").ok().flatten().map(|m| m.trim_matches('"').to_string());
            crate::session_end::summarize_in_background(model, report.heard_text.clone(), report.language.clone())
        });
        let store = self.store.clone();
        let book_id = report.book_id.clone();
        let view = cx.new(|cx| SessionSummary::new(store, report, written, window, cx));
        let sub = cx.subscribe_in(&view, window, move |this, _, _: &SummaryClosed, window, cx| {
            this.show_library(window, cx);
            this.library.update(cx, |l, cx| l.show_closing(&book_id, window, cx));
        });
        self._subscriptions.push(sub);
        let sub = cx.subscribe_in(&view, window, |this, _, e: &StudySession, window, cx| {
            this.show_study_of(Some(e.0.clone()), window, cx);
        });
        self._subscriptions.push(sub);
        self.screen = Screen::Summary(view);
        cx.notify();
    }

    fn show_map(&mut self, book_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let view = cx.new(|cx| ChapterMap::new(store, book_id, window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, _: &MapClosed, window, cx| {
            this.show_library(window, cx);
        });
        self._subscriptions.push(sub);
        let sub = cx.subscribe_in(&view, window, |this, _, e: &OpenChapter, window, cx| {
            this.open_at(&e.0.clone(), Some(e.1), window, cx);
        });
        self._subscriptions.push(sub);
        self.screen = Screen::Map(view);
        cx.notify();
    }

    fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let view = cx.new(|cx| SettingsView::new(store, window, cx));
        let closed = cx.subscribe_in(&view, window, |this, _, _: &SettingsClosed, window, cx| {
            this.show_library(window, cx);
        });
        let edit = cx.subscribe_in(&view, window, |this, _, _: &OpenThemeEditor, window, cx| {
            this.show_theme_editor(window, cx);
        });
        self._subscriptions.extend([closed, edit]);
        self.screen = Screen::Settings(view);
        cx.notify();
    }

    fn show_theme_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let view = cx.new(|cx| ThemeEditor::new(store, window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, _: &EditorClosed, window, cx| {
            this.show_settings(window, cx);
        });
        self._subscriptions.push(sub);
        self.screen = Screen::ThemeEditor(view);
        cx.notify();
    }

    fn show_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Library;
        self.library.update(cx, |lib, cx| {
            lib.refresh();
            lib.focus(window, cx);
        });
        cx.notify();
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let screen = match &self.screen {
            Screen::Library => self.library.clone().into_any_element(),
            Screen::Reader(r) => r.clone().into_any_element(),
            Screen::Stats(v) => v.clone().into_any_element(),
            Screen::Study(v) => v.clone().into_any_element(),
            Screen::Map(v) => v.clone().into_any_element(),
            Screen::Settings(v) => v.clone().into_any_element(),
            Screen::ThemeEditor(v) => v.clone().into_any_element(),
            Screen::Summary(v) => v.clone().into_any_element(),
        };
        // The interface's font, when the theme names one; text inherits it.
        let font = crate::theme::current().ui_font;
        div().size_full().when(!font.is_empty(), |d| d.font_family(font)).child(screen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bl_store::{
        Progress,
        library::{self, Book},
    };
    use gpui::TestAppContext;

    /// One real book from v1's library (skips when there is none).
    fn some_epub() -> Option<String> {
        let dir = crate::legacy::v1_dir()?.join("books");
        let mut books: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
        books.sort();
        books.into_iter().find(|p| p.extension().is_some_and(|e| e == "epub")).map(|p| p.display().to_string())
    }

    fn store_with(epub: &str) -> Rc<RefCell<Store>> {
        let store = Store::open_in_memory().unwrap();
        library::upsert_book(
            store.conn(),
            &Book {
                id: "bk".into(),
                title: "Libro".into(),
                author: None,
                language: Some("es".into()),
                file_path: epub.into(),
                cover_path: None,
                added_at: 1,
                last_opened_at: None,
                spine_count: 10,
            },
        )
        .unwrap();
        store
            .set_progress(
                "bk",
                &Progress { chapter_index: 3, block_id: None, ratio: 0.0, updated_at: 1 },
            )
            .unwrap();
        Rc::new(RefCell::new(store))
    }

    /// Only the exercise plugins `ids` on.
    fn only(store: &Store, ids: &[&str]) {
        for id in crate::plugins::EXERCISES {
            crate::plugins::set(store, id, ids.contains(&id));
        }
    }

    fn only_true_false(store: &Store) {
        only(store, &[crate::plugins::true_false::MANIFEST.id]);
    }

    fn keys(cx: &mut gpui::App) {
        cx.bind_keys(crate::key_bindings());
    }

    #[gpui::test]
    fn study_picks_up_exercises_written_in_the_background(cx: &mut TestAppContext) {
        use bl_store::study::NewConcept;
        let store = Rc::new(RefCell::new(Store::open_in_memory().unwrap()));
        library::upsert_book(
            store.borrow().conn(),
            &Book {
                id: "bk".into(),
                title: "Libro".into(),
                author: None,
                language: Some("es".into()),
                file_path: "/x".into(),
                cover_path: None,
                added_at: 1,
                last_opened_at: None,
                spine_count: 1,
            },
        )
        .unwrap();
        // A concept like v1's: due, with nothing to ask yet.
        let bare = NewConcept {
            anchor_id: "b0001".into(),
            claim: "Idea.".into(),
            context: None,
            topic: "tema".into(),
            source_quote: "q".into(),
            importance: 2,
            false_statement: None,
            question: None,
            why: None,
            suspended: None,
        };
        let id = store.borrow_mut().store_unit("bk", 0, "", &[bare], 1, 0).unwrap().remove(0);
        only_true_false(&store.borrow());
        cx.update(keys);
        let jobs = crate::study_jobs::StudyJobs::disabled();
        let (view, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), jobs.clone(), window, cx)
        });
        assert!(view.read_with(cx, |v, _| v.shown_true_now()).is_none());
        // The worker writes its exercises and reports a finished job.
        store.borrow().add_exercise(&id, "tf", "Lo contrario.", 1, 1).unwrap();
        jobs.status.lock().unwrap().finished += 1;
        cx.executor().advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.shown_true_now()).is_some(), "the new exercise is asked");
    }

    #[gpui::test]
    fn a_session_asks_its_own_ideas_due_or_not_and_nothing_else(cx: &mut TestAppContext) {
        use bl_store::study::NewConcept;
        let store = Rc::new(RefCell::new(Store::open_in_memory().unwrap()));
        library::upsert_book(
            store.borrow().conn(),
            &Book {
                id: "bk".into(),
                title: "Libro".into(),
                author: None,
                language: Some("es".into()),
                file_path: "/x".into(),
                cover_path: None,
                added_at: 1,
                last_opened_at: None,
                spine_count: 3,
            },
        )
        .unwrap();
        let concept = |claim: &str| NewConcept {
            anchor_id: "b0001".into(),
            claim: claim.into(),
            context: None,
            topic: "tema".into(),
            source_quote: "q".into(),
            importance: 2,
            false_statement: Some(format!("Lo contrario de {claim}")),
            question: None,
            why: None,
            suspended: None,
        };
        let mut st = store.borrow_mut();
        st.store_unit("bk", 1, "b0000", &[concept("Sesión uno."), concept("Sesión dos.")], 1, 0).unwrap();
        st.store_unit("bk", 1, "b0040", &[concept("Otro tramo.")], 1, 0).unwrap();
        // The session's ideas are reviews not due for a week; the other
        // stretch's is a review due now, which the plain screen would ask.
        let week = crate::measure::now_ms() + 7 * 86_400_000;
        st.conn().execute("UPDATE concepts SET state = 'review', due_at = ?1 WHERE unit_key = 'b0000'", [week]).unwrap();
        st.conn().execute("UPDATE concepts SET state = 'review', due_at = 0 WHERE unit_key = 'b0040'", []).unwrap();
        only_true_false(&st);
        drop(st);
        cx.update(keys);
        let scope = Scope { book_id: "bk".into(), units: vec![(1, "b0000".into())] };
        let (view, cx) = cx.add_window_view(|window, cx| {
            StudyView::scoped(store.clone(), StudyJobs::disabled(), Some(scope), window, cx)
        });
        let mut asked = Vec::new();
        for _ in 0..2 {
            asked.push(view.read_with(cx, |v, _| v.claim_now()).expect("a session idea is asked"));
            let shown_true = view.read_with(cx, |v, _| v.shown_true_now()).expect("true or false");
            cx.simulate_keystrokes(if shown_true { "v enter" } else { "f enter" });
        }
        asked.sort();
        assert_eq!(asked, ["Sesión dos.", "Sesión uno."]);
        assert_eq!(view.read_with(cx, |v, _| v.claim_now()), None, "the other stretch's idea is not asked");
        assert_eq!(store.borrow().answered_since(0).unwrap(), (2, 2));
    }

    #[gpui::test]
    fn a_session_keeps_what_the_voice_read_in_book_order(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-session-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        // Two paragraphs of chapter 3 with text, heard out of order and one twice.
        let book = crate::book::OpenBook::open(&epub, Default::default()).unwrap();
        let chapter = book.epub.chapter(3).unwrap();
        let said: Vec<(String, String)> = bl_epub::blocks(&chapter.body)
            .into_iter()
            .filter(|b| !b.text.trim().is_empty())
            .take(2)
            .map(|b| (b.anchor_id, b.text.trim().to_string()))
            .collect();
        let [(a1, t1), (a2, t2)] = &said[..] else { panic!("chapter 3 has two paragraphs") };
        reader.update(cx, |r, _| {
            r.note_session(3, Some(a2), None);
            r.note_session(3, Some(a1), None);
            r.note_session(3, Some(a2), None);
        });
        assert_eq!(
            reader.read_with(cx, |r, _| r.heard_text_now()),
            format!("{t1}\n\n{t2}"),
            "in book order, each paragraph once"
        );
    }

    #[gpui::test]
    fn e_shows_the_sessions_summary_and_esc_goes_to_the_library(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-session-e-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        // Nothing heard: no summary is asked for (no call in tests).
        reader.update(cx, |r, _| r.note_session(3, None, Some(("b0000", "Tramo"))));
        cx.simulate_keystrokes("e");
        let summary = root.read_with(cx, |r, _| match &r.screen {
            Screen::Summary(v) => v.clone(),
            Screen::Reader(_) => panic!("e shows the session's summary: still in the reader"),
            Screen::Library => panic!("e shows the session's summary: in the library"),
            _ => panic!("e shows the session's summary: another screen"),
        });
        summary.read_with(cx, |v, _| {
            assert_eq!(v.report().book_id, "bk");
            assert_eq!(v.report().stretches, [(3, "b0000".to_string(), "Tramo".to_string())]);
            assert!(v.report().heard_text.is_empty());
            assert_eq!(v.points_shown(), None);
        });
        cx.simulate_keystrokes("escape");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Library), "Esc goes to the library"));
    }

    #[gpui::test]
    fn shift_e_draws_the_books_entities_and_takes_them_away(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        let mention = |block: &str| bl_store::entities::Mention {
            chapter_index: 0,
            block_id: block.into(),
            start: 0,
            end: 1,
            text: "Ninon".into(),
            label: "person".into(),
            probability: 0.9,
        };
        let labels = bl_entities::labels_signature(bl_entities::LABELS);
        store
            .borrow_mut()
            .store_chapter_mentions("bk", 0, &[mention("b0000"), mention("b0001"), mention("b0002")], bl_entities::model::MODEL_ID, &labels, 1)
            .unwrap();
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-entities-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        assert_eq!(reader.read_with(cx, |r, _| r.entities_shown()), None, "off by default");
        cx.simulate_keystrokes("shift-e");
        assert_eq!(reader.read_with(cx, |r, _| r.entities_shown()), Some((vec![1, 0, 0, 0, 0], 0)));
        cx.simulate_keystrokes("shift-e");
        assert_eq!(reader.read_with(cx, |r, _| r.entities_shown()), None, "⇧E again puts them away");
    }

    #[gpui::test]
    fn the_entities_panel_lists_jumps_and_corrects(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        let mention = |block: &str, text: &str, label: &str, p: f64| bl_store::entities::Mention {
            chapter_index: 0,
            block_id: block.into(),
            start: 0,
            end: 1,
            text: text.into(),
            label: label.into(),
            probability: p,
        };
        let mut ms = Vec::new();
        for b in ["b0000", "b0001", "b0002"] {
            ms.push(mention(b, "Ninon", "person", 0.9));
            ms.push(mention(b, "aura", "concept", 0.3));
        }
        let labels = bl_entities::labels_signature(bl_entities::LABELS);
        store.borrow_mut().store_chapter_mentions("bk", 0, &ms, bl_entities::model::MODEL_ID, &labels, 1).unwrap();
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-entity-panel-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        let rows = |cx: &mut gpui::VisualTestContext| {
            reader.read_with(cx, |r, _| {
                r.entity_rows().into_iter().map(|(n, s)| format!("{n}:{s}")).collect::<Vec<_>>()
            })
        };
        cx.simulate_keystrokes("shift-l");
        assert_eq!(rows(cx), ["Ninon:person", "aura:below"], "the hidden one is listed, under the threshold");
        assert!(reader.read_with(cx, |r, _| r.entities_shown().is_some()), "the panel draws them too");

        cx.simulate_keystrokes("backspace");
        assert_eq!(rows(cx), ["aura:below", "Ninon:removed"]);
        assert_eq!(reader.read_with(cx, |r, _| r.entities_shown()), Some((vec![0, 0, 0, 0, 0], 2)));
        // Still selected after moving: t gives it a type, which shows it again.
        cx.simulate_keystrokes("t");
        assert_eq!(rows(cx), ["Ninon:place", "aura:below"]);
        assert_eq!(
            store.borrow().entity_overrides("bk").unwrap()["person:ninon"],
            bl_store::entities::EntityOverride::Label("place".into())
        );
        cx.simulate_keystrokes("down t");
        assert_eq!(rows(cx), ["Ninon:place", "aura:work"], "a new type beats the threshold");

        cx.simulate_keystrokes("enter");
        assert_eq!(reader.read_with(cx, |r, _| r.position().0), 0, "Enter goes to its mention");
        cx.simulate_keystrokes("escape");
        assert!(reader.read_with(cx, |r, _| r.entity_rows().len() == 2 && r.entities_shown().is_some()), "Esc closes the panel; the entities stay drawn");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Reader(_))));
    }

    #[gpui::test]
    fn the_panel_changes_a_kinds_rules_and_takes_a_description_and_the_page_shows_it(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        let mention = |block: &str, text: &str, label: &str, p: f64| bl_store::entities::Mention {
            chapter_index: 0,
            block_id: block.into(),
            start: 0,
            end: 1,
            text: text.into(),
            label: label.into(),
            probability: p,
        };
        let ms: Vec<_> = ["b0000", "b0001", "b0002"].iter().map(|b| mention(b, "aura", "concept", 0.52)).collect();
        let labels = bl_entities::labels_signature(bl_entities::LABELS);
        store.borrow_mut().store_chapter_mentions("bk", 0, &ms, bl_entities::model::MODEL_ID, &labels, 1).unwrap();
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-entity-rules-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        let rows = |cx: &mut gpui::VisualTestContext| {
            reader.read_with(cx, |r, _| r.entity_rows().into_iter().map(|(n, s)| format!("{n}:{s}")).collect::<Vec<_>>())
        };
        cx.simulate_keystrokes("shift-l");
        assert_eq!(rows(cx), ["aura:below"], "0.52 is under the concepts' 0.55");
        cx.simulate_keystrokes("-");
        assert_eq!(rows(cx), ["aura:concept"], "a lower threshold shows it");
        assert_eq!(store.borrow().entity_kind_settings().unwrap()["concept"].threshold, Some(0.5));
        cx.simulate_keystrokes("-");
        assert_eq!(store.borrow().entity_kind_settings().unwrap()["concept"].threshold, Some(0.5), "never under the model's floor");
        cx.simulate_keystrokes("]");
        assert_eq!(rows(cx), ["aura:below"], "three mentions are not enough for a minimum of four");
        cx.simulate_keystrokes("[");
        assert_eq!(rows(cx), ["aura:concept"]);

        cx.simulate_keystrokes("e");
        cx.simulate_input("Un halo.");
        cx.simulate_keystrokes("enter");
        assert_eq!(store.borrow().entity_descriptions("bk").unwrap()["concept:aura"], "Un halo.");
        cx.simulate_keystrokes("e");
        assert_eq!(reader.read_with(cx, |r, cx| r.description_text(cx)), "Un halo.", "e starts from what is there");
        cx.simulate_keystrokes("escape");
        assert_eq!(rows(cx), ["aura:concept"], "Esc leaves the box, not the panel");

        cx.simulate_keystrokes("escape");
        let named = reader.update_in(cx, |r, window, cx| r.hover_first_mention(window, cx));
        assert_eq!(named.as_deref(), Some("aura"), "the pointer on a mention shows its tooltip");
    }

    #[gpui::test]
    fn esc_asks_between_ending_the_session_and_the_library(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-leaving-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        let reader = |cx: &mut gpui::VisualTestContext| {
            root.read_with(cx, |r, _| match &r.screen {
                Screen::Reader(r) => r.clone(),
                _ => panic!("the book should be open"),
            })
        };
        cx.simulate_keystrokes("enter b s");
        assert!(!reader(cx).read_with(cx, |r, _| r.leaving_shown()), "b and s do nothing while reading");
        cx.simulate_keystrokes("escape");
        assert!(reader(cx).read_with(cx, |r, _| r.leaving_shown()), "Esc shows the choice");
        cx.simulate_keystrokes("s");
        assert!(!reader(cx).read_with(cx, |r, _| r.leaving_shown()), "s goes back to the book");
        cx.simulate_keystrokes("escape b");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Library), "b: the library"));
        cx.simulate_keystrokes("enter escape enter");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Summary(_)), "Enter: the session's summary"));
    }

    #[gpui::test]
    fn study_answers_true_false_by_key_and_typing_is_never_a_key(cx: &mut TestAppContext) {
        use bl_store::study::NewConcept;
        let store = Rc::new(RefCell::new(Store::open_in_memory().unwrap()));
        library::upsert_book(
            store.borrow().conn(),
            &Book {
                id: "bk".into(),
                title: "Libro".into(),
                author: None,
                language: Some("es".into()),
                file_path: "/x".into(),
                cover_path: None,
                added_at: 1,
                last_opened_at: None,
                spine_count: 1,
            },
        )
        .unwrap();
        let concept = |claim: &str| NewConcept {
            anchor_id: "b0001".into(),
            claim: claim.into(),
            context: Some("un ejemplo".into()),
            topic: "tema".into(),
            source_quote: "q".into(),
            importance: 2,
            false_statement: Some(format!("Lo contrario de {claim}")),
            question: Some("¿Qué pasa?".into()),
            why: None,
            suspended: None,
        };
        store.borrow_mut().store_unit("bk", 0, "", &[concept("Idea uno."), concept("Idea dos.")], 1, 0).unwrap();
        // The second concept is at the upper rung.
        let second = store.borrow().due_concepts(i64::MAX, 10, 20).unwrap()[1].id.clone();
        store.borrow().conn().execute("UPDATE concepts SET tier = 'recall' WHERE id = ?1", [&second]).unwrap();
        only_true_false(&store.borrow());
        cx.update(keys);
        let (view, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        // First turn: true/false. Answer both ways is a coin; take the right one.
        let shown_true = view.read_with(cx, |v, _| v.shown_true_now()).expect("a true/false turn");
        cx.simulate_keystrokes(if shown_true { "v" } else { "f" });
        assert_eq!(store.borrow().answered_since(0).unwrap(), (1, 1));
        assert!(store.borrow().total_xp().unwrap() > 0);
        cx.simulate_keystrokes("enter");
        // Second turn: true/false too, though the concept is at the upper
        // rung and has a question (free writing was dropped).
        assert!(view.read_with(cx, |v, _| v.shown_true_now()).is_some(), "asked true or false");
        // «No lo sé» twice: the idea is shown and the miss stored, once.
        cx.simulate_keystrokes("tab tab");
        assert_eq!(store.borrow().answered_since(0).unwrap(), (2, 1));
        cx.simulate_keystrokes("enter");
        assert_eq!(store.borrow().answered_since(0).unwrap(), (2, 1), "stored once, not twice");
    }

    #[gpui::test]
    fn the_contents_panel_jumps_and_keeps_its_keys(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        // A generated index with three entries in chapters 1, 4 and 6.
        let entries: Vec<bl_store::outline::OutlineEntry> = [(1, "Uno"), (4, "Cuatro"), (6, "Seis")]
            .iter()
            .map(|(c, l)| bl_store::outline::OutlineEntry {
                chapter_index: *c,
                anchor_id: "b0000".into(),
                label: (*l).into(),
                depth: 0,
            })
            .collect();
        store.borrow_mut().replace_outline("bk", &entries, 1, 2, "m").unwrap();
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-toc-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter"); // open the book (chapter 4 from progress)
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        cx.simulate_keystrokes("o");
        // Hovering an entry shows its chapter's actions, and the window still
        // draws (showing them by a hover style crashed gpui).
        cx.simulate_mouse_move(gpui::point(gpui::px(120.0), gpui::px(60.0)), None, gpui::Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_move(gpui::point(gpui::px(120.0), gpui::px(62.0)), None, gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(reader.read_with(cx, |r, _| r.toc_hovered().is_some()), "an entry is under the mouse");
        reader.read_with(cx, |r, _| {
            let p = r.toc_state().expect("panel open");
            assert!(p.generated);
            assert_eq!(p.selected, 0, "chapter 4 (index 3) is inside the first entry, Uno (chapter 1)");
        });
        // → inside the panel must not turn the page.
        let page_before = reader.read_with(cx, |r, _| r.position());
        cx.simulate_keystrokes("right");
        assert_eq!(reader.read_with(cx, |r, _| r.position()), page_before);
        cx.simulate_keystrokes("down enter");
        reader.read_with(cx, |r, _| {
            assert!(r.toc_state().is_none(), "Enter closes the panel");
            assert_eq!(r.position().0, 4, "and jumps to Cuatro");
        });
        // In the panel, `s` sets the selected chapter aside and `l` marks it
        // read (and `l` again takes it back).
        cx.simulate_keystrokes("o s l");
        let marks = || {
            let st = store.borrow();
            (st.skipped_chapters("bk").unwrap(), st.chapters_read("bk").unwrap())
        };
        assert_eq!(marks(), ([4].into(), [4].into()));
        cx.simulate_keystrokes("l");
        assert_eq!(marks(), ([4].into(), Default::default()));
        // Turning pages passes over a skipped chapter: from the end of 3, on to 5.
        cx.simulate_keystrokes("escape left");
        assert_eq!(reader.read_with(cx, |r, _| r.position().0), 3);
        cx.simulate_keystrokes("right");
        assert_eq!(reader.read_with(cx, |r, _| r.position().0), 5, "chapter 4 is skipped");
    }

    #[gpui::test]
    fn the_footer_says_the_time_left_once_there_is_a_pace(cx: &mut TestAppContext) {
        // Two chapters of one page and six characters each.
        let dir = std::env::temp_dir().join(format!("bl-app-left-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let epub = dir.join("tiny.epub");
        std::fs::write(&epub, crate::add_book::tests::tiny_epub("Tiny")).unwrap();
        let store = store_with(&epub.display().to_string());
        store
            .borrow()
            .set_progress("bk", &Progress { chapter_index: 0, block_id: None, ratio: 0.0, updated_at: 2 })
            .unwrap();
        cx.update(keys);
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        let shown = |cx: &mut gpui::VisualTestContext| reader.update_in(cx, |r, window, _| r.time_left_shown(window));
        assert_eq!(shown(cx), None, "a new reader has no pace");
        // Three sessions at one character a minute.
        for at in 0..3 {
            let draft = bl_core::session::SessionDraft {
                book_id: "bk".into(),
                chapter_index: 0,
                started_at: at * 100_000,
                ended_at: at * 100_000 + 60_000,
                active_ms: 60_000,
                listened_ms: 60_000,
                seen: vec!["b0001".into()],
                page_turns: 0,
                tz_offset_min: 0,
                finished: false,
            };
            store.borrow_mut().record_session(&draft, &[("b0001".to_string(), 1)].into()).unwrap();
        }
        // The pace is read again when the page turns.
        cx.simulate_keystrokes("right");
        assert_eq!(shown(cx).as_deref(), Some("Quedan 6 min del capítulo · 6 min del libro"));
        cx.simulate_keystrokes("left");
        assert_eq!(shown(cx).as_deref(), Some("Quedan 6 min del capítulo · 12 min del libro"));
    }

    #[gpui::test]
    fn cmd_f_finds_a_phrase_and_enter_opens_its_page(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("bl-app-search-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let epub = dir.join("tiny.epub");
        // A second chapter of several pages, the phrase on its last one.
        let body = format!("{}<p>Era un rocín flaco.</p>", "<p>Relleno de la página.</p>".repeat(200));
        std::fs::write(&epub, crate::add_book::tests::tiny_epub_with("Tiny", &body)).unwrap();
        let store = store_with(&epub.display().to_string());
        store
            .borrow()
            .set_progress("bk", &Progress { chapter_index: 0, block_id: None, ratio: 0.0, updated_at: 2 })
            .unwrap();
        cx.update(keys);
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        cx.simulate_keystrokes("secondary-f");
        cx.simulate_input("ROCIN FLACO");
        assert_eq!(reader.read_with(cx, |r, _| r.search_state()), Some((1, 0)));
        cx.simulate_keystrokes("enter");
        assert_eq!(reader.read_with(cx, |r, _| r.search_state()), None, "the panel closes");
        let (chapter, page) = reader.read_with(cx, |r, _| r.position());
        assert_eq!(chapter, 1);
        assert!(page > 0, "not just the chapter's start");
        let shown = reader.update_in(cx, |r, _, _| r.blocks_on_page());
        assert!(shown.contains(&"b0200".to_string()), "{shown:?}");

        // Esc closes it, and typing in it is never a reader key.
        cx.simulate_keystrokes("secondary-f");
        cx.simulate_input("e o t");
        cx.simulate_keystrokes("escape");
        assert_eq!(reader.read_with(cx, |r, _| (r.search_state(), r.position())), (None, (chapter, page)));
    }

    #[gpui::test]
    fn cmd_f_in_the_library_searches_every_book_and_enter_opens_the_hit(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("bl-app-library-search-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Rc::new(RefCell::new(Store::open_in_memory().unwrap()));
        // Neither is indexed yet. The second's phrases are on its second
        // chapter's first and last pages.
        let filler = "<p>Relleno de la página.</p>".repeat(200);
        let long = format!("<p>El rocín de antes.</p>{filler}<p>Era un rocín flaco.</p>");
        for (id, title, body, added_at) in
            [("one", "Uno", "<p>Un rocín.</p>".to_string(), 2), ("two", "Dos", long, 1)]
        {
            let epub = dir.join(format!("{id}.epub"));
            std::fs::write(&epub, crate::add_book::tests::tiny_epub_with(title, &body)).unwrap();
            let book = Book {
                id: id.into(),
                title: title.into(),
                author: Some("A. Writer".into()),
                language: Some("es".into()),
                file_path: epub.display().to_string(),
                cover_path: None,
                added_at,
                last_opened_at: None,
                spine_count: 2,
            };
            library::upsert_book(store.borrow().conn(), &book).unwrap();
        }
        cx.update(keys);
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        let library = root.read_with(cx, |r, _| r.library.clone());
        cx.simulate_keystrokes("secondary-f");
        // Letters that are library keys are only typed.
        cx.simulate_input("ROCIN");
        cx.run_until_parked();
        let state = library.read_with(cx, |l, _| l.search_state());
        assert_eq!(state, Some((vec![("Uno".to_string(), 1), ("Dos".to_string(), 2)], 0)));
        cx.simulate_keystrokes("down down enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        assert_eq!(reader.read_with(cx, |r, _| r.book_id().to_string()), "two");
        let (chapter, page) = reader.read_with(cx, |r, _| r.position());
        assert_eq!(chapter, 1);
        assert!(page > 0, "not just the chapter's start");
        let shown = reader.update_in(cx, |r, _, _| r.blocks_on_page());
        assert!(shown.contains(&"b0201".to_string()), "{shown:?}");

        // Back in the library the panel is gone; ⌘F and Esc both close it.
        cx.simulate_keystrokes("escape b");
        assert_eq!(library.read_with(cx, |l, _| l.search_state()), None);
        for close in ["secondary-f", "escape"] {
            cx.simulate_keystrokes("secondary-f");
            assert!(library.read_with(cx, |l, _| l.search_state()).is_some());
            cx.simulate_keystrokes(close);
            assert_eq!(library.read_with(cx, |l, _| l.search_state()), None, "{close}");
        }
        assert!(root.read_with(cx, |r, _| matches!(r.screen, Screen::Library)));
    }

    #[gpui::test]
    fn past_the_last_page_the_book_asks_and_only_the_reader_marks_it(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-end-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        let finished = || store.borrow().library().unwrap()[0].finished_at.is_some();
        reader.update_in(cx, |r, window, _| r.go_to_end(window));
        cx.simulate_keystrokes("right");
        assert!(reader.read_with(cx, |r, _| r.last_page_shown()), "turning past the end shows the last page");
        assert!(!finished(), "nothing is marked by reaching it");
        cx.simulate_keystrokes("escape");
        assert!(!reader.read_with(cx, |r, _| r.last_page_shown()), "Esc keeps reading");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Reader(_)), "and stays in the book"));
        cx.simulate_keystrokes("right enter");
        assert!(finished(), "Enter marks it finished");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Library), "and goes back to the library"));
    }

    #[gpui::test]
    fn m_opens_the_chapter_map_and_enter_reads_the_chosen_chapter(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-map-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("m");
        let map = root.read_with(cx, |r, _| match &r.screen {
            Screen::Map(m) => m.clone(),
            _ => panic!("m opens the chapter map"),
        });
        cx.run_until_parked();
        assert!(map.read_with(cx, |m, _| m.loaded()), "the chapters are read");
        let start = map.read_with(cx, |m, _| m.selected());
        assert_eq!(start, 3, "it starts on the chapter the reader is in");
        cx.simulate_keystrokes("right enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("Enter opens the book"),
        });
        assert_eq!(reader.read_with(cx, |r, _| r.position().0), 4, "at the chosen chapter");
    }

    #[gpui::test]
    fn a_theme_is_chosen_edited_saved_as_a_copy_undone_and_reloaded(cx: &mut TestAppContext) {
        use crate::theme::{self, Theme};
        let dir = std::env::temp_dir().join(format!("bl-app-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Rc::new(RefCell::new(Store::open(dir.join("library.db")).unwrap()));
        cx.update(keys);
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        assert_eq!(theme::current().id, "dark");
        // Settings → the theme row → the next theme.
        cx.simulate_keystrokes(", down down down down down down down right");
        assert_eq!(theme::current().id, "light");
        assert_eq!(theme::look().page, Theme::light().look.page, "the whole app is drawn with it");
        assert_eq!(theme::chosen_id(&store.borrow()), "light", "and it is kept");

        // The editor: the first value is the background; make it darker.
        cx.simulate_keystrokes("down enter");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::ThemeEditor(_)), "Enter opens the editor"));
        cx.simulate_keystrokes("tab tab shift-left");
        let page = theme::look().page;
        assert_ne!(page, Theme::light().look.page, "shown at once");
        cx.executor().advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        let file = dir.join("themes/light-mio/theme.json");
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(saved["base"], "light", "a built-in is copied, never written");
        assert_eq!(saved["colors"]["page"], theme::color_hex(page));
        assert_eq!(saved["colors"].as_object().unwrap().len(), 1, "only what changed: {saved}");
        assert_eq!(theme::current().id, "light-mio");
        assert_eq!(theme::chosen_id(&store.borrow()), "light-mio");

        // Undo, then the file holds no colour at all.
        cx.simulate_keystrokes("z");
        assert_eq!(theme::look().page, Theme::light().look.page);
        cx.executor().advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert!(saved.get("colors").is_none(), "{saved}");

        // The file edited elsewhere: the app follows within a second.
        std::fs::write(&file, r##"{ "name": "Mío", "base": "light", "colors": { "accent": "#ff0000" } }"##).unwrap();
        cx.executor().advance_clock(std::time::Duration::from_millis(1100));
        cx.run_until_parked();
        assert_eq!(theme::color_hex(theme::look().accent), "#ff0000");
        assert_eq!(theme::current().name, "Mío");

        cx.simulate_keystrokes("escape");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Settings(_)), "Esc goes back to Settings"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn the_reader_lays_out_again_for_a_new_type_and_keeps_its_paragraph(cx: &mut TestAppContext) {
        use crate::theme;
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-relayout-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter right right right");
        cx.run_until_parked();
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("Enter opens the book"),
        });
        let (chapter, page) = reader.read_with(cx, |r, _| r.position());
        let top = reader.read_with(cx, |r, _| r.top_block()).expect("a paragraph on the page");
        assert!(page > 0, "a few pages in");
        let mut bigger = theme::current();
        bigger.look.font_size += 8.0;
        bigger.look.margin_side += 40.0;
        cx.update(|_, cx| theme::activate(bigger, cx));
        cx.run_until_parked();
        let (chapter2, page2) = reader.read_with(cx, |r, _| r.position());
        assert_eq!(chapter2, chapter);
        assert_ne!(page2, page, "bigger type, more pages before it");
        let laid = reader.read_with(cx, |r, _| r.book_font_size());
        assert_eq!(laid, theme::look().font_size, "laid out with the new type");
        let top2 = reader.read_with(cx, |r, _| r.top_block()).unwrap();
        // The paragraph that was on top is on this page (at its top, or
        // continued from the page before).
        let on_page = reader.read_with(cx, |r, _| r.blocks_on_page());
        assert!(top2 == top || on_page.contains(&top), "{top} not on the page ({on_page:?})");
    }

    #[gpui::test]
    fn settings_change_the_goal_with_the_arrows_and_keep_it(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-set-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes(",");
        let view = root.read_with(cx, |r, _| match &r.screen {
            Screen::Settings(v) => v.clone(),
            _ => panic!(", opens the settings"),
        });
        assert_eq!(view.read_with(cx, |v, _| v.shown(0)), "10 min");
        cx.simulate_keystrokes("right right");
        assert_eq!(crate::prefs::daily_goal_ms(&store.borrow()), 20 * 60_000, "saved at once");
        cx.simulate_keystrokes("down left");
        assert_eq!(crate::prefs::new_per_day(&store.borrow()), 15);
        cx.simulate_keystrokes("escape");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Library)));
    }

    #[gpui::test]
    fn a_section_is_marked_and_skipped_on_its_own(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        // Chapter 4 in two sections: from its start, and from its third paragraph.
        let entries: Vec<bl_store::outline::OutlineEntry> = [(4, "b0000", "Cuatro"), (4, "b0002", "Cuatro, segunda parte")]
            .iter()
            .map(|(c, a, l)| bl_store::outline::OutlineEntry {
                chapter_index: *c,
                anchor_id: (*a).into(),
                label: (*l).into(),
                depth: 0,
            })
            .collect();
        store.borrow_mut().replace_outline("bk", &entries, 1, 2, "m").unwrap();
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-sec-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (_root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter o");
        // Down to the second section: skip it and mark it read.
        cx.simulate_keystrokes("down s l");
        let st = store.borrow();
        let skipped = st.units_skipped("bk").unwrap();
        let read = st.units_read("bk").unwrap();
        assert!(skipped.contains(&(4, "b0002".to_string())), "{skipped:?}");
        assert!(!skipped.contains(&(4, String::new())), "not the whole chapter");
        assert!(read.contains(&(4, "b0002".to_string())) && !read.contains(&(4, "b0000".to_string())), "{read:?}");
    }

    #[gpui::test]
    fn the_highlight_list_takes_a_note_and_a_delete(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        store.borrow().toggle_highlight("bk", 3, "b0001", &(0..4), "una frase", 1).unwrap();
        store.borrow().toggle_highlight("bk", 5, "b0002", &(0..4), "otra frase", 1).unwrap();
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-marks-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        cx.simulate_keystrokes("shift-h");
        assert_eq!(reader.read_with(cx, |r, _| r.marks_state()), (Some(2), false));
        // It starts at the first one at or after chapter 4 (index 3): the first.
        cx.simulate_keystrokes("n");
        assert!(reader.read_with(cx, |r, _| r.marks_state().1), "n opens the note");
        cx.simulate_input("me importa");
        cx.simulate_keystrokes("enter");
        let notes: Vec<_> = store.borrow().book_highlights("bk").unwrap().into_iter().map(|h| h.highlight.note).collect();
        assert_eq!(notes, vec![Some("me importa".to_string()), None]);
        cx.simulate_keystrokes("down backspace");
        assert_eq!(reader.read_with(cx, |r, _| r.marks_state()), (Some(1), false), "⌫ takes the second away");
        cx.simulate_keystrokes("escape");
        assert_eq!(reader.read_with(cx, |r, _| r.marks_state().0), None);
    }

    #[gpui::test]
    fn the_back_link_returns_to_the_library_even_after_the_contents(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-back-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter o escape escape b");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Library), "Esc closes the contents, then the book"));
        cx.simulate_keystrokes("enter shift-h escape escape b");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Library), "and the same past the highlights"));
    }

    #[gpui::test]
    fn space_opens_the_book_only_with_quick_start_on(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        crate::plugins::set(&store.borrow(), crate::plugins::quick_start::MANIFEST.id, false);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-quick-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("space");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Library), "off: Space does nothing"));
        crate::plugins::set(&store.borrow(), crate::plugins::quick_start::MANIFEST.id, true);
        cx.simulate_keystrokes("space");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Reader(_)), "on: Space opens the book"));
    }

    #[gpui::test]
    fn find_the_lie_asks_three_statements_and_pays_the_bet(cx: &mut TestAppContext) {
        use bl_store::study::NewConcept;
        let store = Rc::new(RefCell::new(Store::open_in_memory().unwrap()));
        library::upsert_book(
            store.borrow().conn(),
            &Book {
                id: "bk".into(),
                title: "Libro".into(),
                author: None,
                language: Some("es".into()),
                file_path: "/x".into(),
                cover_path: None,
                added_at: 1,
                last_opened_at: None,
                spine_count: 1,
            },
        )
        .unwrap();
        let concept = |claim: &str| NewConcept {
            anchor_id: "b0001".into(),
            claim: claim.into(),
            context: None,
            topic: "tema".into(),
            source_quote: "q".into(),
            importance: 2,
            false_statement: Some(format!("Lo contrario de {claim}")),
            question: None,
            why: None,
            suspended: None,
        };
        let three = [concept("Idea uno."), concept("Idea dos."), concept("Idea tres.")];
        store.borrow_mut().store_unit("bk", 0, "", &three, 1, 0).unwrap();
        only(&store.borrow(), &[crate::plugins::find_the_lie::MANIFEST.id]);
        cx.update(keys);
        let (view, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        let lie = view.read_with(cx, |v, _| v.lie_now()).expect("a find-the-lie turn: the chapter has three ideas");
        // Bet «sure» (↑ ↑) and pick the lie: +3, stored as right.
        cx.simulate_keystrokes("up up");
        cx.simulate_keystrokes(&format!("{}", lie + 1));
        assert_eq!(view.read_with(cx, |v, _| v.bet_points()), 3);
        assert_eq!(store.borrow().answered_since(0).unwrap(), (1, 1));
        // Next turn: bet «sure» again and pick a true statement: −6.
        cx.simulate_keystrokes("enter");
        let lie = view.read_with(cx, |v, _| v.lie_now()).expect("another");
        cx.simulate_keystrokes("up up");
        cx.simulate_keystrokes(&format!("{}", (lie + 1) % 3 + 1));
        assert_eq!(view.read_with(cx, |v, _| v.bet_points()), -3);
        assert_eq!(store.borrow().answered_since(0).unwrap(), (2, 1));
    }

    /// A chapter of three ideas long enough for every exercise plugin.
    fn study_chapter() -> Rc<RefCell<Store>> {
        use bl_store::study::NewConcept;
        let store = Rc::new(RefCell::new(Store::open_in_memory().unwrap()));
        library::upsert_book(
            store.borrow().conn(),
            &Book {
                id: "bk".into(),
                title: "Libro".into(),
                author: None,
                language: Some("es".into()),
                file_path: "/x".into(),
                cover_path: None,
                added_at: 1,
                last_opened_at: None,
                spine_count: 1,
            },
        )
        .unwrap();
        let concept = |topic: &str, claim: &str, quote: &str| NewConcept {
            anchor_id: "b0001".into(),
            claim: claim.into(),
            context: None,
            topic: topic.into(),
            source_quote: quote.into(),
            importance: 2,
            false_statement: Some(format!("Nunca ocurre que {}", claim.to_lowercase())),
            question: Some(format!("¿Qué dice el libro de {topic}?")),
            why: None,
            suspended: None,
        };
        let three = [
            concept("Esfuerzo", "Recordar con esfuerzo fija mejor la idea que releerla.", "Recordar con esfuerzo fija mejor que releer, escribe el autor."),
            concept("Espacio", "Repasar con días de por medio vence a repasar todo junto.", "Los repasos espaciados ganan siempre a los amontonados en un día."),
            concept("Mezcla", "Mezclar temas distintos en una sesión obliga a elegir el método.", "Intercalar asignaturas obliga a decidir qué método conviene usar."),
        ];
        store.borrow_mut().store_unit("bk", 0, "", &three, 1, 0).unwrap();
        store
    }

    #[gpui::test]
    fn each_exercise_plugin_asks_its_way_and_takes_the_right_keys(cx: &mut TestAppContext) {
        cx.update(keys);
        let kinds = [
            (crate::plugins::flip_card::MANIFEST.id, "flip"),
            (crate::plugins::cloze::MANIFEST.id, "cloze"),
            (crate::plugins::match_pairs::MANIFEST.id, "match"),
            (crate::plugins::word_tiles::MANIFEST.id, "tiles"),
        ];
        for (id, kind) in kinds {
            let store = study_chapter();
            only(&store.borrow(), &[id]);
            let (view, cx) = cx.add_window_view(|window, cx| {
                crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
            });
            assert!(view.update_in(cx, |v, window, cx| v.ask_as(kind, window, cx)), "{kind} can be asked");
            assert_eq!(view.read_with(cx, |v, _| v.kind_now()), Some(kind));
            let (before, _) = store.borrow().answered_since(0).unwrap();
            let keys = view.read_with(cx, |v, _| v.right_keys());
            cx.simulate_keystrokes(&keys);
            if kind == "flip" {
                // A card is graded by the reader: stored on moving on.
                cx.simulate_keystrokes("3 enter");
            }
            let (after, right) = store.borrow().answered_since(0).unwrap();
            assert_eq!(after, before + 1, "{kind}: one answer stored");
            assert_eq!(right, after, "{kind}: and it was right");
            let stored: String = store
                .borrow()
                .conn()
                .query_row("SELECT kind FROM attempts ORDER BY answered_at DESC, rowid DESC LIMIT 1", [], |r| r.get(0))
                .unwrap();
            assert_eq!(stored, kind);
        }
    }

    #[gpui::test]
    fn the_tutor_says_what_it_changed_until_the_first_answer(cx: &mut TestAppContext) {
        cx.update(keys);
        let store = study_chapter();
        only(&store.borrow(), &[crate::plugins::true_false::MANIFEST.id, crate::plugins::tutor::MANIFEST.id]);
        // Twenty right true/false answers this week: mastered.
        let now = crate::measure::now_ms();
        for i in 0..20 {
            store
                .borrow()
                .conn()
                .execute(
                    "INSERT INTO attempts (id, concept_id, kind, grade, answered_at) VALUES (?1, 'c', 'tf', 'good', ?2)",
                    rusqlite::params![format!("a{i}"), now - 1000 - i],
                )
                .unwrap();
        }
        let (view, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        let card = view.read_with(cx, |v, _| v.tutor_card());
        assert!(card.iter().any(|l| l.starts_with("Menos «Verdadero o falso»")), "{card:?}");
        let keys = view.read_with(cx, |v, _| v.right_keys());
        cx.simulate_keystrokes(&keys);
        assert!(view.read_with(cx, |v, _| v.tutor_card()).is_empty(), "gone after the first answer");
        // Opened again with nothing new: nothing to say.
        let (again, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        assert!(again.read_with(cx, |v, _| v.tutor_card()).is_empty());
        // Off: no card and no weights.
        crate::plugins::set(&store.borrow(), crate::plugins::tutor::MANIFEST.id, false);
        store.borrow().set_setting("tutorProfile", "{}").unwrap();
        let (off, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        assert!(off.read_with(cx, |v, _| v.tutor_card()).is_empty(), "off: no card");
    }

    #[gpui::test]
    fn a_note_during_an_exercise_keeps_the_turn_and_becomes_a_rule(cx: &mut TestAppContext) {
        cx.update(keys);
        let store = study_chapter();
        only(&store.borrow(), &[crate::plugins::true_false::MANIFEST.id]);
        let (view, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        let kind = view.read_with(cx, |v, _| v.kind_now());
        cx.simulate_keystrokes("n");
        assert_eq!(view.read_with(cx, |v, _| v.notes_now()), (true, 0), "n opens the note");
        // Letters are text while noting: v does not answer.
        cx.simulate_input("vale, la falsa era obvia");
        cx.simulate_keystrokes("enter");
        assert_eq!(view.read_with(cx, |v, _| v.notes_now()), (false, 1));
        assert_eq!(view.read_with(cx, |v, _| v.kind_now()), kind, "the exercise is still there");
        assert_eq!(store.borrow().answered_since(0).unwrap().0, 0, "and not answered");
        let (concept, ex_kind): (Option<String>, Option<String>) = store
            .borrow()
            .conn()
            .query_row("SELECT concept_id, exercise_kind FROM study_notes", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert!(concept.is_some());
        assert_eq!(ex_kind.as_deref(), Some("tf"));
        assert_eq!(store.borrow().active_rules("bk").unwrap(), vec!["vale, la falsa era obvia".to_string()]);
        // N: a note for every exercise; Esc drops one being written.
        cx.simulate_keystrokes("shift-n");
        cx.simulate_input("más ejemplos");
        cx.simulate_keystrokes("enter");
        cx.simulate_keystrokes("n");
        cx.simulate_input("no");
        cx.simulate_keystrokes("escape");
        assert_eq!(view.read_with(cx, |v, _| v.notes_now()), (false, 2), "Esc keeps nothing");
        let general: Option<String> = store
            .borrow()
            .conn()
            .query_row("SELECT concept_id FROM study_notes WHERE text = 'más ejemplos'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(general, None, "N is for every exercise");
    }

    #[gpui::test]
    fn grouped_by_book_one_books_exercises_come_together(cx: &mut TestAppContext) {
        use bl_store::study::NewConcept;
        cx.update(keys);
        let store = study_chapter();
        library::upsert_book(
            store.borrow().conn(),
            &Book {
                id: "bk2".into(),
                title: "Otro".into(),
                author: None,
                language: Some("es".into()),
                file_path: "/y".into(),
                cover_path: None,
                added_at: 1,
                last_opened_at: None,
                spine_count: 1,
            },
        )
        .unwrap();
        let concept = |claim: &str| NewConcept {
            anchor_id: "b0001".into(),
            claim: claim.into(),
            context: None,
            topic: "tema".into(),
            source_quote: claim.into(),
            importance: 2,
            false_statement: Some(format!("Nunca: {claim}")),
            question: None,
            why: None,
            suspended: None,
        };
        let two = [concept("Una idea del otro libro."), concept("Otra idea del otro libro.")];
        store.borrow_mut().store_unit("bk2", 0, "", &two, 1, 0).unwrap();
        only(&store.borrow(), &[crate::plugins::true_false::MANIFEST.id]);
        crate::plugins::set(&store.borrow(), crate::plugins::by_book::MANIFEST.id, true);
        let (view, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        let books = view.read_with(cx, |v, _| v.books_ahead());
        assert_eq!(books.len(), 5);
        let switches = books.windows(2).filter(|w| w[0] != w[1]).count();
        assert_eq!(switches, 1, "each book's ideas together: {books:?}");
        let (title, left) = view.read_with(cx, |v, _| v.book_line()).expect("the book is named");
        assert!(title == "Libro" || title == "Otro");
        assert_eq!(left, if title == "Libro" { 2 } else { 1 });
        // Off: no line.
        crate::plugins::set(&store.borrow(), crate::plugins::by_book::MANIFEST.id, false);
        assert_eq!(view.read_with(cx, |v, _| v.book_line()), None);
    }

    #[gpui::test]
    fn a_pair_says_at_once_if_it_is_right_and_a_wrong_one_makes_a_miss(cx: &mut TestAppContext) {
        cx.update(keys);
        let store = study_chapter();
        only(&store.borrow(), &[crate::plugins::match_pairs::MANIFEST.id]);
        let (view, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        assert!(view.update_in(cx, |v, window, cx| v.ask_as("match", window, cx)));
        let wrong = view.read_with(cx, |v, _| v.wrong_pair_keys()).unwrap();
        cx.simulate_keystrokes(&wrong);
        let (joined, shown, missed) = view.read_with(cx, |v, _| v.match_now()).unwrap();
        assert_eq!(joined, 0, "a wrong pair does not stay");
        assert!(shown.is_some(), "it shows as wrong right away");
        assert!(missed);
        let right = view.read_with(cx, |v, _| v.right_keys());
        let first: String = right.split(' ').take(2).collect::<Vec<_>>().join(" ");
        cx.simulate_keystrokes(&first);
        let (joined, shown, _) = view.read_with(cx, |v, _| v.match_now()).unwrap();
        assert_eq!((joined, shown), (1, None), "a right pair stays, and the red goes");
        let rest: String = right.split(' ').skip(2).collect::<Vec<_>>().join(" ");
        cx.simulate_keystrokes(&rest);
        let (answered, right_ones) = store.borrow().answered_since(0).unwrap();
        assert_eq!((answered, right_ones), (1, 0), "finished, but a miss");
    }

    #[gpui::test]
    fn with_every_exercise_off_true_false_still_asks(cx: &mut TestAppContext) {
        cx.update(keys);
        let store = study_chapter();
        only(&store.borrow(), &[]);
        let (view, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        assert_eq!(view.read_with(cx, |v, _| v.kind_now()), Some("tf"));
    }

    #[gpui::test]
    fn the_passage_shows_where_the_idea_comes_from_and_caps_a_right_answer(cx: &mut TestAppContext) {
        cx.update(keys);
        let store = study_chapter();
        only(&store.borrow(), &[crate::plugins::true_false::MANIFEST.id, crate::plugins::timed_true_false::MANIFEST.id]);
        let (view, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        let (source, peeked) = view.read_with(cx, |v, _| v.source_now()).unwrap();
        assert!(source.starts_with("Libro"), "{source}");
        assert!(!peeked);
        cx.simulate_keystrokes("p");
        assert!(!view.read_with(cx, |v, _| v.source_now()).unwrap().1, "no book file: nothing before to show");
        view.update(cx, |v, _| v.set_lead_in("Lo que venía antes."));
        cx.simulate_keystrokes("p");
        assert_eq!(view.read_with(cx, |v, _| v.source_now()).unwrap().1, true);
        assert!(!view.read_with(cx, |v, _| v.timed_now()), "the clock stops while reading");
        let keys = view.read_with(cx, |v, _| v.right_keys());
        cx.simulate_keystrokes(&keys);
        let grade: String = store
            .borrow()
            .conn()
            .query_row("SELECT grade FROM attempts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(grade, "hard");
    }

    #[gpui::test]
    fn a_true_false_clock_run_out_is_a_miss(cx: &mut TestAppContext) {
        cx.update(keys);
        let store = study_chapter();
        only(&store.borrow(), &[crate::plugins::true_false::MANIFEST.id, crate::plugins::timed_true_false::MANIFEST.id]);
        let (view, cx) = cx.add_window_view(|window, cx| {
            crate::study_view::StudyView::new(store.clone(), crate::study_jobs::StudyJobs::disabled(), window, cx)
        });
        assert!(view.read_with(cx, |v, _| v.timed_now()), "the true/false turn has a clock");
        view.update(cx, |v, cx| v.run_clock_out(cx));
        assert_eq!(store.borrow().answered_since(0).unwrap(), (1, 0), "time up is a miss");
    }

    #[gpui::test]
    fn closing_a_book_shows_the_summary_only_with_the_plugin_on(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-close-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter escape b");
        let shown = |cx: &mut gpui::VisualTestContext| root.read_with(cx, |r, cx| r.library.read(cx).closing_shown());
        assert!(shown(cx), "on: the summary shows");
        crate::plugins::set(&store.borrow(), crate::plugins::close_summary::MANIFEST.id, false);
        root.update(cx, |r, cx| r.library.update(cx, |l, _| l.closing = None));
        cx.simulate_keystrokes("enter escape b");
        assert!(!shown(cx), "off: nothing");
    }

    #[gpui::test]
    fn t_marks_the_selected_book_finished_and_t_again_takes_it_back(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-fin-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (_root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        let finished = || store.borrow().library().unwrap()[0].finished_at.is_some();
        assert!(!finished());
        cx.simulate_keystrokes("t");
        assert!(finished(), "t marks it finished");
        cx.simulate_keystrokes("t");
        assert!(!finished(), "and t again takes it back");
    }

    #[gpui::test]
    fn a_click_on_a_sentence_highlights_it_and_a_second_takes_it_back(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-hl-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        cx.run_until_parked();
        let at = reader
            .update_in(cx, |r, window, _| r.first_sentence_point(window))
            .expect("a sentence on the page");
        let chapter = reader.read_with(cx, |r, _| r.position().0) as i64;
        let count = || store.borrow().highlights("bk", chapter).unwrap().len();
        cx.simulate_click(at, gpui::Modifiers::none());
        assert_eq!(count(), 1, "the clicked sentence is highlighted");
        assert!(reader.read_with(cx, |r, _| r.flashing()), "and flashes for a moment");
        cx.executor().advance_clock(crate::plugins::catch_sentences::FLASH * 2);
        cx.run_until_parked();
        assert!(!reader.read_with(cx, |r, _| r.flashing()), "then stops");
        cx.simulate_click(at, gpui::Modifiers::none());
        assert_eq!(count(), 0, "and a second click takes it back");
        // Switched off, a catch leaves no trace.
        crate::plugins::set(&store.borrow(), crate::plugins::catch_sentences::MANIFEST.id, false);
        cx.simulate_click(at, gpui::Modifiers::none());
        assert_eq!(count(), 1);
        assert!(!reader.read_with(cx, |r, _| r.flashing()), "no flash with the plugin off");
    }

    #[gpui::test]
    fn back_from_a_chapters_first_sentence_reads_on_in_the_previous_chapter(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else { return };
        if bl_voice::Player::new().is_err() {
            eprintln!("no audio device; skipped");
            return;
        }
        let store = store_with(&epub);
        store.borrow().set_setting("fishVoiceEs", "es").unwrap();
        store.borrow().set_setting("fishVoiceEn", "en").unwrap();
        cx.update(keys);
        // No Fish: nothing leaves the machine.
        let dir = std::env::temp_dir().join(format!("bl-app-back-{}", std::process::id()));
        let cache = AudioCache::new(dir.join("tts"), vec![]);
        let queue = Arc::new(SynthQueue::new(cache.clone(), None, 4));
        let voices = Voices { warmer: Arc::new(Warmer::new(cache, None, Some(queue.clone()), 1)), queue };
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter");
        let reader = root.read_with(cx, |r, _| match &r.screen {
            Screen::Reader(r) => r.clone(),
            _ => panic!("the book should be open"),
        });
        assert_eq!(reader.read_with(cx, |r, _| r.position()), (3, 0), "at the top of chapter 4");
        reader.update_in(cx, |r, window, cx| r.start_voice(window, cx));
        // One beat of the voice: it is on the chapter's first sentence.
        let beat = |cx: &mut gpui::VisualTestContext| {
            cx.executor().advance_clock(std::time::Duration::from_millis(60));
            cx.run_until_parked();
        };
        beat(cx);
        assert_eq!(reader.read_with(cx, |r, _| r.voice_at()).map(|(h, _)| h), Some(0));
        cx.simulate_keystrokes("k");
        beat(cx);
        let (chapter, _) = reader.read_with(cx, |r, _| r.position());
        assert!(chapter < 3, "k on a chapter's first sentence goes back a chapter, not to the same sentence");
        let (h, len) = reader.read_with(cx, |r, _| r.voice_at()).expect("the voice reads on");
        assert_eq!(h, len - 1, "from the previous chapter's last sentence");
        cx.simulate_keystrokes("- -");
        assert_eq!(reader.read_with(cx, |r, _| r.voice_volume()), Some(0.8), "- lowers the voice a tenth");
        assert_eq!(crate::prefs::tts_volume(&store.borrow()), 0.8, "and it is kept");
        cx.simulate_keystrokes("=");
        assert_eq!(reader.read_with(cx, |r, _| r.voice_volume()), Some(0.9));
    }

    #[gpui::test]
    fn open_turn_pages_and_come_back_saves_progress(cx: &mut TestAppContext) {
        let Some(epub) = some_epub() else {
            eprintln!("no v1 library; skipped");
            return;
        };
        let store = store_with(&epub);
        cx.update(keys);
        let dir = std::env::temp_dir().join(format!("bl-app-test-{}", std::process::id()));
        let voices = synth_queue(&dir);
        let (root, cx) = cx.add_window_view(|window, cx| Root::new(store.clone(), voices, window, cx));

        cx.simulate_keystrokes("enter");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Reader(_)), "Enter opens the book"));
        let opened_at = store.borrow().book("bk").unwrap().unwrap().last_opened_at;
        assert!(opened_at.is_some(), "opening touches the book");

        cx.simulate_keystrokes("right right");
        cx.run_until_parked();
        let p = store.borrow().progress("bk").unwrap().unwrap();
        assert!(p.updated_at > 1, "turning pages saves progress");
        assert!(p.chapter_index >= 3, "starts where the library said: chapter 4");

        cx.simulate_keystrokes("escape");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Reader(_)), "Esc asks first"));
        cx.simulate_keystrokes("escape");
        root.read_with(cx, |r, _| assert!(matches!(r.screen, Screen::Library), "Esc again goes back"));
    }
}
