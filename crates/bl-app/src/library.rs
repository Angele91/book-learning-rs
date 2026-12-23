//! The library, shaped around starting: the book in progress you read last
//! stands on a band tinted with its cover's colour, and Enter resumes it;
//! every other book stands below on one shelf: in progress, unstarted, then
//! finished. ← → walk every book in that order, ↑ ↓ jump between groups.
//!
//! Every key has a button with the key drawn inside it, so the mouse does all
//! the keys do and the keys are learnt by looking. A click picks a book and
//! shows its buttons under the shelf; a double click opens it.

use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc};

use bl_store::{LibraryEntry, Store};
use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla,
    SharedString, Window, actions, div, img, linear_color_stop, linear_gradient, point, prelude::*, px, relative,
    transparent_black,
};

use crate::theme::look;

mod search;

actions!(
    library,
    [SelectNext, SelectPrevious, SelectUp, SelectDown, OpenSelected, ShowStats, ShowStudy, ToggleFinished, ShowMap, ShowSettings, StartReading, ShowRecap, RecapNext, RecapPrevious, RecapClose, AddBooks]
);

/// Asks the app to open a book.
pub struct OpenBook(pub String);

/// Asks the app for the statistics screen.
pub struct OpenStats;
/// Open this book and start the voice (the quick-start plugin).
pub struct OpenAndRead(pub String);
/// Show the settings.
pub struct OpenSettings;
/// Show this book's chapter map.
pub struct OpenMap(pub String);
/// Open a book at the page holding a search match.
pub struct OpenHit {
    pub book_id: String,
    pub chapter: usize,
    pub anchor: String,
    /// Bytes of the anchor's text.
    pub range: std::ops::Range<usize>,
}

/// The reader asked for the study screen.
pub struct OpenStudy;

/// The page's sides.
const SIDE: f32 = 56.0;

/// Cover sizes, all 2:3: the book to resume, then the shelf's books in
/// progress, unstarted and finished.
const HERO: (f32, f32) = (220.0, 330.0);
const READING: (f32, f32) = (112.0, 168.0);
const UNSTARTED: (f32, f32) = (96.0, 144.0);
const FINISHED: (f32, f32) = (80.0, 120.0);

/// The rows of the screen, top to bottom.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    /// The book in progress read most recently.
    Current,
    InProgress,
    Unstarted,
    Finished,
}

pub struct Library {
    focus: FocusHandle,
    store: Rc<RefCell<Store>>,
    entries: Vec<LibraryEntry>,
    /// Non-empty rows, each a list of indices into `entries`.
    rows: Vec<(Row, Vec<usize>)>,
    /// Position in the rows read in order (the ← → walk).
    selected: usize,
    /// Study owed now, with today's cap on new concepts applied.
    due: i64,
    /// Each book's length in characters, read from its EPUB in the
    /// background; the card lines wait for it.
    totals: std::collections::HashMap<String, i64>,
    /// Each book's reading: coverage, hours, days left.
    lines: std::collections::HashMap<String, crate::stats_view::BookLine>,
    _totals: Option<gpui::Task<()>>,
    /// The summary on closing a book (close_summary plugin), while it shows.
    pub(crate) closing: Option<crate::plugins::close_summary::Summary>,
    /// The weekly recap's deck and the card shown (weekly_recap plugin).
    recap: Option<(Vec<crate::plugins::weekly_recap::Card>, usize)>,
    recap_focus: FocusHandle,
    _closing_timer: Option<gpui::Task<()>>,
    /// The line drawn under the book to resume, worked out before drawing.
    left_cache: Option<(String, Option<String>)>,
    /// The sentence each book was left at (quick start), by (book, chapter, block).
    left_at: std::collections::HashMap<(String, i64, String), Option<String>>,
    /// This week at a glance: minutes today against the goal, words and the
    /// streak.
    week: Week,
    /// Each book's band colour, read from its cover in the background; None
    /// for a cover with no colour to speak of (the band stays plain).
    tints: HashMap<String, Option<Hsla>>,
    _tints: Option<gpui::Task<()>>,
    /// What the last «Añadir libro» did, shown under the screen's line.
    notice: Option<String>,
    _picker: Option<gpui::Task<()>>,
    /// The search panel (⌘F), its box and its list.
    search: Option<search::Search>,
    search_box: gpui::Entity<crate::answer_box::AnswerBox>,
    search_scroll: gpui::ScrollHandle,
    /// Books being put in the search index, while they are.
    indexing: Option<gpui::Task<()>>,
}

#[derive(Default)]
struct Week {
    today_ms: i64,
    goal_ms: i64,
    words: i64,
    streak: i64,
}

impl EventEmitter<OpenBook> for Library {}
impl EventEmitter<OpenStats> for Library {}
impl EventEmitter<OpenAndRead> for Library {}
impl EventEmitter<OpenSettings> for Library {}
impl EventEmitter<OpenMap> for Library {}
impl EventEmitter<OpenHit> for Library {}
impl EventEmitter<OpenStudy> for Library {}

impl Focusable for Library {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Where the reader is in a book, in words.
pub fn status(e: &LibraryEntry) -> String {
    if e.finished_at.is_some() {
        return "Terminado".into();
    }
    match &e.progress {
        Some(p) => format!(
            "Capítulo {} de {}",
            p.chapter_index + 1,
            e.book.spine_count.max(p.chapter_index + 1)
        ),
        None => "Sin empezar".into(),
    }
}

/// How far through the book, 0..1, counting chapters as equal.
fn fraction(e: &LibraryEntry) -> f32 {
    match &e.progress {
        Some(p) => {
            let total = e.book.spine_count.max(p.chapter_index + 1) as f64;
            ((p.chapter_index as f64 + p.ratio.clamp(0.0, 1.0)) / total).clamp(0.0, 1.0) as f32
        }
        None => 0.0,
    }
}

/// Splits the library (most recently read first) into the screen's rows.
fn rows_of(entries: &[LibraryEntry]) -> Vec<(Row, Vec<usize>)> {
    let (mut reading, mut unstarted, mut finished) = (Vec::new(), Vec::new(), Vec::new());
    for (i, e) in entries.iter().enumerate() {
        if e.finished_at.is_some() {
            finished.push(i);
        } else if e.progress.is_some() {
            reading.push(i);
        } else {
            unstarted.push(i);
        }
    }
    let mut rows = Vec::new();
    if !reading.is_empty() {
        let rest = reading.split_off(1);
        rows.push((Row::Current, reading));
        rows.push((Row::InProgress, rest));
    }
    rows.push((Row::Unstarted, unstarted));
    rows.push((Row::Finished, finished));
    rows.retain(|(_, r)| !r.is_empty());
    rows
}

impl Library {
    pub fn new(store: Rc<RefCell<Store>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let search_box =
            cx.new(|cx| crate::answer_box::AnswerBox::new("Buscar en todos los libros…", cx).single_line());
        cx.observe(&search_box, |this, _, cx| this.run_search(cx)).detach();
        let mut lib = Library {
            search: None,
            search_box,
            search_scroll: gpui::ScrollHandle::new(),
            indexing: None,
            focus,
            store,
            entries: Vec::new(),
            rows: Vec::new(),
            selected: 0,
            due: 0,
            totals: Default::default(),
            lines: Default::default(),
            _totals: None,
            left_cache: None,
            closing: None,
            recap: None,
            recap_focus: cx.focus_handle(),
            _closing_timer: None,
            left_at: Default::default(),
            week: Week::default(),
            tints: Default::default(),
            _tints: None,
            notice: None,
            _picker: None,
        };
        lib.refresh();
        // The weekly recap shows by itself once a week, when there is a week to show.
        {
            use crate::plugins::weekly_recap as wr;
            let store = lib.store.clone();
            let st = store.borrow();
            let now = crate::measure::now_ms();
            let tz = crate::measure::tz_offset_min();
            let week = wr::week_key(now, tz);
            let seen = st.setting(wr::SEEN_KEY).ok().flatten().map(|v| v.trim_matches('"').to_string());
            if crate::plugins::on(&st, wr::MANIFEST.id) && seen.as_deref() != Some(week.as_str()) {
                let deck = wr::deck(&st, now, tz);
                if !deck.is_empty() {
                    let _ = st.set_setting(wr::SEEN_KEY, &week);
                    lib.recap = Some((deck, 0));
                    window.focus(&lib.recap_focus, cx);
                }
            }
        }
        // The books' lengths take a moment (every chapter is parsed): read
        // them off the window's thread, then draw the card lines.
        let paths: Vec<(String, String)> =
            lib.entries.iter().map(|e| (e.book.id.clone(), e.book.file_path.clone())).collect();
        lib._totals = Some(cx.spawn(async move |this, cx| {
            let totals = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|(id, path)| (id, crate::stats_view::chars_total(&path)))
                        .collect::<std::collections::HashMap<_, _>>()
                })
                .await;
            let _ = this.update(cx, |lib, cx| {
                lib.totals = totals;
                lib.read_lines();
                cx.notify();
            });
        }));
        // The covers' colours, off the window's thread too: a decode each.
        let covers: Vec<(String, String)> = lib
            .entries
            .iter()
            .filter_map(|e| Some((e.book.id.clone(), e.book.cover_path.clone()?)))
            .collect();
        lib._tints = Some(cx.spawn(async move |this, cx| {
            let tints = cx
                .background_executor()
                .spawn(async move {
                    covers.into_iter().map(|(id, path)| (id, cover_tint(&path))).collect::<HashMap<_, _>>()
                })
                .await;
            let _ = this.update(cx, |lib, cx| {
                lib.tints = tints;
                cx.notify();
            });
        }));
        lib
    }

    /// The card lines, once the books' lengths are known.
    fn read_lines(&mut self) {
        if self.totals.is_empty() {
            return;
        }
        let store = self.store.borrow();
        let now = crate::measure::now_ms();
        let tz = crate::measure::tz_offset_min();
        let goal_ms = crate::prefs::daily_goal_ms(&store);
        let sessions = store.session_rows().unwrap_or_default();
        let guarded = store.guarded_days().unwrap_or_default();
        let ov = bl_core::stats::overview(&sessions, now, tz, goal_ms, &guarded);
        self.lines = crate::stats_view::book_lines(
            &store,
            &mut self.totals,
            &sessions,
            &ov.days,
            &self.entries,
            now,
            tz,
        )
        .into_iter()
        .map(|l| (l.book_id.clone(), l))
        .collect();
    }

    /// `t`: the selected book finished, or not any more. Only the reader
    /// says so: reaching the last page is not the same as having read it.
    fn toggle_finished(&mut self, _: &ToggleFinished, _: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.selected_entry() else { return };
        let id = self.entries[i].book.id.clone();
        let finished = self.entries[i].finished_at.is_none();
        let _ = self.store.borrow().set_finished(&id, finished, crate::measure::now_ms());
        self.refresh();
        // Keep the selection on the book that moved rows.
        let found = self.order().position(|k| self.entries[k].book.id == id);
        if let Some(pos) = found {
            self.selected = pos;
        }
        cx.notify();
    }

    /// A book's line under its title: how much of it is read, the time it
    /// took, and the days left at the reader's pace.
    fn line(&self, e: &LibraryEntry) -> Option<String> {
        let l = self.lines.get(&e.book.id)?;
        let hours = {
            let m = l.active_ms / 60_000;
            if m >= 60 { format!("{} h {:02} min", m / 60, m % 60) } else { format!("{m} min") }
        };
        if e.finished_at.is_some() {
            return Some(hours);
        }
        let mut out = format!("{} % leído · {hours}", (l.coverage * 100.0).round() as i64);
        if let Some(d) = l.eta_days {
            let d = d.ceil().max(1.0) as i64;
            out += &if d == 1 { " · falta 1 día".to_string() } else { format!(" · faltan {d} días") };
        }
        Some(out)
    }

    /// Re-reads the books (after reading one, its place has changed) and
    /// puts the selection back on the book to resume.
    pub fn refresh(&mut self) {
        let store = self.store.borrow();
        self.entries = store.library().unwrap_or_default();
        self.rows = rows_of(&self.entries);
        self.selected = 0;
        let now = crate::measure::now_ms();
        let since = bl_core::stats::local_day_start(now, crate::measure::tz_offset_min());
        let started = store.introduced_since(since).unwrap_or(0);
        self.due = store
            .due_count(now, crate::prefs::new_per_day(&store).saturating_sub(started))
            .map_or(0, |(due, _)| due);
        // This week, from the reading sessions.
        let tz = crate::measure::tz_offset_min();
        let goal_ms = crate::prefs::daily_goal_ms(&store);
        let sessions = store.session_rows().unwrap_or_default();
        let guarded = store.guarded_days().unwrap_or_default();
        let ov = bl_core::stats::overview(&sessions, now, tz, goal_ms, &guarded);
        self.week = Week {
            today_ms: ov.today_ms,
            goal_ms,
            words: crate::stats_view::week_words(&sessions, &self.entries, now, tz),
            streak: ov.streak,
        };
        drop(store);
        self.read_lines();
    }

    /// Asks for EPUB files and adds them to the library.
    fn pick_books(&mut self, _: &AddBooks, _: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Añadir".into()),
        });
        self._picker = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |lib, cx| {
                    lib.add_files(&paths);
                    cx.notify();
                });
            }
        }));
    }

    /// Copies each file into the data folder (next to the library's
    /// database), then re-reads the library and says what happened.
    pub(crate) fn add_files(&mut self, paths: &[PathBuf]) {
        let Some(data) = self.store.borrow().path().and_then(|db| db.parent().map(PathBuf::from)) else {
            self.notice = Some("No se pueden añadir libros a esta biblioteca.".into());
            return;
        };
        let now = crate::measure::now_ms();
        let (mut added, mut failed) = (Vec::new(), Vec::new());
        for p in paths {
            match crate::add_book::add(&self.store.borrow(), &data, p, now) {
                Ok(b) => added.push(b.title),
                Err(_) => failed.push(p.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())),
            }
        }
        self.refresh();
        let mut notice = Vec::new();
        if !added.is_empty() {
            notice.push(format!("Añadido: {}.", added.join(", ")));
        }
        if !failed.is_empty() {
            notice.push(format!("No es un EPUB legible: {}.", failed.join(", ")));
        }
        self.notice = (!notice.is_empty()).then(|| notice.join(" "));
    }

    /// The screen's first line: its name and this week in one sentence, then
    /// a button for each thing the whole library does.
    fn top_row(&self, on_band: bool, recap: bool, cx: &mut Context<Self>) -> AnyElement {
        let w = &self.week;
        let soft = if on_band { look().text.alpha(0.72) } else { look().muted };
        let strong = |t: String| div().text_color(look().text).font_weight(FontWeight::MEDIUM).child(SharedString::from(t));
        let week = div()
            .flex()
            .flex_wrap()
            .items_baseline()
            .gap(look().sp(5.0))
            .text_size(look().fs(13.0))
            .child("Hoy")
            .child(strong(format!("{} de {} min", w.today_ms / 60_000, w.goal_ms / 60_000)))
            .child("·")
            .child(strong(thousands(w.words)))
            .child("palabras esta semana")
            // A streak of nothing is not drawn: no counter at zero.
            .when(w.streak > 0, |d| {
                d.child("·")
                    .child(strong(w.streak.to_string()))
                    .child(if w.streak == 1 { "día seguido" } else { "días seguidos" })
            });
        let study = div()
            .flex()
            .items_center()
            .gap(look().sp(8.0))
            .when(self.due > 0, |d| d.child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(look().ideas)))
            .child(if self.due > 0 { SharedString::from(format!("Estudiar · {}", self.due)) } else { "Estudiar".into() });
        let tools = div()
            .flex()
            .flex_none()
            .gap(look().sp(4.0))
            .child(
                button("tool-study", study, "s", Look::Outline, true, on_band)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenStudy))),
            )
            .when(recap, |d| {
                d.child(
                    button("tool-week", "Tu semana", "w", Look::Quiet, true, on_band)
                        .on_click(cx.listener(|this, _, window, cx| this.show_recap(&ShowRecap, window, cx))),
                )
            })
            .child(
                button("tool-add", "Añadir libro", "a", Look::Quiet, true, on_band)
                    .on_click(cx.listener(|this, _, window, cx| this.pick_books(&AddBooks, window, cx))),
            )
            .child(
                button("tool-stats", "Estadísticas", "e", Look::Quiet, true, on_band)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenStats))),
            )
            .child(
                button("tool-settings", "Ajustes", ",", Look::Quiet, true, on_band)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenSettings))),
            );
        div()
            .flex()
            .justify_between()
            .items_center()
            .gap(look().sp(24.0))
            .text_color(soft)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap_x(look().sp(18.0))
                    .child(div().text_size(look().fs(14.0)).font_weight(FontWeight::MEDIUM).child("Biblioteca"))
                    .child(week),
            )
            .child(tools)
            .into_any_element()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// Every book in screen order.
    fn order(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows.iter().flat_map(|(_, r)| r.iter().copied())
    }

    /// (row, position in row) of the selection.
    fn cursor(&self) -> (usize, usize) {
        let mut left = self.selected;
        for (ri, (_, r)) in self.rows.iter().enumerate() {
            if left < r.len() {
                return (ri, left);
            }
            left -= r.len();
        }
        (0, 0)
    }

    fn selected_entry(&self) -> Option<usize> {
        self.order().nth(self.selected)
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.order().count() as isize;
        if n == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, n - 1) as usize;
        cx.notify();
    }

    /// Moves to the row above or below, keeping the column where it can.
    fn jump(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let (row, col) = self.cursor();
        let target = (row as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize;
        let before: usize = self.rows[..target].iter().map(|(_, r)| r.len()).sum();
        self.selected = before + col.min(self.rows[target].1.len() - 1);
        cx.notify();
    }

    fn open(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.selected_entry() {
            cx.emit(OpenBook(self.entries[i].book.id.clone()));
        }
    }

    /// A book on screen: a click picks it (its buttons show under the
    /// shelf), a double click opens it.
    fn pickable(&self, i: usize, pos: usize, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let id = self.entries[i].book.id.clone();
        let selector = format!("book-{id}");
        div()
            .id(SharedString::from(format!("book-{i}")))
            .debug_selector(move || selector)
            .cursor_pointer()
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.selected = pos;
                if ev.click_count() >= 2 {
                    cx.emit(OpenBook(id.clone()));
                }
                cx.notify();
            }))
    }

    /// Picks the book at `pos`, then does what a key does to it: a button
    /// acts on its own book, whichever was picked before.
    fn on_book(
        pos: usize,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.selected = pos;
            f(this, window, cx);
            cx.notify();
        })
    }

    /// The buttons for a book: open, listen, its map, finished or not.
    /// `hero`: the book to resume, large on the band.
    fn book_buttons(&self, i: usize, pos: usize, hero: bool, quick: bool, cx: &mut Context<Self>) -> gpui::Div {
        let e = &self.entries[i];
        let finished = e.finished_at.is_some();
        let open = if finished {
            "Abrir"
        } else if e.progress.is_some() {
            "Seguir leyendo"
        } else {
            "Empezar"
        };
        let listen = if hero { "Seguir escuchando" } else { "Escuchar" };
        let (small, on_band) = (!hero, hero);
        let tag = if hero { "hero" } else { "pick" };
        let id = e.book.id.clone();
        div()
            .flex()
            .flex_wrap()
            .gap(px(if hero { 8.0 } else { 4.0 }))
            .when(quick, |d| {
                let kind = if hero { Look::Primary } else { Look::Quiet };
                d.child(
                    button(format!("{tag}-listen"), listen, "espacio", kind, small, on_band)
                        .on_click(Self::on_book(pos, |this, w, cx| this.start_reading(&StartReading, w, cx), cx)),
                )
            })
            .child(
                button(
                    format!("{tag}-open"),
                    open,
                    "Enter",
                    if hero && !quick { Look::Primary } else { Look::Outline },
                    small,
                    on_band,
                )
                .on_click(Self::on_book(pos, |this, w, cx| this.open(&OpenSelected, w, cx), cx)),
            )
            .child(
                button(format!("{tag}-map"), "Mapa", "m", Look::Quiet, small, on_band)
                    .on_click(Self::on_book(pos, move |_, _, cx| cx.emit(OpenMap(id.clone())), cx)),
            )
            .child(
                button(
                    format!("{tag}-finished"),
                    if finished { "Quitar de terminados" } else { "Marcar terminado" },
                    "t",
                    Look::Quiet,
                    small,
                    on_band,
                )
                .on_click(Self::on_book(pos, |this, w, cx| this.toggle_finished(&ToggleFinished, w, cx), cx)),
            )
    }

    /// The close_summary plugin: a few seconds of today, the week and the
    /// book just closed.
    pub fn show_closing(&mut self, book_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        use crate::plugins::close_summary as cs;
        let store = self.store.borrow();
        if !crate::plugins::on(&store, cs::MANIFEST.id) {
            return;
        }
        let now = crate::measure::now_ms();
        let (week, today_ms, goal_ms, streak) = cs::week(&store, now, crate::measure::tz_offset_min());
        drop(store);
        let line = self.lines.get(book_id);
        let title = self
            .entries
            .iter()
            .find(|e| e.book.id == book_id)
            .map(|e| shown_title(&e.book.title))
            .unwrap_or_default();
        self.closing = Some(cs::Summary {
            today_ms,
            goal_ms,
            streak,
            week,
            title,
            coverage: line.map(|l| l.coverage),
            eta_days: line.and_then(|l| l.eta_days),
        });
        self._closing_timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(cs::SHOWN_FOR).await;
            let _ = this.update(cx, |l, cx| {
                l.closing = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    #[cfg(test)]
    pub fn closing_shown(&self) -> bool {
        self.closing.is_some()
    }

    /// The closing card, drawn above everything else in the library.
    fn closing_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::plugins::close_summary::DayMark;
        let s = self.closing.as_ref()?;
        let frac = (s.today_ms as f32 / s.goal_ms.max(1) as f32).min(1.0);
        let met = s.today_ms >= s.goal_ms;
        let ring = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let (size, stroke) = (72.0_f32, 8.0_f32);
                let centre = bounds.origin + gpui::point(px(size / 2.0), px(size / 2.0));
                let r = size / 2.0 - stroke;
                let arc = |to: f32| {
                    let steps = (to * 72.0).ceil().max(1.0) as usize;
                    let mut p = gpui::PathBuilder::stroke(px(stroke));
                    for i in 0..=steps {
                        let a = to * i as f32 / steps as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                        let at = centre + gpui::point(px(r * a.cos()), px(r * a.sin()));
                        if i == 0 { p.move_to(at) } else { p.line_to(at) }
                    }
                    p.build().ok()
                };
                if let Some(t) = arc(1.0) {
                    window.paint_path(t, look().rule);
                }
                if frac > 0.01
                    && let Some(d) = arc(frac)
                {
                    window.paint_path(d, look().ideas);
                }
            },
        )
        .w(px(72.0))
        .h(px(72.0));
        let days = s.week.iter().map(|(name, mark, today)| {
            let (glyph, fill, border) = match mark {
                DayMark::Met => ("✓", Some(look().ideas), look().ideas),
                DayMark::Guarded => ("◇", None, look().ideas),
                DayMark::Missed => ("", None, look().rule),
                DayMark::Open => ("", None, look().accent),
                DayMark::Ahead => ("", None, look().raised),
            };
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(look().sp(4.0))
                .child(
                    div()
                        .w(px(26.0))
                        .h(px(26.0))
                        .rounded_full()
                        .border_2()
                        .border_color(border)
                        .when_some(fill, |d, f| d.bg(f))
                        .when(*today, |d| d.border_color(look().accent))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(look().fs(12.0))
                        .text_color(if fill.is_some() { look().page } else { look().ideas })
                        .child(glyph),
                )
                .child(div().text_size(look().fs(11.0)).text_color(look().muted).child(*name))
        });
        let book = match (s.coverage, s.eta_days) {
            (Some(c), Some(d)) => format!(
                "«{}»: {} % leído · a tu ritmo lo terminas en {} días",
                s.title,
                (c * 100.0).round() as i64,
                d.ceil().max(1.0) as i64
            ),
            (Some(c), None) => format!("«{}»: {} % leído", s.title, (c * 100.0).round() as i64),
            _ => format!("«{}»", s.title),
        };
        Some(
            div()
                .id("closing")
                .mb(look().sp(28.0))
                .p(look().sp(20.0))
                .rounded(look().r(8.0))
                .bg(look().card)
                .border_1()
                .border_color(look().ideas)
                .flex()
                .gap(look().sp(24.0))
                .items_center()
                .cursor_pointer()
                .on_click(cx.listener(|l, _, _, cx| {
                    l.closing = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .child(ring)
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .text_size(look().fs(15.0))
                                .text_color(look().text)
                                .child(format!("{}", s.today_ms / 60_000))
                                .child(div().text_size(look().fs(10.0)).text_color(look().muted).child(format!("de {}", s.goal_ms / 60_000))),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(look().sp(10.0))
                        .child(div().text_size(look().fs(17.0)).text_color(look().text).child(if met {
                            "Meta de hoy cumplida".to_string()
                        } else {
                            format!("Te faltan {} min para la meta de hoy", ((s.goal_ms - s.today_ms).max(0) + 59_999) / 60_000)
                        }))
                        .child(div().flex().gap(look().sp(8.0)).children(days))
                        .child(div().text_size(look().fs(13.0)).text_color(look().muted).child(book))
                        .when(s.streak > 0, |d| {
                            d.child(
                                div()
                                    .text_size(look().fs(12.0))
                                    .text_color(look().muted)
                                    .child(if s.streak == 1 {
                                        "1 día seguido · clic para cerrar".to_string()
                                    } else {
                                        format!("{} días seguidos · clic para cerrar", s.streak)
                                    }),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    /// `w`: the weekly recap, now.
    pub fn show_recap(&mut self, _: &ShowRecap, window: &mut Window, cx: &mut Context<Self>) {
        use crate::plugins::weekly_recap as wr;
        let st = self.store.borrow();
        if !crate::plugins::on(&st, wr::MANIFEST.id) {
            return;
        }
        let deck = wr::deck(&st, crate::measure::now_ms(), crate::measure::tz_offset_min());
        drop(st);
        if deck.is_empty() {
            return;
        }
        self.recap = Some((deck, 0));
        window.focus(&self.recap_focus, cx);
        cx.notify();
    }

    fn recap_step(&mut self, d: isize, cx: &mut Context<Self>) {
        if let Some((deck, i)) = &mut self.recap {
            *i = (*i as isize + d).clamp(0, deck.len() as isize - 1) as usize;
            cx.notify();
        }
    }

    fn close_recap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recap = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The recap deck over the library: one card at a time.
    fn recap_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::plugins::weekly_recap::Card;
        let (deck, i) = self.recap.as_ref()?;
        let card = &deck[*i];
        let kicker = |t: &str| div().text_size(look().fs(13.0)).text_color(look().ideas).child(SharedString::from(t.to_string()));
        let quote = |t: &str| {
            div()
                .text_size(look().fs(22.0))
                .line_height(look().fs(32.0))
                .text_color(look().text)
                .child(SharedString::from(format!("«{t}»")))
        };
        let small = |t: String| div().text_size(look().fs(13.0)).text_color(look().muted).child(SharedString::from(t));
        let body = match card {
            Card::Week { active_ms, days, chapters, highlights, answered, right } => {
                let m = active_ms / 60_000;
                let time = if m >= 60 { format!("{} h {:02} min", m / 60, m % 60) } else { format!("{m} min") };
                div()
                    .flex()
                    .flex_col()
                    .gap(look().sp(10.0))
                    .child(kicker("Tu semana leyendo"))
                    .child(div().text_size(look().fs(44.0)).text_color(look().text).child(time))
                    .child(div().text_size(look().fs(17.0)).text_color(look().text).child(format!(
                        "escuchando, en {days} {}",
                        if *days == 1 { "día" } else { "días" }
                    )))
                    .child(small(format!(
                        "{chapters} capítulos terminados · {highlights} frases resaltadas · {right} de {answered} preguntas bien"
                    )))
            }
            Card::Highlight { text, note, book } => div()
                .flex()
                .flex_col()
                .gap(look().sp(12.0))
                .child(kicker(if note.is_some() { "Lo que resaltaste, con tu nota" } else { "Lo que resaltaste" }))
                .child(quote(text))
                .children(note.clone().map(|n| small(format!("Tu nota: {n}"))))
                .child(small(book.clone())),
            Card::Mastered { claim, book, interval_days } => div()
                .flex()
                .flex_col()
                .gap(look().sp(12.0))
                .child(kicker("Una idea que ya dominas"))
                .child(quote(claim))
                .child(small(format!("No vuelve hasta dentro de {} días.", interval_days.round().max(1.0) as i64)))
                .child(small(book.clone())),
            Card::Resists { claim, book, lapses } => div()
                .flex()
                .flex_col()
                .gap(look().sp(12.0))
                .child(kicker("La que se te resiste"))
                .child(quote(claim))
                .child(small(format!(
                    "Fallada {lapses} {}. Vuelve pronto, sin prisa.",
                    if *lapses == 1 { "vez" } else { "veces" }
                )))
                .child(small(book.clone())),
        };
        let dots = (0..deck.len()).map(|k| {
            div().w(px(8.0)).h(px(8.0)).rounded_full().bg(if k == *i { look().ideas } else { look().rule })
        });
        Some(
            div()
                .key_context("Recap")
                .track_focus(&self.recap_focus)
                .on_action(cx.listener(|l, _: &RecapNext, _, cx| l.recap_step(1, cx)))
                .on_action(cx.listener(|l, _: &RecapPrevious, _, cx| l.recap_step(-1, cx)))
                .on_action(cx.listener(|l, _: &RecapClose, window, cx| l.close_recap(window, cx)))
                .absolute()
                .inset_0()
                .bg(look().scrim())
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(600.0))
                        .min_h(px(300.0))
                        .p(look().sp(32.0))
                        .rounded(look().r(12.0))
                        .bg(look().card)
                        .border_1()
                        .border_color(look().rule)
                        .flex()
                        .flex_col()
                        .gap(look().sp(24.0))
                        .child(div().flex_1().child(body))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .items_center()
                                .child(div().flex().gap(look().sp(6.0)).children(dots))
                                .child(div().text_size(look().fs(12.0)).text_color(look().muted).child("← → pasar · Esc cerrar")),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Quick start: Space opens the selected book already reading.
    fn start_reading(&mut self, _: &StartReading, _: &mut Window, cx: &mut Context<Self>) {
        if !crate::plugins::on(&self.store.borrow(), crate::plugins::quick_start::MANIFEST.id) {
            return;
        }
        if let Some(i) = self.selected_entry() {
            cx.emit(OpenAndRead(self.entries[i].book.id.clone()));
        }
    }

    /// Quick start's line for the book to resume: when it was left, and the
    /// sentence it was left at (read once per place, then kept).
    fn left_line(&mut self, i: usize) -> Option<(String, Option<String>)> {
        let e = &self.entries[i];
        let p = e.progress.as_ref()?;
        let when = crate::plugins::quick_start::left_when(
            p.updated_at,
            crate::measure::now_ms(),
            crate::measure::tz_offset_min(),
        );
        let block = p.block_id.clone()?;
        let key = (e.book.id.clone(), p.chapter_index, block.clone());
        let path = e.book.file_path.clone();
        let chapter = p.chapter_index.max(0) as usize;
        let sentence = self
            .left_at
            .entry(key)
            .or_insert_with(|| crate::plugins::quick_start::left_sentence(&path, chapter, &block))
            .clone();
        Some((when, sentence))
    }

    /// The book to resume, large on the band: its cover, where it was left,
    /// how far it is, and its buttons.
    fn hero(&self, i: usize, pos: usize, quick: bool, voice: Option<SharedString>, cx: &mut Context<Self>) -> AnyElement {
        let e = &self.entries[i];
        let selected = self.selected == pos;
        let left = if quick { self.left_cache.clone() } else { None };
        // The cover is the object on the band: it casts a shadow.
        let shadowed = div()
            .rounded(look().r(6.0))
            .shadow(vec![
                BoxShadow {
                    color: gpui::hsla(0.0, 0.0, 0.0, 0.6),
                    offset: point(px(0.0), px(20.0)),
                    blur_radius: px(44.0),
                    spread_radius: px(-10.0),
                    inset: false,
                },
                BoxShadow {
                    color: gpui::hsla(0.0, 0.0, 0.0, 0.35),
                    offset: point(px(0.0), px(4.0)),
                    blur_radius: px(10.0),
                    spread_radius: px(0.0),
                    inset: false,
                },
            ])
            .child(cover(e, HERO, 6.0));
        let progress = div()
            .mt(look().sp(26.0))
            .w_full()
            .max_w(px(440.0))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(look().sp(16.0))
                    .text_size(look().fs(14.0))
                    .child(div().text_color(look().text).child(status(e)))
                    .child(div().text_color(look().text.alpha(0.72)).child(SharedString::from(self.pace(e)))),
            )
            .child(div().mt(look().sp(9.0)).child(bar(fraction(e), relative(1.0), 4.0, look().tint.alpha(0.14))));
        div()
            .mt(look().sp(30.0))
            .flex()
            .items_end()
            .gap(look().sp(52.0))
            .child(self.pickable(i, pos, cx).flex_none().child(ring(shadowed.into_any_element(), selected, 9.0)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .max_w(px(700.0))
                    .pb(look().sp(4.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(look().fs(44.0))
                            .line_height(look().fs(50.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(look().text)
                            .line_clamp(3)
                            .text_ellipsis()
                            .child(SharedString::from(shown_title(&e.book.title))),
                    )
                    .child(
                        div()
                            .mt(look().sp(8.0))
                            .text_size(look().fs(17.0))
                            .text_color(look().text.alpha(0.72))
                            .child(SharedString::from(e.book.author.clone().unwrap_or_default())),
                    )
                    .children(left.map(|(when, sentence)| {
                        div()
                            .mt(look().sp(26.0))
                            .flex()
                            .flex_col()
                            .gap(look().sp(6.0))
                            .child(div().text_size(look().fs(13.0)).text_color(look().text.alpha(0.72)).child(format!("Lo dejaste {when}")))
                            // In the book's own voice: the reader's font.
                            .children(sentence.map(|s| {
                                div()
                                    .when_some(voice.clone(), |d, f| d.font_family(f))
                                    .text_size(look().fs(20.0))
                                    .line_height(look().fs(30.0))
                                    .text_color(look().text)
                                    .line_clamp(3)
                                    .text_ellipsis()
                                    .child(SharedString::from(format!("«{s}»")))
                            }))
                    }))
                    .child(progress)
                    .child(div().mt(look().sp(28.0)).child(self.book_buttons(i, pos, true, quick, cx))),
            )
            .into_any_element()
    }

    /// How far the book to resume is, beside its chapter: the measured
    /// percent and the days left at the reader's pace, or the chapters'
    /// percent while the lengths are read.
    fn pace(&self, e: &LibraryEntry) -> String {
        let Some(l) = self.lines.get(&e.book.id) else {
            return format!("{} %", (fraction(e) * 100.0).round() as i64);
        };
        let mut out = format!("{} %", (l.coverage * 100.0).round() as i64);
        if let Some(d) = l.eta_days {
            let d = d.ceil().max(1.0) as i64;
            out += &if d == 1 { " · falta 1 día".to_string() } else { format!(" · faltan {d} días") };
        }
        out
    }

    /// A book on the shelf: its cover (with how far it is, for one in
    /// progress) inside the selection ring.
    fn shelf_book(&self, i: usize, pos: usize, size: (f32, f32), cx: &mut Context<Self>) -> AnyElement {
        let e = &self.entries[i];
        let reading = e.progress.is_some() && e.finished_at.is_none();
        let book = div().relative().child(cover(e, size, 4.0)).when(reading, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(8.0))
                    .right(px(8.0))
                    .bottom(px(8.0))
                    .h(px(3.0))
                    .rounded(look().r(3.0))
                    .bg(look().shade.alpha(0.55))
                    .child(div().h_full().w(relative(fraction(e))).rounded(look().r(3.0)).bg(look().accent)),
            )
        });
        self.pickable(i, pos, cx)
            .flex_none()
            .child(ring(book.into_any_element(), self.selected == pos, 7.0))
            .into_any_element()
    }

    /// Every book but the one to resume, on one shelf: a group per row, side
    /// by side on the same plank. In a narrow window a group wraps to a new
    /// line and starts flush left, with its own plank.
    fn shelf(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut groups = Vec::new();
        let mut pos = 0;
        for (row, books) in &self.rows {
            let start = pos;
            pos += books.len();
            let (label, size) = match row {
                Row::Current => continue,
                Row::InProgress => ("En curso", READING),
                Row::Unstarted => ("Sin empezar", UNSTARTED),
                Row::Finished => ("Terminados", FINISHED),
            };
            let covers: Vec<_> =
                books.iter().enumerate().map(|(k, &i)| self.shelf_book(i, start + k, size, cx)).collect();
            groups.push(
                div()
                    .flex()
                    .flex_col()
                    .pr(look().sp(40.0))
                    .border_b_1()
                    .border_color(look().plank)
                    .child(
                        div()
                            .mb(look().sp(14.0))
                            .flex()
                            .gap(look().sp(6.0))
                            .text_size(look().fs(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(div().text_color(look().text).child(label))
                            .child(div().text_color(look().muted).child(books.len().to_string())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_end()
                            .gap(look().sp(16.0))
                            .children(covers),
                    ),
            );
        }
        if groups.is_empty() {
            return None;
        }
        Some(div().flex().flex_wrap().items_end().children(groups).into_any_element())
    }

    /// Under the shelf: the picked book's name and its buttons, or, while
    /// the book to resume is picked, how to pick another.
    fn picked_bar(&self, quick: bool, cx: &mut Context<Self>) -> AnyElement {
        let bar = div().mt(look().sp(14.0)).min_h(px(30.0)).flex().items_center();
        let on_hero = self.rows.first().is_some_and(|(r, _)| *r == Row::Current) && self.selected == 0;
        let picked = self.selected_entry().filter(|_| !on_hero);
        let Some(i) = picked else {
            return bar
                .gap(look().sp(8.0))
                .text_size(look().fs(13.0))
                .text_color(look().muted)
                .child("Clic en un libro para elegirlo, doble clic para abrirlo · con teclado")
                .child(keycap("← →"))
                .child(keycap("↑ ↓"))
                .into_any_element();
        };
        let e = &self.entries[i];
        let mut about = vec![e.book.author.clone().unwrap_or_default(), status(e)];
        if e.progress.is_some() || e.finished_at.is_some() {
            about.extend(self.line(e));
        }
        about.retain(|s| !s.is_empty());
        bar.justify_between()
            .gap(look().sp(20.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_baseline()
                    .gap(look().sp(10.0))
                    .text_size(look().fs(14.0))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(420.0))
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look().text)
                            .child(SharedString::from(shown_title(&e.book.title))),
                    )
                    .child(div().min_w(px(0.0)).truncate().text_color(look().muted).child(SharedString::from(about.join(" · ")))),
            )
            .child(self.book_buttons(i, self.selected, false, quick, cx).flex_none().flex_nowrap())
            .into_any_element()
    }
}

/// A title without the store's edition tag ("(Spanish Edition)").
pub(crate) fn shown_title(title: &str) -> String {
    let t = title.trim();
    match t.rfind(" (") {
        Some(at) if t.ends_with(')') && t[at..].to_lowercase().contains("edition") => t[..at].trim_end().to_string(),
        _ => t.to_string(),
    }
}

/// A cover image, or its title on a plain card while there is none.
fn cover(e: &LibraryEntry, (w, h): (f32, f32), radius: f32) -> AnyElement {
    match &e.book.cover_path {
        // A placeholder while it loads (gpui repaints when the image is ready;
        // without one the cover stays blank).
        Some(path) => img(PathBuf::from(path))
            .with_loading(|| div().bg(look().card).size_full().into_any_element())
            .with_fallback(|| div().bg(look().card).size_full().into_any_element())
            .object_fit(gpui::ObjectFit::Cover)
            .w(px(w))
            .h(px(h))
            .rounded(px(radius))
            .into_any_element(),
        None => div()
            .w(px(w))
            .h(px(h))
            .rounded(px(radius))
            .bg(look().card)
            .p(px(w * 0.08))
            .text_size(px((w * 0.1).max(11.0)))
            .text_color(look().text)
            .child(SharedString::from(shown_title(&e.book.title)))
            .into_any_element(),
    }
}

/// The selection: a ring around the cover, see-through otherwise so nothing
/// moves when it changes and the band shows through; a fainter one under the
/// mouse says the cover can be picked.
fn ring(inner: AnyElement, selected: bool, radius: f32) -> AnyElement {
    div()
        .p(look().sp(1.0))
        .border_2()
        .rounded(px(radius))
        .border_color(if selected { Hsla::from(look().accent) } else { transparent_black() })
        .when(!selected, |d| d.hover(|s| s.border_color(look().accent.alpha(0.4))))
        .child(inner)
        .into_any_element()
}

/// A thin progress bar over `track`.
fn bar(fraction: f32, width: impl Into<gpui::Length>, height: f32, track: gpui::Rgba) -> AnyElement {
    div()
        .w(width.into())
        .h(px(height))
        .rounded(px(height))
        .bg(track)
        .child(div().h_full().w(relative(fraction)).rounded(px(height)).bg(look().accent))
        .into_any_element()
}

/// A key drawn as a key, in the given colours.
fn keycap_in(key: &str, border: gpui::Rgba, color: gpui::Rgba) -> AnyElement {
    div()
        .px(look().sp(5.0))
        .min_w(px(18.0))
        .flex()
        .justify_center()
        .border_1()
        .border_color(border)
        .rounded(look().r(4.0))
        .text_size(look().fs(11.0))
        .line_height(look().fs(15.0))
        .text_color(color)
        .child(SharedString::from(key.to_string()))
        .into_any_element()
}

/// A key drawn as a key.
fn keycap(key: &str) -> AnyElement {
    keycap_in(key, look().rule, look().muted)
}

/// How loud a button is: the one thing to do, a likely one, or one of the rest.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Primary,
    Outline,
    Quiet,
}

/// A button with its key drawn inside it. `on_band`: over the tinted band,
/// where quiet text takes the band's hue.
fn button(
    id: impl Into<SharedString>,
    label: impl IntoElement,
    key: &str,
    kind: Look,
    small: bool,
    on_band: bool,
) -> gpui::Stateful<gpui::Div> {
    let (h, size, gap, left, right) = if small { (30.0, 13.0, 8.0, 11.0, 8.0) } else { (34.0, 14.0, 10.0, 14.0, 10.0) };
    let quiet = if on_band { look().text.alpha(0.72) } else { look().muted };
    let id: SharedString = id.into();
    let selector = id.to_string();
    let base = div()
        .id(gpui::ElementId::Name(id))
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(gap))
        .h(px(h))
        .pl(px(left))
        .pr(px(right))
        .rounded(look().r(8.0))
        .border_1()
        .text_size(px(size))
        .whitespace_nowrap()
        .cursor_pointer();
    let (base, cap) = match kind {
        Look::Primary => (
            base.border_color(look().text).bg(look().text).text_color(look().page).hover(|s| s.bg(look().lift(look().text, 0.6))),
            keycap_in(key, look().page.alpha(0.22), look().faint),
        ),
        Look::Outline => (
            base.border_color(look().tint.alpha(0.17))
                .text_color(look().text)
                .hover(|s| s.bg(look().tint.alpha(0.07)).border_color(look().tint.alpha(0.3))),
            keycap_in(key, look().tint.alpha(0.17), quiet),
        ),
        Look::Quiet => (
            base.border_color(transparent_black())
                .text_color(quiet)
                .hover(|s| s.bg(look().tint.alpha(0.07)).text_color(look().text)),
            keycap_in(key, if on_band { look().tint.alpha(0.15) } else { look().rule }, quiet),
        ),
    };
    base.child(label).child(cap)
}

/// Thousands with a dot, as in Spanish.
fn thousands(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (k, ch) in s.chars().enumerate() {
        if k > 0 && (s.len() - k).is_multiple_of(3) {
            out.push('.');
        }
        out.push(ch);
    }
    out
}

/// The band's colour from a cover's pixels: the average of its coloured
/// pixels, each counted by how coloured it is, then darkened to sit under
/// light text. None for a cover with no colour to speak of (black and white,
/// greys): the band stays plain then.
fn tint(pixels: impl Iterator<Item = [u8; 3]>) -> Option<Hsla> {
    let (mut sum, mut weight, mut n) = ([0.0_f32; 3], 0.0_f32, 0usize);
    for p in pixels {
        n += 1;
        let [r, g, b] = p.map(|c| c as f32 / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        if max <= 0.0 {
            continue;
        }
        let saturation = (max - min) / max;
        // Near-black and near-white pixels say little about the colour.
        let w = saturation * saturation * if (0.15..=0.95).contains(&max) { 1.0 } else { 0.2 };
        sum = [sum[0] + r * w, sum[1] + g * w, sum[2] + b * w];
        weight += w;
    }
    if n == 0 || weight / (n as f32) < 0.02 {
        return None;
    }
    let mean = gpui::Rgba { r: sum[0] / weight, g: sum[1] / weight, b: sum[2] / weight, a: 1.0 };
    let c = Hsla::from(mean);
    Some(gpui::hsla(c.h, c.s.clamp(0.25, 0.6), 0.3, 1.0))
}

/// A cover's band colour, read from a small copy of the image.
fn cover_tint(path: &str) -> Option<Hsla> {
    let small = image::open(path).ok()?.thumbnail(24, 36).to_rgb8();
    tint(small.pixels().map(|p| p.0))
}

/// The reader's font, the book's own voice, from its CSS list: the first
/// family that names a font rather than a kind of font.
pub(crate) fn book_font() -> Option<SharedString> {
    let css = crate::theme::reader_vars().font_family;
    let first = css.split(',').next()?.trim().trim_matches(|c| c == '\'' || c == '"').trim();
    let generic = first.starts_with("ui-") || matches!(first, "serif" | "sans-serif" | "monospace" | "system-ui" | "");
    (!generic).then(|| SharedString::from(first.to_string()))
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let search = self.search_view(window, cx);
        // The book to resume's line (quick start), worked out before drawing.
        self.left_cache = self
            .rows
            .first()
            .filter(|(r, _)| *r == Row::Current)
            .and_then(|(_, b)| b.first().copied())
            .and_then(|i| self.left_line(i));
        let (quick, recap_on) = {
            let store = self.store.borrow();
            (
                crate::plugins::on(&store, crate::plugins::quick_start::MANIFEST.id),
                crate::plugins::on(&store, crate::plugins::weekly_recap::MANIFEST.id),
            )
        };
        let current = self.rows.first().filter(|(r, _)| *r == Row::Current).map(|(_, b)| b[0]);
        let tint = current.and_then(|i| self.tints.get(&self.entries[i].book.id).copied().flatten()).map(|t| {
            // The band is dark for a dark page; over a light one it is light,
            // so the page's dark text still reads on it.
            let page = Hsla::from(look().page);
            if page.l > 0.5 { gpui::hsla(t.h, t.s, 0.82, 1.0) } else { t }
        });

        // The band: the screen's line, then the book to resume on its cover's colour.
        let mut band = div()
            .px(px(SIDE))
            .pt(look().sp(26.0))
            .pb(look().sp(40.0))
            .when_some(tint, |d, t| {
                d.bg(linear_gradient(180.0, linear_color_stop(t.alpha(0.55), 0.0), linear_color_stop(t.alpha(0.0), 1.0)))
            })
            .child(self.top_row(tint.is_some(), recap_on, cx))
            .when_some(self.notice.clone(), |d, n| {
                d.child(div().mt(look().sp(12.0)).text_size(look().fs(13.0)).text_color(look().muted).child(n))
            });
        // The closing card goes first while it shows.
        if let Some(card) = self.closing_view(cx) {
            band = band.child(div().mt(look().sp(24.0)).child(card));
        }
        if let Some(i) = current {
            let voice = book_font();
            band = band.child(self.hero(i, 0, quick, voice, cx));
        }

        let shelf = self.shelf(cx).map(|line| {
            div().px(px(SIDE)).pt(look().sp(26.0)).pb(look().sp(40.0)).child(line).child(self.picked_bar(quick, cx))
        });
        let empty = self.rows.is_empty().then(|| {
            div()
                .px(px(SIDE))
                .mt(look().sp(80.0))
                .text_size(look().fs(15.0))
                .text_color(look().muted)
                .child(if cfg!(feature = "legacy-import") {
                    "Aún no hay libros. Tráelos de v1 con «bl-app import-v1», o pulsa «Añadir libro» (a)."
                } else {
                    "Aún no hay libros. Añádelos con «Añadir libro» (a)."
                })
        });
        let recap = self.recap_view(cx);

        let screen = div()
            .key_context("Library")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::toggle_search))
            // A click outside the panel takes the keys from its box.
            .on_action(cx.listener(|this, _: &crate::reader::SearchClose, window, cx| this.close_search(window, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.jump(1, cx)))
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.jump(-1, cx)))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::toggle_finished))
            .on_action(cx.listener(Self::start_reading))
            .on_action(cx.listener(|_, _: &ShowSettings, _, cx| cx.emit(OpenSettings)))
            .on_action(cx.listener(|this, _: &ShowMap, _, cx| {
                if let Some(i) = this.selected_entry() {
                    cx.emit(OpenMap(this.entries[i].book.id.clone()));
                }
            }))
            .on_action(cx.listener(|_, _: &ShowStats, _, cx| cx.emit(OpenStats)))
            .on_action(cx.listener(|_, _: &ShowStudy, _, cx| cx.emit(OpenStudy)))
            .on_action(cx.listener(Self::show_recap))
            .on_action(cx.listener(Self::pick_books))
            .size_full()
            .relative()
            .bg(look().page)
            .child(
                div()
                    .id("library-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .child(band)
                    .children(shelf)
                    .children(empty),
            )
            .children(recap);
        // The panel is beside the screen, not inside: letters typed in it are
        // never the library's keys.
        div().size_full().relative().child(screen).children(search)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bl_store::{Book, Progress};
    use gpui::{Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext};

    fn entry(id: &str, progress: Option<i64>, finished: bool) -> LibraryEntry {
        LibraryEntry {
            book: Book {
                id: id.into(),
                title: id.into(),
                author: None,
                language: None,
                file_path: String::new(),
                cover_path: None,
                added_at: 0,
                last_opened_at: None,
                spine_count: 10,
            },
            progress: progress.map(|c| Progress { chapter_index: c, block_id: None, ratio: 0.5, updated_at: 1 }),
            finished_at: finished.then_some(1),
        }
    }

    #[test]
    fn rows_put_the_last_book_in_progress_first_even_after_a_finished_one() {
        // Most recent first: a book just finished, two in progress, one unstarted.
        let e = vec![
            entry("done", Some(9), true),
            entry("a", Some(3), false),
            entry("b", Some(1), false),
            entry("new", None, false),
        ];
        assert_eq!(
            rows_of(&e),
            vec![(Row::Current, vec![1]), (Row::InProgress, vec![2]), (Row::Unstarted, vec![3]), (Row::Finished, vec![0])]
        );
    }

    #[test]
    fn shown_title_drops_only_the_edition_tag() {
        assert_eq!(shown_title("El camino del artista (Spanish Edition)"), "El camino del artista");
        assert_eq!(shown_title("Ensayo (y error)"), "Ensayo (y error)");
    }

    /// Books by id, each in progress at a chapter or unstarted; the first
    /// was read last.
    fn store_of(books: &[(&str, Option<i64>)]) -> Rc<RefCell<Store>> {
        let store = Store::open_in_memory().unwrap();
        for (k, (id, chapter)) in books.iter().enumerate() {
            let mut b = entry(id, None, false).book;
            b.added_at = k as i64;
            bl_store::library::upsert_book(store.conn(), &b).unwrap();
            if let Some(c) = chapter {
                let p = Progress { chapter_index: *c, block_id: None, ratio: 0.0, updated_at: 100 - k as i64 };
                store.set_progress(id, &p).unwrap();
            }
        }
        Rc::new(RefCell::new(store))
    }

    fn picked(lib: &Entity<Library>, cx: &mut gpui::VisualTestContext) -> Option<String> {
        lib.read_with(cx, |l, _| l.selected_entry().map(|i| l.entries[i].book.id.clone()))
    }

    #[gpui::test]
    fn added_books_go_on_the_shelf_and_a_bad_file_is_named(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("bl-lib-add-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (good, bad) = (dir.join("good.epub"), dir.join("bad.epub"));
        std::fs::write(&good, crate::add_book::tests::tiny_epub("Picked Up")).unwrap();
        std::fs::write(&bad, b"plain text").unwrap();
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let store = Rc::new(RefCell::new(Store::open(data.join("library.db")).unwrap()));
        let (lib, cx) = cx.add_window_view(|window, cx| Library::new(store.clone(), window, cx));
        lib.update(cx, |l, _| l.add_files(&[good, bad]));
        cx.run_until_parked();
        lib.read_with(cx, |l, _| {
            assert_eq!(l.entries.iter().map(|e| e.book.title.as_str()).collect::<Vec<_>>(), ["Picked Up"]);
            assert_eq!(l.notice.as_deref(), Some("Añadido: Picked Up. No es un EPUB legible: bad.epub."));
        });
        assert!(cx.debug_bounds("tool-add").is_some(), "the library has an add button");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn a_click_picks_a_book_and_a_double_click_opens_it(cx: &mut TestAppContext) {
        let store = store_of(&[("a", Some(3)), ("b", Some(1))]);
        let (lib, cx) = cx.add_window_view(|window, cx| Library::new(store.clone(), window, cx));
        let opened = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen = opened.clone();
        cx.update(|_, cx| cx.subscribe(&lib, move |_, e: &OpenBook, _| seen.borrow_mut().push(e.0.clone())).detach());
        cx.run_until_parked();
        assert_eq!(picked(&lib, cx).as_deref(), Some("a"), "the book to resume starts picked");

        let at = cx.debug_bounds("book-b").expect("b stands on the shelf").center();
        cx.simulate_click(at, Modifiers::none());
        assert_eq!(picked(&lib, cx).as_deref(), Some("b"), "a click picks it");
        assert!(opened.borrow().is_empty(), "and does not open it");

        let down = MouseDownEvent { position: at, button: MouseButton::Left, modifiers: Modifiers::none(), click_count: 2, first_mouse: false };
        let up = MouseUpEvent { position: at, button: MouseButton::Left, modifiers: Modifiers::none(), click_count: 2 };
        cx.simulate_event(down);
        cx.simulate_event(up);
        assert_eq!(*opened.borrow(), vec!["b".to_string()], "a double click opens it");
    }

    #[gpui::test]
    fn a_button_acts_on_its_own_book(cx: &mut TestAppContext) {
        let store = store_of(&[("a", Some(3)), ("b", Some(1))]);
        let (_lib, cx) = cx.add_window_view(|window, cx| Library::new(store.clone(), window, cx));
        let finished = |id: &str| {
            store.borrow().library().unwrap().into_iter().find(|e| e.book.id == id).unwrap().finished_at.is_some()
        };
        cx.run_until_parked();
        let at = cx.debug_bounds("book-b").unwrap().center();
        cx.simulate_click(at, Modifiers::none());
        let button = cx.debug_bounds("pick-finished").expect("the picked book's buttons show under the shelf").center();
        cx.simulate_click(button, Modifiers::none());
        assert!(finished("b") && !finished("a"), "the shelf's button marks the picked book");

        // b is still picked; the band's button is the book to resume's.
        let hero = cx.debug_bounds("hero-finished").unwrap().center();
        cx.simulate_click(hero, Modifiers::none());
        assert!(finished("a"), "the band's button marks the book to resume, whichever is picked");
    }

    #[test]
    fn a_red_cover_tints_the_band_red_and_dark() {
        // Mostly red, with black type and white margins.
        let px = std::iter::repeat_n([200, 30, 25], 60).chain(std::iter::repeat_n([0, 0, 0], 20)).chain(std::iter::repeat_n([255, 255, 255], 20));
        let t = tint(px).expect("a coloured cover has a colour");
        assert!(t.h < 0.03 || t.h > 0.97, "red hue, got {}", t.h);
        assert!((t.l - 0.3).abs() < 1e-3, "dark enough for light text, got {}", t.l);
        assert!((0.25..=0.6).contains(&t.s), "saturation kept in bounds, got {}", t.s);
    }

    #[test]
    fn a_grey_cover_leaves_the_band_plain() {
        let px = (0..100u8).map(|k| [k * 2, k * 2, k * 2]);
        assert_eq!(tint(px), None);
        assert_eq!(tint(std::iter::empty()), None);
    }

    #[test]
    fn a_little_colour_on_a_grey_cover_does_not_tint_it() {
        // One red pixel in a hundred: still a grey cover.
        let px = std::iter::repeat_n([128, 128, 128], 99).chain(std::iter::once([200, 30, 25]));
        assert_eq!(tint(px), None);
    }

    #[test]
    fn thousands_take_a_dot() {
        assert_eq!(thousands(3450), "3.450");
        assert_eq!(thousands(1_234_567), "1.234.567");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(0), "0");
    }

    #[test]
    fn fraction_counts_the_chapter_and_the_part_read() {
        assert!((fraction(&entry("a", Some(4), false)) - 0.45).abs() < 1e-6);
        assert_eq!(fraction(&entry("n", None, false)), 0.0);
    }
}
