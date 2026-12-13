//! Book Learning.
//!
//! - `bl-app` opens the library.
//! - `bl-app add <file.epub>...` copies EPUBs into the data folder and adds
//!   them to the library.
//! - With the `legacy-import` feature: on the very first run, with nothing in
//!   the library yet and the original Electron app installed, it imports that
//!   app's library first; `bl-app import-v1` imports (again) and prints what
//!   it did.
//! - `bl-app set-fish-key` stores the Fish Audio key in the Keychain (typed
//!   into `security`'s own prompt).
//! - `bl-app <book.epub> [chapter] [page]` opens a file directly, without the
//!   library (chapter and page counted from 1).
//!
//! Data lives in `~/Library/Application Support/book-learning-rs`
//! (`BL_DATA_DIR` overrides it); see `data_dir`.
//!
//! Keys: library ← → Enter, e statistics, s study; reader → ← pages, Space read aloud /
//! pause, t the transcript, o the contents (g writes an index), d a rest, Esc
//! back to the library.

mod add_book;
mod answer_box;
mod app;
mod chapter_map;
mod entity_jobs;
mod book;
mod data_dir;
mod fonts;
mod lead_in;
mod legacy;
mod library;
mod measure;
mod plugins;
mod prefs;
mod session_end;
mod settings_view;
mod read_aloud;
mod reader;
mod sounds;
mod stats_view;
mod stretch;
mod study_jobs;
mod study_view;
mod theme;
mod theme_editor;
mod toc;
mod tray;
mod tooltip;

use std::{cell::RefCell, rc::Rc};

use bl_store::Store;
use gpui::{App, Bounds, KeyBinding, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

use crate::{app::Root, book::OpenBook, reader::Reader};

enum Start {
    Library(Rc<RefCell<Store>>, app::Voices),
    File(Box<OpenBook>, usize, usize),
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = data_dir::resolve();
    std::fs::create_dir_all(&data).expect("data folder");
    let mut store = match Store::open(data.join("library.db")) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cannot open the library database: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = data_dir::repoint_paths(&store, &data) {
        eprintln!("cannot update the stored book paths: {e}");
    }
    // Keys stored by earlier builds under the old Keychain service name.
    bl_ai::keychain::migrate_key();
    bl_voice::keychain::migrate_key();

    let start = match args.first().map(String::as_str) {
        Some("set-fish-key") => {
            eprintln!("Type your Fish Audio key at the prompt (it goes straight to the Keychain):");
            let ok = bl_voice::keychain::set_fish_key_interactively().unwrap_or(false);
            std::process::exit(if ok { 0 } else { 1 });
        }
        Some("set-anthropic-key") => {
            eprintln!("Type your Anthropic API key at the prompt (it goes straight to the Keychain):");
            let ok = bl_ai::keychain::set_anthropic_key_interactively().unwrap_or(false);
            std::process::exit(if ok { 0 } else { 1 });
        }
        Some("add") => {
            let ok = add_book::run(&store, &data, &args[1..], measure::now_ms());
            std::process::exit(if ok { 0 } else { 1 });
        }
        Some("import-v1") => {
            let ok = legacy::run_import(&mut store, &data);
            std::process::exit(if ok { 0 } else { 1 });
        }
        Some(path) => {
            let number = |i: usize| -> usize {
                args.get(i)
                    .and_then(|a| a.parse::<usize>().ok())
                    .map_or(0, |n| n.saturating_sub(1))
            };
            match OpenBook::open(path, app::stored_reader_vars(&store).unwrap_or_default()) {
                Ok(book) => Start::File(Box::new(book), number(1), number(2)),
                Err(e) => {
                    eprintln!("cannot open {path}: {e}");
                    std::process::exit(1);
                }
            }
        }
        None => {
            if store.library().map(|l| l.is_empty()).unwrap_or(true) {
                legacy::first_run_import(&mut store, &data);
            }
            let voices = app::synth_queue(&data);
            Start::Library(Rc::new(RefCell::new(store)), voices)
        }
    };

    application().run(move |cx: &mut App| {
        let fonts = book::BUNDLED_FONTS
            .iter()
            .map(|b| std::borrow::Cow::Borrowed(*b))
            .collect();
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            eprintln!("bundled fonts: {e}");
        }
        cx.bind_keys(key_bindings());
        // macOS keeps the process alive after its last window closes; this app has one window.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1180.0), px(1000.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        // Entities run in the background for the whole app; the menu-bar
        // icon shows their progress and shows or hides the window.
        let db = match &start {
            Start::Library(store, _) => store.borrow().path(),
            Start::File(..) => None,
        };
        let entities = match db {
            Some(db) => entity_jobs::EntityJobs::start(db),
            None => entity_jobs::EntityJobs::disabled(),
        };
        tray::install(entities, cx);
        match start {
            Start::Library(store, voices) => cx
                .open_window(options, move |window, cx| {
                    cx.new(|cx| Root::new(store, voices, window, cx))
                })
                .detach_and_log_err(cx),
            Start::File(book, chapter, page) => cx
                .open_window(options, move |window, cx| {
                    cx.new(|cx| {
                        let mut r =
                            Reader::new(*book, String::new(), None, chapter, None, None, window, cx);
                        r.go_to_page(page);
                        r
                    })
                })
                .detach_and_log_err(cx),
        }
        cx.activate(true);
    });
}

/// Every key of the app, by context. Tests bind the same list.
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("right", reader::NextPage, Some("Reader")),
        KeyBinding::new("left", reader::PreviousPage, Some("Reader")),
        KeyBinding::new("escape", reader::Back, Some("Reader")),
        KeyBinding::new("space", reader::ToggleVoice, Some("Reader")),
        KeyBinding::new("t", reader::ToggleTranscript, Some("Reader")),
        KeyBinding::new("d", reader::TakeRest, Some("Reader")),
        KeyBinding::new("o", reader::ToggleToc, Some("Reader")),
        KeyBinding::new("h", reader::HighlightHeard, Some("Reader")),
        KeyBinding::new("n", reader::WriteNote, Some("Reader")),
        KeyBinding::new("shift-h", reader::ToggleHighlightList, Some("Reader")),
        KeyBinding::new("e", reader::EndSession, Some("Reader")),
        KeyBinding::new("enter", reader::SaveNote, Some("Note")),
        KeyBinding::new("escape", reader::CancelNote, Some("Note")),
        KeyBinding::new("up", reader::MarksUp, Some("Marks")),
        KeyBinding::new("down", reader::MarksDown, Some("Marks")),
        KeyBinding::new("enter", reader::MarksOpen, Some("Marks")),
        KeyBinding::new("backspace", reader::MarksDelete, Some("Marks")),
        KeyBinding::new("n", reader::MarksNote, Some("Marks")),
        KeyBinding::new("escape", reader::MarksClose, Some("Marks")),
        KeyBinding::new("shift-h", reader::ToggleHighlightList, Some("Marks")),
        KeyBinding::new("j", reader::VoiceNext, Some("Reader")),
        KeyBinding::new("down", reader::VoiceNext, Some("Reader")),
        KeyBinding::new("k", reader::VoicePrevious, Some("Reader")),
        KeyBinding::new("up", reader::VoicePrevious, Some("Reader")),
        KeyBinding::new(">", reader::VoiceFaster, Some("Reader")),
        KeyBinding::new("<", reader::VoiceSlower, Some("Reader")),
        KeyBinding::new("p", reader::PrepareChapter, Some("Reader")),
        KeyBinding::new("shift-p", reader::PrepareBook, Some("Reader")),
        KeyBinding::new("o", reader::ToggleToc, Some("Toc")),
        KeyBinding::new("enter", reader::FinishBook, Some("LastPage")),
        KeyBinding::new("s", reader::FinishAndStudy, Some("LastPage")),
        KeyBinding::new("escape", reader::KeepReading, Some("LastPage")),
        KeyBinding::new("l", reader::TocToggleRead, Some("Toc")),
        KeyBinding::new("s", reader::TocToggleSkip, Some("Toc")),
        KeyBinding::new("p", reader::PrepareChapter, Some("Toc")),
        KeyBinding::new("shift-p", reader::PrepareBook, Some("Toc")),
        KeyBinding::new("up", reader::TocUp, Some("Toc")),
        KeyBinding::new("down", reader::TocDown, Some("Toc")),
        KeyBinding::new("enter", reader::TocOpen, Some("Toc")),
        KeyBinding::new("escape", reader::TocClose, Some("Toc")),
        KeyBinding::new("g", reader::TocGenerate, Some("Toc")),
        KeyBinding::new("right", library::SelectNext, Some("Library")),
        KeyBinding::new("left", library::SelectPrevious, Some("Library")),
        KeyBinding::new("down", library::SelectDown, Some("Library")),
        KeyBinding::new("up", library::SelectUp, Some("Library")),
        KeyBinding::new("enter", library::OpenSelected, Some("Library")),
        KeyBinding::new("space", library::StartReading, Some("Library")),
        KeyBinding::new("w", library::ShowRecap, Some("Library")),
        KeyBinding::new("right", library::RecapNext, Some("Recap")),
        KeyBinding::new("left", library::RecapPrevious, Some("Recap")),
        KeyBinding::new("escape", library::RecapClose, Some("Recap")),
        KeyBinding::new("enter", library::RecapClose, Some("Recap")),
        KeyBinding::new("t", library::ToggleFinished, Some("Library")),
        KeyBinding::new("m", library::ShowMap, Some("Library")),
        KeyBinding::new("cmd-,", library::ShowSettings, Some("Library")),
        KeyBinding::new(",", library::ShowSettings, Some("Library")),
        KeyBinding::new("up", settings_view::SettingUp, Some("Settings")),
        KeyBinding::new("down", settings_view::SettingDown, Some("Settings")),
        KeyBinding::new("left", settings_view::SettingLess, Some("Settings")),
        KeyBinding::new("right", settings_view::SettingMore, Some("Settings")),
        KeyBinding::new("escape", settings_view::CloseSettings, Some("Settings")),
        KeyBinding::new("enter", settings_view::SettingOpen, Some("Settings")),
        KeyBinding::new("f", settings_view::OpenThemesFolder, Some("Settings")),
        KeyBinding::new("up", theme_editor::EditUp, Some("ThemeEditor")),
        KeyBinding::new("down", theme_editor::EditDown, Some("ThemeEditor")),
        KeyBinding::new("left", theme_editor::EditLess, Some("ThemeEditor")),
        KeyBinding::new("right", theme_editor::EditMore, Some("ThemeEditor")),
        KeyBinding::new("shift-left", theme_editor::EditLessMany, Some("ThemeEditor")),
        KeyBinding::new("shift-right", theme_editor::EditMoreMany, Some("ThemeEditor")),
        KeyBinding::new("tab", theme_editor::EditChannel, Some("ThemeEditor")),
        KeyBinding::new("#", theme_editor::EditHex, Some("ThemeEditor")),
        KeyBinding::new("h", theme_editor::EditHex, Some("ThemeEditor")),
        KeyBinding::new("z", theme_editor::EditUndo, Some("ThemeEditor")),
        KeyBinding::new("escape", theme_editor::CloseEditor, Some("ThemeEditor")),
        KeyBinding::new("enter", theme_editor::HexSubmit, Some("HexInput")),
        KeyBinding::new("escape", theme_editor::HexCancel, Some("HexInput")),
        KeyBinding::new("right", chapter_map::MapNext, Some("ChapterMap")),
        KeyBinding::new("left", chapter_map::MapPrevious, Some("ChapterMap")),
        KeyBinding::new("down", chapter_map::MapDown, Some("ChapterMap")),
        KeyBinding::new("up", chapter_map::MapUp, Some("ChapterMap")),
        KeyBinding::new("enter", chapter_map::MapOpen, Some("ChapterMap")),
        KeyBinding::new("escape", chapter_map::MapClose, Some("ChapterMap")),
        KeyBinding::new("e", library::ShowStats, Some("Library")),
        KeyBinding::new("escape", stats_view::CloseStats, Some("Stats")),
        KeyBinding::new("enter", session_end::StartExercises, Some("SessionSummary")),
        KeyBinding::new("escape", session_end::CloseSummary, Some("SessionSummary")),
        KeyBinding::new("s", library::ShowStudy, Some("Library")),
        KeyBinding::new("v", study_view::AnswerTrue, Some("StudyIdle")),
        KeyBinding::new("f", study_view::AnswerFalse, Some("StudyIdle")),
        KeyBinding::new("x", study_view::Reject, Some("StudyIdle")),
        KeyBinding::new("1", study_view::Grade1, Some("StudyIdle")),
        KeyBinding::new("2", study_view::Grade2, Some("StudyIdle")),
        KeyBinding::new("3", study_view::Grade3, Some("StudyIdle")),
        KeyBinding::new("4", study_view::Grade4, Some("StudyIdle")),
        KeyBinding::new("up", study_view::BetUp, Some("StudyIdle")),
        KeyBinding::new("down", study_view::BetDown, Some("StudyIdle")),
        KeyBinding::new("5", study_view::Pick5, Some("StudyIdle")),
        KeyBinding::new("6", study_view::Pick6, Some("StudyIdle")),
        KeyBinding::new("space", study_view::Flip, Some("StudyIdle")),
        KeyBinding::new("p", study_view::ShowPassage, Some("StudyIdle")),
        KeyBinding::new("backspace", study_view::TakeBack, Some("StudyIdle")),
        KeyBinding::new("enter", study_view::Submit, Some("Study")),
        KeyBinding::new("tab", study_view::DontKnow, Some("Study")),
        KeyBinding::new("escape", study_view::CloseStudy, Some("Study")),
        KeyBinding::new("backspace", answer_box::Backspace, Some("AnswerBox")),
    ]
}
