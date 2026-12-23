//! The reading view: one page of the current chapter, painted glyph by glyph
//! from the layout, turned with → and ←.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use bl_store::{Progress, Store};

use bl_layout::{Brush, ChapterLayout, PageSize};
use gpui::{
    ScrollHandle,
    App, Bounds, Context, EventEmitter, FocusHandle, Focusable, GlyphId, Hsla, Pixels, Window,
    actions, canvas,
    div, fill, img, point, prelude::*, px, size,
};
use parley::PositionedLayoutItem;

use crate::{
    book::OpenBook,
    fonts::FontMap,
    measure::{Measure, now_ms},
    read_aloud::{Heard, ReadAloud, VoiceSettings, plan},
    stretch::{self, Tracker},
    study_jobs::{Job, StudyJobs},
    toc::{self, OutlineMsg, TocPanel},
};

use crate::theme::look;

mod dictionary;
mod entity_panel;
mod search;
pub(crate) use dictionary::LANGUAGE as DICTIONARY_LANGUAGE;
pub(crate) use search::{MAX as MAX_HITS, card, chapter_name, snippet, snippet_text};
pub use entity_panel::{
    CancelDescription, EntitiesClose, EntitiesDescribe, EntitiesDown, EntitiesEdit, EntitiesFewerMentions, EntitiesLooser,
    EntitiesMoreMentions, EntitiesNext, EntitiesRemove, EntitiesRetype, EntitiesStricter, EntitiesUp, SaveDescription,
    ToggleEntityPanel,
};

actions!(
    reader,
    [
        NextPage,
        PreviousPage,
        Back,
        ToggleVoice,
        ToggleTranscript,
        TakeRest,
        ToggleToc,
        PrepareChapter,
        PrepareBook,
        VoiceNext,
        VoicePrevious,
        VoiceFaster,
        VoiceSlower,
        VoiceQuieter,
        VoiceLouder,
        VoiceStop,
        HighlightHeard,
        WriteNote,
        ToggleHighlightList,
        EndSession,
        LeaveToLibrary,
        StayInBook,
        ConfirmLeaving,
        ToggleEntities,
        ToggleSearch
    ]
);
actions!(search, [SearchUp, SearchDown, SearchOpen, SearchClose]);
actions!(note, [SaveNote, CancelNote]);
actions!(marks, [MarksUp, MarksDown, MarksOpen, MarksDelete, MarksNote, MarksExport, MarksClose]);
actions!(last_page, [FinishBook, FinishAndStudy, KeepReading]);
actions!(toc, [TocUp, TocDown, TocOpen, TocGenerate, TocClose, TocToggleRead, TocToggleSkip]);

/// Height of the transcript strip (four lines) when it is open.
const TRANSCRIPT_H: f32 = 132.0;

/// Asks the app to go back to the library.
pub struct CloseBook;
/// The last page's «Terminado, estudiarlo»: the app opens the study screen.
pub struct StudyFromBook;
/// «Terminar sesión» (`e`): the book closes and the app shows what the
/// session came to, then its exercises.
pub struct SessionEnded(pub crate::session_end::SessionReport);

/// The contents sidebar: open, it takes this much from the page's width.
const TOC_W: f32 = 360.0;
/// A pause this long resumes from the start of the paragraph.
const LONG_PAUSE: std::time::Duration = std::time::Duration::from_secs(20);


/// Chapter, page and the viewport's size (as bits): what `hover_spots` were
/// worked out for.
type SpotsKey = (usize, usize, u32, u32);

pub struct Reader {
    /// Esc pressed once: the choice between ending the session and going
    /// straight to the library is on show.
    leaving: bool,
    /// ⇧E: the book's entities drawn bold in their colours, with what the
    /// legend says (the marks themselves live in the open book), and how many
    /// chapters the detection has finished.
    entities: Option<(crate::entity_marks::Shown, usize)>,
    /// ⇧L: the entities panel, where the contents go.
    entity_panel: Option<entity_panel::EntityPanel>,
    entity_focus: FocusHandle,
    entity_scroll: ScrollHandle,
    focus: FocusHandle,
    book: OpenBook,
    /// The library's id for this book, and the store progress is saved to.
    book_id: String,
    store: Option<Rc<RefCell<Store>>>,
    /// The (chapter, page) last saved, so a repaint saves nothing.
    saved: Option<(usize, usize)>,
    /// The pace in this book, as read at that (chapter, page).
    pace: Option<((usize, usize), Option<f64>)>,
    /// Each chapter's length, counted once there is a pace to use it with.
    chapter_chars: Option<Vec<i64>>,
    title: String,
    chapter: usize,
    page: usize,
    /// When a chapter opens on its last page (paging backwards), the page
    /// index is resolved once its layout exists.
    pending_last_page: bool,
    /// Where to land once the first layout exists: v1's last block.
    pending_anchor: Option<String>,
    fonts: Rc<std::cell::RefCell<FontMap>>,
    /// The page margins the layouts were made for (the theme's).
    margins: (f32, f32, f32),
    viewport: Rc<Cell<(f32, f32)>>,
    /// Read-aloud, when this machine can play audio.
    voice: Option<ReadAloud>,
    voice_settings: Option<VoiceSettings>,
    /// The plan index of the sentence being heard.
    heard: Option<usize>,
    /// The strip at the foot that writes out what the voice is saying (`t`).
    transcript_open: bool,
    /// The voice is producing sound right now (not paused, not waiting for audio).
    sounding: bool,
    /// Reading time, sessions and the sitting (when there is a library to store them in).
    measure: Option<Measure>,
    _measure_loop: Option<gpui::Task<()>>,
    /// The contents panel (`o`), open or not, and its own focus.
    toc: Option<TocPanel>,
    toc_focus: FocusHandle,
    toc_scroll: ScrollHandle,
    /// A generated index being written, and what the panel says about it.
    outline_job: Option<std::sync::mpsc::Receiver<OutlineMsg>>,
    outline_note: Option<String>,
    _outline_poll: Option<gpui::Task<()>>,
    /// Study generation, and which stretch of this chapter the voice finished.
    study: StudyJobs,
    /// Puts the voice's audio on disk ahead of reading (`p`, `P`).
    warmer: Option<std::sync::Arc<bl_voice::Warmer>>,
    /// When the last preparing job's end stops being shown.
    warm_shown_until: Option<std::time::Instant>,
    _warm_poll: Option<gpui::Task<()>>,
    /// Per chapter, (sentences on disk, sentences): read from the disk when
    /// the contents open and after a preparing job, for the dots.
    sections: std::sync::Arc<std::sync::Mutex<SectionMap>>,
    _audio_scan: Option<gpui::Task<()>>,
    /// A job ended with the contents open: read the disk again.
    audio_rescan: bool,
    /// Chapters set aside whole: turning pages and the voice pass over them,
    /// and nothing is prepared or written up for them.
    skipped: std::collections::HashSet<usize>,
    /// Chapters marked read (for the contents).
    /// Stretches marked read and set aside: (chapter, key), `''` the file.
    units_read: std::collections::HashSet<(i64, String)>,
    units_skipped: std::collections::HashSet<(i64, String)>,
    /// The contents entry under the mouse: its chapter's actions show there.
    toc_hover: Option<usize>,
    /// The note being written (`n`): which stretch, and the box.
    note_for: Option<NoteTarget>,
    note_box: gpui::Entity<crate::answer_box::AnswerBox>,
    /// `e` in the entities panel: a description in the reader's words.
    description_box: gpui::Entity<crate::answer_box::AnswerBox>,
    /// The entity under the pointer while entities are drawn: its index in
    /// the shown list, where the pointer is (in the page view), and the
    /// chapter and page it was on.
    hovered: Option<(usize, gpui::Point<Pixels>, usize, usize)>,
    /// Where each drawn mention of the page is, for `hovered`: worked out
    /// once per chapter, page and size.
    hover_spots: Option<(SpotsKey, Vec<(bl_layout::PageRect, usize)>)>,
    /// The book's highlights (⇧H), docked where the contents go.
    marks: Option<MarksList>,
    marks_focus: FocusHandle,
    marks_scroll: ScrollHandle,
    /// The search panel (⌘F), its box and its list.
    search: Option<search::Search>,
    search_box: gpui::Entity<crate::answer_box::AnswerBox>,
    search_scroll: ScrollHandle,
    /// The match Enter went to, lit until a page is turned: (chapter, anchor, range).
    found: Option<(usize, String, std::ops::Range<usize>)>,
    /// The word being defined (right click), its window, and how many have
    /// been asked for.
    lookup: Option<dictionary::Lookup>,
    lookups: u64,
    sources: dictionary::Sources,
    /// Past the last chapter that is not skipped: the book's figures and the
    /// three ways out (v1's last page). `None` while reading.
    last_page: Option<bl_store::reading::BookSummary>,
    last_focus: FocusHandle,
    /// The chapter's highlights (the chapter they were read for).
    highlights: Option<(usize, Vec<bl_store::highlights::Highlight>)>,
    /// Catching sentences: the run of catches, the sentence flashing, and
    /// the sounds (opened at the first catch).
    combo: crate::plugins::catch_sentences::Combo,
    flash: Option<(String, std::ops::Range<usize>)>,
    catch_sounds: Option<crate::sounds::Sounds>,
    /// While the voice is paused, the sentence ← → have moved to: `h`
    /// highlights it.
    pick: Option<usize>,
    /// When the voice was paused (a long pause resumes from the paragraph's start).
    paused_at: Option<std::time::Instant>,
    stretches: Option<Tracker>,
    /// The end-of-stretch card (stretch_moment plugin), while it shows.
    moment: Option<crate::plugins::stretch_moment::Moment>,
    _moment_timer: Option<gpui::Task<()>>,
    finished_stretch: Option<stretch::Stretch>,
    _voice_loop: Option<gpui::Task<()>>,
    /// This session (since the book opened): the stretches heard to their
    /// end, (chapter, key, title), and the paragraphs the voice read,
    /// (chapter, anchor), each once and in order.
    session_stretches: Vec<(i64, String, String)>,
    session_heard: Vec<(usize, String)>,
    session_heard_set: std::collections::HashSet<(usize, String)>,
}

impl EventEmitter<CloseBook> for Reader {}
impl EventEmitter<StudyFromBook> for Reader {}
impl EventEmitter<SessionEnded> for Reader {}

impl Focusable for Reader {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Reader {
    #[allow(clippy::too_many_arguments)] // the window and context are gpui's
    pub fn new(
        book: OpenBook,
        book_id: String,
        store: Option<Rc<RefCell<Store>>>,
        chapter: usize,
        anchor: Option<String>,
        voice: Option<(ReadAloud, VoiceSettings)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (voice, voice_settings) = match voice {
            Some((v, s)) => (Some(v), Some(s)),
            None => (None, None),
        };
        let transcript_open = voice_settings.as_ref().is_some_and(|s| s.transcript_open);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let title = book.epub.meta.title.clone();
        let chapter = chapter.min(book.chapters().saturating_sub(1));
        if let Some(store) = &store {
            let _ = store.borrow().touch_book(&book_id, now_ms());
        }
        let measure = store
            .as_ref()
            .map(|st| Measure::new(st.clone(), book_id.clone(), Default::default()));
        // The measuring clock runs for as long as the book is open, voice or
        // not: a pause has to reset it.
        let measure_loop = measure.as_ref().map(|_| {
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(bl_core::session::TICK_MS as u64))
                        .await;
                    if this.update_in(cx, |r, window, cx| r.measure_tick(window, cx)).is_err() {
                        break;
                    }
                }
            })
        });
        let skipped = store
            .as_ref()
            .and_then(|st| st.borrow().skipped_chapters(&book_id).ok())
            .map(|s| s.into_iter().map(|c| c as usize).collect())
            .unwrap_or_default();
        let search_box = cx.new(|cx| crate::answer_box::AnswerBox::new("Buscar en el libro…", cx).single_line());
        cx.observe_in(&search_box, window, |this, _, window, cx| this.run_search(window, cx)).detach();
        Reader {
            search: None,
            search_box,
            search_scroll: ScrollHandle::new(),
            found: None,
            lookup: None,
            lookups: 0,
            sources: Default::default(),
            focus,
            book,
            book_id,
            store,
            saved: None,
            pace: None,
            chapter_chars: None,
            title,
            chapter,
            page: 0,
            pending_last_page: false,
            pending_anchor: anchor,
            fonts: Rc::default(),
            margins: margins(),
            viewport: Rc::new(Cell::new((0.0, 0.0))),
            voice,
            voice_settings,
            heard: None,
            transcript_open,
            sounding: false,
            measure,
            _measure_loop: measure_loop,
            toc: None,
            toc_focus: cx.focus_handle(),
            last_page: None,
            last_focus: cx.focus_handle(),
            toc_scroll: ScrollHandle::new(),
            outline_job: None,
            outline_note: None,
            _outline_poll: None,
            study: StudyJobs::disabled(),
            warmer: None,
            warm_shown_until: None,
            _warm_poll: None,
            sections: Default::default(),
            _audio_scan: None,
            audio_rescan: false,
            skipped,
            units_read: Default::default(),
            units_skipped: Default::default(),
            toc_hover: None,
            note_for: None,
            note_box: cx.new(|cx| crate::answer_box::AnswerBox::new("Por qué te importa…", cx)),
            description_box: cx.new(|cx| crate::answer_box::AnswerBox::new("Quién o qué es, en tus palabras…", cx)),
            hovered: None,
            hover_spots: None,
            marks: None,
            marks_focus: cx.focus_handle(),
            marks_scroll: ScrollHandle::new(),
            highlights: None,
            combo: Default::default(),
            flash: None,
            catch_sounds: None,
            leaving: false,
            entities: None,
            entity_panel: None,
            entity_focus: cx.focus_handle(),
            entity_scroll: ScrollHandle::new(),
            pick: None,
            paused_at: None,
            stretches: None,
            moment: None,
            _moment_timer: None,
            finished_stretch: None,
            _voice_loop: None,
            session_stretches: Vec::new(),
            session_heard: Vec::new(),
            session_heard_set: Default::default(),
        }
    }

    /// Opens the current chapter at `page` (clamped once the layout exists).
    pub fn go_to_page(&mut self, page: usize) {
        if page > 0 {
            self.page = page;
            self.pending_anchor = None;
        }
    }

    /// The text column for a window of this size: v1's measure (37em) at most.
    fn page_size(&self, window: &Window) -> PageSize {
        let vp = window.viewport_size();
        let side = if self.side_open() { TOC_W } else { 0.0 };
        let (w, h) = (f32::from(vp.width) - side, f32::from(vp.height));
        self.viewport.set((w, h));
        let measure = 37.0 * self.book.reader.font_size;
        let strip = if self.transcript_shown() { TRANSCRIPT_H } else { 0.0 };
        PageSize {
            width: (w - 2.0 * look().margin_side).clamp(200.0, measure),
            height: (h - look().margin_top - look().margin_bottom - strip).max(200.0),
        }
    }

    /// Follows the theme: when its book type or page margins changed, the
    /// chapter is laid out again and the reader stays on the paragraph that
    /// was at the top of the page.
    fn follow_theme(&mut self) {
        let vars = crate::theme::reader_vars();
        if vars == self.book.reader && margins() == self.margins {
            return;
        }
        if self.pending_anchor.is_none()
            && let Some(layout) = self.book.cached(self.chapter)
            && let Some(page) = layout.pages.get(self.page)
        {
            self.pending_anchor = page.lines.iter().find_map(|l| layout.blocks[l.block].anchor.clone());
        }
        self.book.set_reader(vars);
        self.margins = margins();
    }

    fn current(&mut self, window: &Window) -> Arc<ChapterLayout> {
        self.follow_theme();
        let size = self.page_size(window);
        let layout = self.book.layout(self.chapter, size);
        if let Some(anchor) = self.pending_anchor.take() {
            self.page = layout.page_of_anchor(&anchor).unwrap_or(0);
        }
        if self.pending_last_page {
            self.page = layout.pages.len() - 1;
            self.pending_last_page = false;
        }
        self.page = self.page.min(layout.pages.len() - 1);
        layout
    }

    fn next_page(&mut self, _: &NextPage, window: &mut Window, cx: &mut Context<Self>) {
        self.found = None;
        if self.arrow(1, window, cx) {
            return;
        }
        let layout = self.current(window);
        if self.page + 1 < layout.pages.len() {
            self.page += 1;
        } else if let Some(next) = self.next_chapter() {
            self.chapter = next;
            self.page = 0;
        } else {
            self.reach_end(window, cx);
            return;
        }
        if let Some(m) = &mut self.measure {
            m.note_page_turn();
        }
        self.restart_voice_here(window, cx);
        cx.notify();
    }

    /// Turned past the end: the last page, unless the book is already on the
    /// shelf as finished (that reader is looking something up). Nothing is
    /// marked here; the verdict is the reader's.
    fn reach_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = &self.store else { return };
        let Ok(summary) = store.borrow().book_summary(&self.book_id, now_ms()) else { return };
        if summary.finished {
            return;
        }
        if let Some(v) = &mut self.voice {
            v.stop();
        }
        self.last_page = Some(summary);
        window.focus(&self.last_focus, cx);
        cx.notify();
    }

    fn finish_book(&mut self, study: bool, cx: &mut Context<Self>) {
        if let Some(store) = &self.store {
            let _ = store.borrow().set_finished(&self.book_id, true, now_ms());
        }
        self.last_page = None;
        if study {
            cx.emit(StudyFromBook);
        } else {
            cx.emit(CloseBook);
        }
    }

    fn keep_reading(&mut self, _: &KeepReading, window: &mut Window, cx: &mut Context<Self>) {
        self.last_page = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The last page: the book, its figures (a figure with nothing behind it
    /// is left out), three ways out, and confetti that falls once.
    fn last_page_view(&self, s: &bl_store::reading::BookSummary, cx: &mut Context<Self>) -> gpui::AnyElement {
        use gpui::AnimationExt as _;
        let hours = duration(s.active_ms / 60_000);
        let tile = |value: String, label: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap(look().sp(4.0))
                .px(look().sp(18.0))
                .py(look().sp(14.0))
                .rounded(look().r(8.0))
                .bg(look().card)
                .min_w(px(130.0))
                .child(div().text_size(look().fs(26.0)).text_color(look().text).child(value))
                .child(div().text_size(look().fs(12.0)).text_color(look().muted).child(label))
        };
        let mut tiles = div().flex().flex_wrap().justify_center().gap(look().sp(12.0));
        if s.active_ms > 0 {
            tiles = tiles.child(tile(hours, "leyendo"));
        }
        if s.sittings > 0 {
            tiles = tiles.child(tile(s.sittings.to_string(), if s.sittings == 1 { "sentada" } else { "sentadas" }));
        }
        if s.highlights > 0 {
            tiles = tiles.child(tile(s.highlights.to_string(), if s.highlights == 1 { "resaltado" } else { "resaltados" }));
        }
        if s.concepts_due > 0 {
            tiles = tiles.child(tile(s.concepts_due.to_string(), "ideas por repasar"));
        }
        let choice = |id: &'static str, key: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(look().sp(10.0))
                .px(look().sp(16.0))
                .h(px(44.0))
                .rounded(look().r(8.0))
                .border_1()
                .border_color(if primary { look().accent } else { look().rule })
                .when(primary, |d| d.bg(look().accent.alpha(0.16)))
                .text_size(look().fs(14.0))
                .text_color(look().text)
                .cursor_pointer()
                .hover(|d| d.bg(look().tint.alpha(0.08)))
                .child(
                    div()
                        .px(look().sp(6.0))
                        .rounded(look().r(4.0))
                        .border_1()
                        .border_color(look().rule)
                        .text_size(look().fs(12.0))
                        .text_color(look().muted)
                        .child(key),
                )
                .child(label)
        };
        // Twenty pieces in the page's own colours, each falling once.
        let colours = [look().ideas, look().accent, look().done, look().text];
        let confetti = (0..20u32).map(|i| {
            let left = ((i * 37 + 11) % 97) as f32 / 100.0;
            let delay = (i % 5) as u64 * 90;
            // Each piece starts at its own height, so they don't fall as a row.
            let start = ((i * 29) % 23) as f32 / 100.0;
            let (w, h) = (6.0 + (i % 3) as f32 * 2.0, 10.0 + (i % 4) as f32 * 2.0);
            div()
                .absolute()
                .left(gpui::relative(left))
                .top(px(-20.0))
                .w(px(w))
                .h(px(h))
                .rounded(look().r(4.0))
                .bg(colours[(i % 4) as usize])
                .with_animation(
                    ("confetti", i as usize),
                    gpui::Animation::new(std::time::Duration::from_millis(1800 + delay)).with_easing(gpui::ease_out_quint()),
                    // Past the bottom edge and faded out: nothing stays behind.
                    move |d, t| d.top(gpui::relative(-0.05 + t * (1.15 + start))).opacity(1.0 - t),
                )
        });
        div()
            .key_context("LastPage")
            .track_focus(&self.last_focus)
            .on_action(cx.listener(|this, _: &FinishBook, _, cx| this.finish_book(false, cx)))
            .on_action(cx.listener(|this, _: &FinishAndStudy, _, cx| this.finish_book(true, cx)))
            .on_action(cx.listener(Self::keep_reading))
            .absolute()
            .inset_0()
            .bg(look().page)
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(look().sp(28.0))
            .children(confetti)
            .child(div().text_size(look().fs(13.0)).text_color(look().muted).child("Has llegado al final"))
            .child(
                div()
                    .max_w(px(640.0))
                    .text_size(look().fs(34.0))
                    .line_height(look().fs(40.0))
                    .text_color(look().text)
                    .text_center()
                    .child(self.title.clone()),
            )
            .child(tiles)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(look().sp(12.0))
                    .child(
                        choice("finish", "Enter", "Terminado · a la biblioteca", true)
                            .on_click(cx.listener(|this, _, _, cx| this.finish_book(false, cx))),
                    )
                    .when(s.concepts_due > 0, |d| {
                        d.child(
                            choice("finish-study", "s", "Terminado · estudiarlo", false)
                                .on_click(cx.listener(|this, _, _, cx| this.finish_book(true, cx))),
                        )
                    })
                    .child(
                        choice("keep", "Esc", "Seguir leyendo", false)
                            .on_click(cx.listener(|this, _, window, cx| this.keep_reading(&KeepReading, window, cx))),
                    ),
            )
            .child(
                div()
                    .text_size(look().fs(12.0))
                    .text_color(look().muted)
                    .child("Nada se marca hasta que eliges: un libro hojeado hasta el índice no es un libro leído."),
            )
            .into_any_element()
    }

    /// The library's id for the open book.
    pub fn book_id(&self) -> &str {
        &self.book_id
    }

    /// A sidebar (contents or highlights) takes room from the page.
    fn side_open(&self) -> bool {
        self.toc.is_some() || self.marks.is_some() || self.entity_panel.is_some()
    }

    /// `n`: a note on the sentence being heard, or the one ← → chose while
    /// paused; it is highlighted if it was not. The voice reads on.
    fn write_note(&mut self, _: &WriteNote, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = &self.voice else { return };
        if !v.active {
            return;
        }
        let index = if v.is_paused() { self.pick.or(self.heard) } else { self.heard };
        let Some(s) = index.and_then(|i| v.plan.get(i)).cloned() else { return };
        let target = NoteTarget { chapter: self.chapter, anchor: s.anchor, range: s.range, text: s.text };
        self.open_note(target, window, cx);
    }

    fn open_note(&mut self, target: NoteTarget, window: &mut Window, cx: &mut Context<Self>) {
        let existing = self
            .store
            .as_ref()
            .and_then(|st| st.borrow().highlights(&self.book_id, target.chapter as i64).ok())
            .unwrap_or_default()
            .into_iter()
            .find(|h| h.block_id == target.anchor && h.range == target.range)
            .and_then(|h| h.note)
            .unwrap_or_default();
        self.note_box.update(cx, |b, cx| b.set(&existing, cx));
        self.note_for = Some(target);
        let focus = self.note_box.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn save_note(&mut self, _: &SaveNote, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.note_for.take() else { return };
        let note = self.note_box.read(cx).content.clone();
        if let Some(store) = &self.store {
            let _ = store
                .borrow()
                .set_highlight_note(&self.book_id, t.chapter as i64, &t.anchor, &t.range, &t.text, &note, now_ms());
        }
        self.highlights = None;
        self.refresh_marks();
        self.refocus(window, cx);
    }

    fn cancel_note(&mut self, _: &CancelNote, window: &mut Window, cx: &mut Context<Self>) {
        self.note_for = None;
        self.refocus(window, cx);
    }

    /// Back to the list if it is open, else to the page.
    fn refocus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.marks.is_some() {
            window.focus(&self.marks_focus, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// ⇧H: the book's highlights in reading order, in place of the contents.
    pub fn toggle_highlight_list(&mut self, _: &ToggleHighlightList, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.top_anchor(window);
        if self.marks.take().is_some() {
            self.keep_place(top);
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        self.toc = None;
        self.entity_panel = None;
        self.marks = Some(MarksList { items: Vec::new(), selected: 0, notice: None });
        self.refresh_marks();
        // Start on the first highlight at or after where the reader is.
        if let Some(m) = &mut self.marks {
            m.selected = m.items.iter().position(|h| h.chapter_index as usize >= self.chapter).unwrap_or(0);
            self.marks_scroll.scroll_to_item(m.selected);
        }
        self.keep_place(top);
        window.focus(&self.marks_focus, cx);
        cx.notify();
    }

    fn refresh_marks(&mut self) {
        let Some(m) = &mut self.marks else { return };
        m.items = self
            .store
            .as_ref()
            .and_then(|st| st.borrow().book_highlights(&self.book_id).ok())
            .unwrap_or_default();
        m.selected = m.selected.min(m.items.len().saturating_sub(1));
    }

    fn marks_move(&mut self, d: isize, cx: &mut Context<Self>) {
        if let Some(m) = &mut self.marks
            && !m.items.is_empty()
        {
            m.selected = (m.selected as isize + d).clamp(0, m.items.len() as isize - 1) as usize;
            self.marks_scroll.scroll_to_item(m.selected);
            cx.notify();
        }
    }

    /// Enter: to the highlight's place in the book; the list stays open.
    fn marks_open(&mut self, _: &MarksOpen, _: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.marks.as_ref().and_then(|m| m.items.get(m.selected)).cloned() else { return };
        self.chapter = (h.chapter_index.max(0) as usize).min(self.book.chapters().saturating_sub(1));
        self.page = 0;
        self.pending_anchor = Some(h.highlight.block_id.clone());
        cx.notify();
    }

    fn marks_delete(&mut self, _: &MarksDelete, _: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.marks.as_ref().and_then(|m| m.items.get(m.selected)).cloned() else { return };
        if let Some(store) = &self.store {
            let _ = store.borrow().delete_highlight(&h.highlight.id);
        }
        self.highlights = None;
        self.refresh_marks();
        cx.notify();
    }

    fn marks_note(&mut self, _: &MarksNote, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.marks.as_ref().and_then(|m| m.items.get(m.selected)).cloned() else { return };
        let target = NoteTarget {
            chapter: h.chapter_index.max(0) as usize,
            anchor: h.highlight.block_id.clone(),
            range: h.highlight.range.clone(),
            text: h.highlight.text.clone(),
        };
        self.open_note(target, window, cx);
    }

    /// `e`: asks where, and writes the book's highlights there as Markdown.
    fn marks_export(&mut self, _: &MarksExport, window: &mut Window, cx: &mut Context<Self>) {
        if self.marks.as_ref().is_none_or(|m| m.items.is_empty()) {
            return;
        }
        let Some(store) = &self.store else { return };
        let Ok(Some(book)) = store.borrow().book(&self.book_id) else { return };
        let home = std::env::home_dir().unwrap_or_else(std::env::temp_dir);
        let name = crate::export::file_name(&book.title);
        let picked = cx.prompt_for_new_path(&home, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let size = this.page_size(window);
                let Some(store) = &this.store else { return };
                let written = crate::export::document(&store.borrow(), &book, &mut this.book, size)
                    .map_err(|e| e.to_string())
                    .and_then(|text| std::fs::write(&path, text).map_err(|e| e.to_string()));
                if let Some(m) = &mut this.marks {
                    let file = path.file_name().unwrap_or_default().to_string_lossy();
                    m.notice = Some(match written {
                        Ok(()) => format!("Guardado en {file}"),
                        Err(e) => format!("No se pudo guardar: {e}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The highlights list, beside the page.
    fn marks_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let m = self.marks.as_ref()?;
        let rows = m.items.iter().enumerate().map(|(i, h)| {
            let selected = i == m.selected;
            let new_chapter = i == 0 || m.items[i - 1].chapter_index != h.chapter_index;
            div()
                .id(("mark", i))
                .flex_none()
                .flex()
                .flex_col()
                .gap(look().sp(4.0))
                .when(new_chapter, |d| {
                    d.child(
                        div()
                            .pt(px(if i == 0 { 0.0 } else { 10.0 }))
                            .text_size(look().fs(11.0))
                            .text_color(look().muted)
                            .child(format!("Capítulo {}", h.chapter_index + 1)),
                    )
                })
                .child(
                    div()
                        .id(("mark-card", i))
                        .p(look().sp(10.0))
                        .rounded(look().r(6.0))
                        .border_l_2()
                        .border_color(look().ideas)
                        .bg(if selected { look().accent.alpha(0.2) } else { look().tint.alpha(0.03) })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(m) = &mut this.marks {
                                m.selected = i;
                            }
                            this.marks_open(&MarksOpen, window, cx);
                        }))
                        .flex()
                        .flex_col()
                        .gap(look().sp(6.0))
                        .child(
                            div()
                                .text_size(look().fs(13.0))
                                .line_height(look().fs(19.0))
                                .text_color(look().text)
                                .line_clamp(4)
                                .text_ellipsis()
                                .child(h.highlight.text.clone()),
                        )
                        .children(h.highlight.note.clone().map(|n| {
                            div().text_size(look().fs(12.0)).line_height(look().fs(17.0)).text_color(look().ideas).child(n)
                        })),
                )
        });
        Some(
            div()
                .key_context("Marks")
                .track_focus(&self.marks_focus)
                .on_action(cx.listener(|this, _: &MarksUp, _, cx| this.marks_move(-1, cx)))
                .on_action(cx.listener(|this, _: &MarksDown, _, cx| this.marks_move(1, cx)))
                .on_action(cx.listener(Self::marks_open))
                .on_action(cx.listener(Self::marks_delete))
                .on_action(cx.listener(Self::marks_note))
                .on_action(cx.listener(Self::marks_export))
                .on_action(cx.listener(|this, _: &MarksClose, window, cx| {
                    this.toggle_highlight_list(&ToggleHighlightList, window, cx)
                }))
                .on_action(cx.listener(Self::toggle_highlight_list))
                .flex_none()
                .h_full()
                .w(px(TOC_W))
                .bg(look().sunken)
                .border_r_1()
                .border_color(look().rule)
                .p(look().sp(16.0))
                .flex()
                .flex_col()
                .gap(look().sp(10.0))
                .child(
                    div()
                        .text_size(look().fs(16.0))
                        .text_color(look().text)
                        .child(format!("Resaltados · {}", m.items.len())),
                )
                .child(
                    div()
                        .id("marks-list")
                        .track_scroll(&self.marks_scroll)
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(look().sp(8.0))
                        .children(rows)
                        .when(m.items.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(look().fs(13.0))
                                    .text_color(look().muted)
                                    .child("Aún nada. Mientras suena la voz, h resalta la frase y n le pone una nota."),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(look().fs(12.0))
                        .text_color(look().muted)
                        .child("↑ ↓ elegir · Enter ir · n nota · ⌫ quitar · Esc cerrar"),
                )
                .when(!m.items.is_empty(), |d| {
                    d.child(
                        div()
                            .id("marks-export")
                            .text_size(look().fs(13.0))
                            .text_color(look().accent)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                // Not a click on the page underneath.
                                cx.stop_propagation();
                                this.marks_export(&MarksExport, window, cx)
                            }))
                            .child("Exportar a Markdown (e)"),
                    )
                })
                .children(m.notice.clone().map(|n| div().text_size(look().fs(12.0)).text_color(look().muted).child(n)))
                .into_any_element(),
        )
    }

    /// The note box over the page's foot: the sentence, and what the reader
    /// writes about it.
    fn note_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = self.note_for.as_ref()?;
        Some(
            div()
                .key_context("Note")
                .on_action(cx.listener(Self::save_note))
                .on_action(cx.listener(Self::cancel_note))
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(70.0))
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(620.0))
                        .p(look().sp(16.0))
                        .rounded(look().r(8.0))
                        .bg(look().raised)
                        .border_1()
                        .border_color(look().ideas)
                        .flex()
                        .flex_col()
                        .gap(look().sp(10.0))
                        .child(
                            div()
                                .text_size(look().fs(13.0))
                                .line_height(look().fs(19.0))
                                .text_color(look().muted)
                                .line_clamp(2)
                                .text_ellipsis()
                                .child(format!("«{}»", t.text)),
                        )
                        .child(self.note_box.clone())
                        .child(
                            div()
                                .text_size(look().fs(12.0))
                                .text_color(look().muted)
                                .child("Enter guardar · Esc cancelar · la frase queda resaltada"),
                        ),
                )
                .into_any_element(),
        )
    }

    /// (highlights listed, note box open), for tests.
    #[cfg(test)]
    pub fn marks_state(&self) -> (Option<usize>, bool) {
        (self.marks.as_ref().map(|m| m.items.len()), self.note_for.is_some())
    }

    /// The summary on show, for tests.
    #[cfg(test)]
    pub fn last_page_shown(&self) -> bool {
        self.last_page.is_some()
    }

    /// The last page of the last chapter (tests, and `BL_SCREEN=end`).
    pub fn go_to_end(&mut self, window: &Window) {
        self.chapter = self.book.chapters() - 1;
        self.pending_last_page = true;
        self.current(window);
    }

    /// Esc: first the choice (end the session, or the library); Esc again
    /// goes to the library.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        // A click on the page takes the keys from the search box: Esc still closes it.
        if self.search.is_some() {
            self.close_search(window, cx);
            return;
        }
        if self.lookup.take().is_some() {
            cx.notify();
            return;
        }
        if !self.leaving {
            self.leaving = true;
            cx.notify();
            return;
        }
        self.close_book(cx);
    }

    /// `b` while choosing: the book closes and the library shows, no summary.
    fn leave_to_library(&mut self, _: &LeaveToLibrary, _: &mut Window, cx: &mut Context<Self>) {
        if self.leaving {
            self.close_book(cx);
        } else {
            cx.propagate();
        }
    }

    fn close_book(&mut self, cx: &mut Context<Self>) {
        self.leaving = false;
        if let Some(v) = &mut self.voice {
            v.stop();
        }
        if let Some(m) = &mut self.measure {
            m.close();
        }
        self.measure = None;
        cx.emit(CloseBook);
    }

    /// Esc's choice, over the page: end the session (its summary, then its
    /// questions) or go straight to the library.
    fn leaving_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let option = |id: &'static str, label: &'static str, key: &'static str, main: bool| {
            div()
                .id(id)
                .flex()
                .justify_between()
                .gap(look().sp(24.0))
                .px(look().sp(16.0))
                .py(look().sp(10.0))
                .rounded(look().r(6.0))
                .border_1()
                .border_color(if main { look().accent } else { look().rule })
                .when(main, |d| d.bg(look().accent.alpha(0.12)))
                .text_size(look().fs(15.0))
                .text_color(look().text)
                .hover(|d| d.bg(look().tint.alpha(0.06)))
                .cursor_pointer()
                .child(label)
                .child(div().text_color(look().muted).child(key))
        };
        div()
            .id("leaving")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(look().shade.alpha(0.45))
            .occlude()
            .on_click(cx.listener(|this, _, window, cx| this.stay_in_book(&StayInBook, window, cx)))
            .child(
                div()
                    .id("leaving-card")
                    .flex()
                    .flex_col()
                    .gap(look().sp(8.0))
                    .p(look().sp(20.0))
                    .w(px(360.0))
                    .rounded(look().r(10.0))
                    .bg(look().raised)
                    .border_1()
                    .border_color(look().rule)
                    // A click on the card is not a click outside it.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(div().text_size(look().fs(17.0)).text_color(look().text).child("¿Cerrar el libro?"))
                    .child(
                        option("leave-end", "Terminar sesión y repasar", "Enter", true)
                            .on_click(cx.listener(|this, _, window, cx| this.end_session(&EndSession, window, cx))),
                    )
                    .child(
                        option("leave-library", "Ir a la biblioteca", "b · Esc", false)
                            .on_click(cx.listener(|this, _, _, cx| this.close_book(cx))),
                    )
                    .child(
                        option("leave-stay", "Seguir leyendo", "s", false)
                            .on_click(cx.listener(|this, _, window, cx| this.stay_in_book(&StayInBook, window, cx))),
                    ),
            )
    }

    /// «Terminar sesión» (`e`): the book closes as with Esc, and the app is
    /// told what this session read, for its summary and its exercises.
    fn end_session(&mut self, _: &EndSession, _: &mut Window, cx: &mut Context<Self>) {
        self.leaving = false;
        let partial = self.partial_stretch();
        let active_ms = self.measure.as_ref().map_or(0, |m| m.sitting.active_ms);
        if let Some(v) = &mut self.voice {
            v.stop();
        }
        if let Some(m) = &mut self.measure {
            m.close();
        }
        self.measure = None;
        let book_title = self
            .store
            .as_ref()
            .and_then(|s| s.borrow().book(&self.book_id).ok().flatten())
            .map_or_else(|| self.title.clone(), |b| b.title);
        let report = crate::session_end::SessionReport {
            book_id: self.book_id.clone(),
            book_title,
            language: self.book.epub.meta.language.clone(),
            chapters: self.session_chapters(),
            active_ms,
            stretches: self.session_stretches.clone(),
            partial,
            heard_text: self.heard_text(),
        };
        cx.emit(SessionEnded(report));
    }

    /// Enter while choosing: «Terminar sesión».
    fn confirm_leaving(&mut self, _: &ConfirmLeaving, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaving {
            self.end_session(&EndSession, window, cx);
        } else {
            cx.propagate();
        }
    }

    /// `s` (or a click on the page) while choosing: back to the book.
    fn stay_in_book(&mut self, _: &StayInBook, _: &mut Window, cx: &mut Context<Self>) {
        if self.leaving {
            self.leaving = false;
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    /// ⇧E: the book's entities, drawn or put away. The page keeps its place:
    /// bold type moves lines, so the chapter is laid out again.
    fn toggle_entities(&mut self, _: &ToggleEntities, _: &mut Window, cx: &mut Context<Self>) {
        if self.pending_anchor.is_none()
            && let Some(layout) = self.book.cached(self.chapter)
            && let Some(page) = layout.pages.get(self.page)
        {
            self.pending_anchor = page.lines.iter().find_map(|l| layout.blocks[l.block].anchor.clone());
        }
        if self.entities.take().is_some() {
            self.book.set_marks(None);
            self.entity_panel = None;
        } else {
            self.reload_entities();
        }
        cx.notify();
    }

    /// The book's entities read again (opened, or a correction made) and
    /// drawn.
    fn reload_entities(&mut self) {
        self.hover_spots = None;
        self.hovered = None;
        let (mentions, overrides, descriptions, done, labels) = self
            .store
            .as_ref()
            .map(|s| {
                let s = s.borrow();
                let custom = bl_entities::custom_labels(&s).unwrap_or_default();
                let signature = bl_entities::labels_signature(&bl_entities::model_labels(&custom));
                (
                    s.entity_mentions(&self.book_id).unwrap_or_default(),
                    s.entity_overrides(&self.book_id).unwrap_or_default(),
                    s.entity_descriptions(&self.book_id).unwrap_or_default(),
                    s.entity_chapters_done(&self.book_id, bl_entities::model::MODEL_ID, &signature).map_or(0, |d| d.len()),
                    bl_entities::all_kinds(&s).unwrap_or_else(|_| bl_entities::kinds(&custom)),
                )
            })
            .unwrap_or_default();
        let mut shown = crate::entity_marks::build(mentions, overrides, &labels, bl_entities::MIN_MENTIONS);
        shown.kinds = labels;
        shown.descriptions = descriptions;
        self.book.set_marks(Some(std::mem::take(&mut shown.marks)));
        self.entities = Some((shown, done));
    }

    /// The legend under the page while entities are drawn: each kind in its
    /// colour with how many there are, then what is not drawn and why.
    fn entity_legend(&self) -> Option<impl IntoElement> {
        let (shown, done) = self.entities.as_ref()?;
        let total = self.book.chapters();
        let mut row = div()
            .absolute()
            .left(px(16.0))
            .right(px(16.0))
            .bottom(px(40.0))
            .flex()
            .justify_center()
            .gap(look().sp(14.0))
            .whitespace_nowrap()
            .text_size(look().fs(12.0))
            .text_color(look().muted);
        if *done == 0 {
            return Some(row.child(format!(
                "Entidades: este libro aún no se ha procesado{} · ⇧E cierra",
                crate::tray_note(" (el progreso", ")")
            )));
        }
        for (k, label) in shown.kinds.iter().enumerate() {
            row = row.child(
                div()
                    .flex()
                    .gap(look().sp(4.0))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(look().entity(k as u8))
                            .child(label.name.to_string()),
                    )
                    .child(shown.counts.get(k).copied().unwrap_or(0).to_string()),
            );
        }
        let mut tail = format!("· {} bajo el umbral", shown.hidden);
        if *done < total {
            tail += &format!(" · {done} de {total} capítulos procesados");
        }
        tail += " · ⇧E cierra";
        Some(row.child(tail))
    }

    /// The entities on show, for tests: (drawn per kind, hidden).
    #[cfg(test)]
    pub fn entities_shown(&self) -> Option<(Vec<usize>, usize)> {
        self.entities.as_ref().map(|(s, _)| (s.counts.clone(), s.hidden))
    }

    /// Whether the end-or-library choice is on show, for tests.
    #[cfg(test)]
    pub fn leaving_shown(&self) -> bool {
        self.leaving
    }

    /// The chapters the voice read in this session, in the order it did.
    fn session_chapters(&self) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for (c, _) in &self.session_heard {
            if !out.contains(c) {
                out.push(*c);
            }
        }
        out
    }

    /// The paragraphs the voice read in this session, in book order within
    /// each chapter, as text.
    fn heard_text(&self) -> String {
        let mut out: Vec<String> = Vec::new();
        for ch in self.session_chapters() {
            let Ok(chapter) = self.book.epub.chapter(ch) else { continue };
            for b in bl_epub::blocks(&chapter.body) {
                let text = b.text.trim();
                if !text.is_empty() && self.session_heard_set.contains(&(ch, b.anchor_id)) {
                    out.push(text.to_string());
                }
            }
        }
        out.join("\n\n")
    }

    #[cfg(test)]
    pub fn heard_text_now(&self) -> String {
        self.heard_text()
    }

    /// The stretch the voice is in, when this session heard only part of
    /// it: its title and how much (%).
    fn partial_stretch(&self) -> Option<(String, u32)> {
        let t = self.stretches.as_ref().filter(|t| t.chapter == self.chapter)?;
        let anchor = &self.voice.as_ref()?.plan.get(self.heard?)?.anchor;
        let (u, frac) = t.progress(anchor)?;
        let s = t.stretches.get(u)?;
        let finished = self.session_stretches.iter().any(|(c, k, _)| *c == self.chapter as i64 && *k == s.key);
        if frac <= 0.0 || f64::from(frac) >= stretch::END_RATIO || finished {
            return None;
        }
        Some((s.title.clone(), (frac * 100.0).round() as u32))
    }

    /// A paragraph the voice read and a stretch it finished, as the session
    /// counts them (tests).
    #[cfg(test)]
    pub fn note_session(&mut self, chapter: usize, anchor: Option<&str>, finished: Option<(&str, &str)>) {
        if let Some(anchor) = anchor
            && self.session_heard_set.insert((chapter, anchor.to_string()))
        {
            self.session_heard.push((chapter, anchor.to_string()));
        }
        if let Some((key, title)) = finished {
            self.session_stretches.push((chapter as i64, key.into(), title.into()));
        }
    }

    /// One beat of the measuring clock (every 5 s while the book is open).
    fn measure_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.sounding && self.voice.as_ref().is_some_and(|v| v.active && !v.is_paused());
        let layout = self.current(window);
        let visible: Vec<String> = layout.pages[self.page]
            .lines
            .iter()
            .filter_map(|l| layout.blocks[l.block].anchor.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let chapter = self.chapter;
        let epub = &self.book.epub;
        let Some(m) = &mut self.measure else { return };
        let was_resting = m.sitting.phase == bl_core::sitting::Phase::Rest;
        m.tick(now_ms(), active, chapter as i64, visible, || {
            epub.chapter(chapter)
                .map(|ch| {
                    bl_epub::blocks(&ch.body)
                        .into_iter()
                        .map(|b| {
                            let n = b.text_len() as i64;
                            (b.anchor_id, n)
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        // A rest that just ran out resumes the voice it paused.
        if was_resting && m.sitting.phase == bl_core::sitting::Phase::RestDone {
            let resume = m.sitting.paused_voice;
            m.sitting.resume();
            if resume && let Some(v) = &mut self.voice && v.is_paused() {
                v.toggle_pause();
            }
        }
        cx.notify();
    }

    /// `o`: the contents panel, with the entry the reader is in selected.
    /// The first paragraph on the page, so the reading place survives the
    /// page being laid out again at another width.
    fn top_anchor(&mut self, window: &Window) -> Option<String> {
        let layout = self.current(window);
        layout.pages[self.page]
            .lines
            .iter()
            .find_map(|l| layout.blocks[l.block].anchor.clone())
    }

    /// The sidebar opened or closed: the page narrows or widens and keeps
    /// its place.
    fn keep_place(&mut self, top: Option<String>) {
        if top.is_some() {
            self.pending_anchor = top;
        }
    }

    pub fn toggle_toc(&mut self, _: &ToggleToc, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.top_anchor(window);
        if self.toc.take().is_some() {
            self.keep_place(top);
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        self.marks = None;
        self.entity_panel = None;
        let Some(store) = &self.store else { return };
        let mut panel = toc::panel(&store.borrow(), &self.book_id, &self.book.epub);
        panel.selected = toc::current_in(&self.book.epub, &panel.items, self.chapter, top.as_deref()).unwrap_or(0);
        self.toc_scroll.scroll_to_item(panel.selected);
        self.toc = Some(panel);
        self.keep_place(top);
        self.reload_marks();
        window.focus(&self.toc_focus, cx);
        self.scan_audio(window, cx);
        cx.notify();
    }

    /// Which chapters are read and which are set aside, from the store.
    fn reload_marks(&mut self) {
        let Some(store) = &self.store else { return };
        let store = store.borrow();
        self.units_read = store.units_read(&self.book_id).unwrap_or_default();
        self.units_skipped = store.units_skipped(&self.book_id).unwrap_or_default();
        drop(store);
        // A chapter is passed over when it is skipped whole, or every one of
        // its sections is.
        let map = self.sections.lock().unwrap();
        let mut skipped: std::collections::HashSet<usize> = self
            .units_skipped
            .iter()
            .filter(|(_, k)| k.is_empty())
            .map(|(c, _)| *c as usize)
            .collect();
        for (&ch, secs) in &map.chapters {
            if !secs.is_empty() && secs.iter().all(|s| self.units_skipped.contains(&(ch as i64, s.section.key.clone()))) {
                skipped.insert(ch);
            }
        }
        drop(map);
        self.skipped = skipped;
    }

    fn section_read(&self, ch: usize, key: &str) -> bool {
        self.units_read.contains(&(ch as i64, String::new())) || self.units_read.contains(&(ch as i64, key.to_string()))
    }

    fn section_skipped(&self, ch: usize, key: &str) -> bool {
        self.units_skipped.contains(&(ch as i64, String::new()))
            || self.units_skipped.contains(&(ch as i64, key.to_string()))
    }

    /// This chapter's part of the generated index, for its sections.
    fn generated_of(&self, ch: usize) -> Vec<(String, String)> {
        self.store
            .as_ref()
            .and_then(|s| s.borrow().outline(&self.book_id).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e.chapter_index == ch as i64)
            .map(|e| (e.anchor_id, e.label))
            .collect()
    }

    /// A chapter's sections: from the scan when it has them, else read now.
    fn chapter_sections(&self, ch: usize) -> Vec<stretch::Section> {
        if let Some(secs) = self.sections.lock().unwrap().chapters.get(&ch) {
            return secs.iter().map(|s| s.section.clone()).collect();
        }
        stretch::sections_of(&self.book.epub, ch, self.generated_of(ch))
    }

    /// The (chapter, section) of a contents entry.
    fn item_section(&self, i: usize) -> Option<(usize, usize)> {
        if let Some(found) = self.sections.lock().unwrap().items.get(i).copied().flatten() {
            return Some(found);
        }
        let item = self.toc.as_ref()?.items.get(i)?.clone();
        let anchor = toc::target_anchor(&self.book.epub, &item);
        let secs = self.chapter_sections(item.chapter);
        (!secs.is_empty()).then(|| (item.chapter, stretch::section_of_anchor(&secs, anchor.as_deref())))
    }


    /// `l`: the selected entry's chapter read, or not read any more.
    fn toc_toggle_read(&mut self, _: &TocToggleRead, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.toc.as_ref().map(|p| p.selected);
        if let Some((ch, idx)) = selected.and_then(|i| self.item_section(i)) {
            self.toggle_read_at(ch, idx, cx);
        }
    }

    /// A section read, or not read any more (the contents' hover button too).
    fn toggle_read_at(&mut self, ch: usize, idx: usize, cx: &mut Context<Self>) {
        let secs = self.chapter_sections(ch);
        let Some(sec) = secs.get(idx) else { return };
        let Some(store) = self.store.clone() else { return };
        let keys: Vec<String> = secs.iter().map(|s| s.key.clone()).collect();
        let read = self.section_read(ch, &sec.key);
        let _ = store.borrow().set_unit_read(&self.book_id, ch as i64, &sec.key, !read, &keys, now_ms());
        self.reload_marks();
        cx.notify();
    }

    /// `s`: the selected entry's section set aside, or taken back.
    fn toc_toggle_skip(&mut self, _: &TocToggleSkip, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.toc.as_ref().map(|p| p.selected);
        if let Some((ch, idx)) = selected.and_then(|i| self.item_section(i)) {
            self.toggle_skip_at(ch, idx, cx);
        }
    }

    /// A section set aside, or taken back (the contents' hover button too),
    /// with its length so the book's total can leave it out (v1's rule).
    fn toggle_skip_at(&mut self, ch: usize, idx: usize, cx: &mut Context<Self>) {
        let secs = self.chapter_sections(ch);
        let Some(sec) = secs.get(idx) else { return };
        let Some(store) = self.store.clone() else { return };
        let others: Vec<(String, i64)> = secs.iter().map(|s| (s.key.clone(), s.chars)).collect();
        let skipped = self.section_skipped(ch, &sec.key);
        let _ = store
            .borrow()
            .set_unit_skipped(&self.book_id, ch as i64, &sec.key, !skipped, &others, sec.chars, now_ms());
        self.reload_marks();
        cx.notify();
    }

    /// Reads, on a thread, each chapter's sections, how much of each one's
    /// audio is on disk, and which section each contents entry falls in.
    fn scan_audio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(warmer), Some(settings), Some(store)) =
            (self.warmer.clone(), self.voice_settings.clone(), self.store.clone())
        else {
            return;
        };
        let Ok(Some(book)) = store.borrow().book(&self.book_id) else { return };
        let mut generated: std::collections::HashMap<usize, Vec<(String, String)>> = Default::default();
        for e in store.borrow().outline(&self.book_id).unwrap_or_default() {
            generated.entry(e.chapter_index.max(0) as usize).or_default().push((e.anchor_id, e.label));
        }
        let items: Vec<toc::TocItem> = self.toc.as_ref().map(|p| p.items.clone()).unwrap_or_default();
        let map = self.sections.clone();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished = done.clone();
        std::thread::spawn(move || {
            if let Ok(epub) = bl_epub::Epub::open(&book.file_path) {
                let lang = epub.meta.language.clone();
                for i in 0..epub.spine.len() {
                    let secs = stretch::sections_of(&epub, i, generated.get(&i).cloned().unwrap_or_default());
                    let Ok(chapter) = epub.chapter(i) else { continue };
                    let sentences = plan(&chapter, &settings, &lang);
                    let audio: Vec<SectionAudio> = secs
                        .into_iter()
                        .map(|section| {
                            let keys: std::collections::HashSet<_> = sentences
                                .iter()
                                .filter(|s| section.anchors.contains(&s.anchor))
                                .map(|s| &s.key)
                                .collect();
                            let on_disk = keys.iter().filter(|k| warmer.on_disk(k)).count();
                            SectionAudio { section, on_disk, total: keys.len() }
                        })
                        .collect();
                    map.lock().unwrap().chapters.insert(i, audio);
                }
                // Each contents entry's section, now that the chapters are known.
                let found: Vec<Option<(usize, usize)>> = items
                    .iter()
                    .map(|item| {
                        let m = map.lock().unwrap();
                        let secs = m.chapters.get(&item.chapter)?;
                        let sections: Vec<stretch::Section> = secs.iter().map(|s| s.section.clone()).collect();
                        let anchor = toc::target_anchor(&epub, item);
                        Some((item.chapter, stretch::section_of_anchor(&sections, anchor.as_deref())))
                    })
                    .collect();
                map.lock().unwrap().items = found;
            }
            finished.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        self._audio_scan = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                let over = done.load(std::sync::atomic::Ordering::Relaxed);
                let gone = this
                    .update(cx, |r, cx| {
                        if over {
                            // All sections known: a chapter skipped section by
                            // section is now passed over too.
                            r.reload_marks();
                        }
                        cx.notify();
                    })
                    .is_err();
                if gone || over {
                    break;
                }
            }
        }));
    }

    /// A section's audio for its dot: the disk, raised by a running job.
    fn section_audio(&self, ch: usize, idx: usize, live: Option<&bl_voice::WarmStatus>) -> Option<(usize, usize)> {
        let seen = self
            .sections
            .lock()
            .unwrap()
            .chapters
            .get(&ch)
            .and_then(|v| v.get(idx))
            .map(|s| (s.on_disk, s.total));
        let job = live.and_then(|s| s.groups.get(&group_of(ch, idx)).copied());
        match (seen, job) {
            (Some((d, t)), Some((ld, lt))) => Some((d.max(ld), t.max(lt))),
            (a, b) => a.or(b),
        }
    }

    fn toc_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.toc
            && !p.items.is_empty()
        {
            p.selected = (p.selected as isize + delta).clamp(0, p.items.len() as isize - 1) as usize;
            self.toc_scroll.scroll_to_item(p.selected);
            cx.notify();
        }
    }

    fn toc_open(&mut self, _: &TocOpen, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.toc.take() else { return };
        if let Some(item) = p.items.get(p.selected) {
            self.chapter = item.chapter.min(self.book.chapters().saturating_sub(1));
            self.page = 0;
            self.pending_anchor = toc::target_anchor(&self.book.epub, item);
            self.restart_voice_here(window, cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn toc_close(&mut self, _: &TocClose, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.top_anchor(window);
        self.toc = None;
        self.keep_place(top);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// `g` in the panel: write this book's index with Claude, in the
    /// background. The book's own contents stay until a good one is stored.
    fn toc_generate(&mut self, _: &TocGenerate, window: &mut Window, cx: &mut Context<Self>) {
        if self.outline_job.is_some() {
            return;
        }
        let Some(store) = &self.store else { return };
        let st = store.borrow();
        let (Some(db), Ok(Some(book))) = (st.path(), st.book(&self.book_id)) else { return };
        let model = st.setting("anthropicModel").ok().flatten().map(|m| m.trim_matches('"').to_string());
        drop(st);
        self.outline_job = Some(toc::generate_in_background(
            db,
            self.book_id.clone(),
            book.file_path.clone(),
            book.title.clone(),
            book.language.clone().unwrap_or_default(),
            model,
        ));
        self.outline_note = Some("escribiendo el índice…".into());
        self._outline_poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                let keep = this.update_in(cx, |r, window, cx| r.outline_poll(window, cx)).unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn outline_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(rx) = &self.outline_job else { return false };
        let mut done = None;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                OutlineMsg::Progress(d, t) => self.outline_note = Some(format!("escribiendo el índice… {d} de {t}")),
                OutlineMsg::Done(r) => done = Some(r),
            }
        }
        cx.notify();
        let Some(result) = done else { return true };
        self.outline_job = None;
        self.outline_note = Some(match result {
            Ok(n) => format!("índice escrito: {n} entradas"),
            Err(e) => format!("no se pudo escribir el índice: {e}"),
        });
        // Show the new index if the panel is open.
        if self.toc.is_some() {
            self.toc = None;
            self.toggle_toc(&ToggleToc, window, cx);
        }
        false
    }

    /// `d`: take the rest the sitting has earned (pauses the voice; it comes
    /// back when the rest ends). Pressing it again ends the rest early.
    fn take_rest(&mut self, _: &TakeRest, _: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &mut self.measure else { return };
        match m.sitting.phase {
            bl_core::sitting::Phase::Running => {
                let paused = match &mut self.voice {
                    Some(v) if v.active && !v.is_paused() => {
                        v.toggle_pause();
                        true
                    }
                    _ => false,
                };
                let config = m.config;
                m.sitting.start_rest(&config, now_ms(), paused);
            }
            bl_core::sitting::Phase::Rest => m.sitting.skip_rest(),
            _ => {}
        }
        cx.notify();
    }

    /// Saves where the reader is: the chapter, and the paragraph at the top of
    /// the page (v1's `progress` row: anchor + how far through the chapter).
    fn save_progress(&mut self, layout: &ChapterLayout) {
        let Some(store) = &self.store else { return };
        if self.saved == Some((self.chapter, self.page)) {
            return;
        }
        let block_id = layout.pages[self.page]
            .lines
            .iter()
            .find_map(|l| layout.blocks[l.block].anchor.clone());
        let progress = Progress {
            chapter_index: self.chapter as i64,
            block_id,
            ratio: self.page as f64 / layout.pages.len().max(1) as f64,
            updated_at: now_ms(),
        };
        if store.borrow().set_progress(&self.book_id, &progress).is_ok() {
            self.saved = Some((self.chapter, self.page));
        }
    }

    /// The footer's "time left", or `None` while there is no pace to go on.
    /// The pace is read again when the page turns.
    fn time_left(&mut self, pages: usize) -> Option<String> {
        let at = (self.chapter, self.page);
        if self.pace.is_none_or(|(was, _)| was != at) {
            let sessions = self.store.as_ref()?.borrow().session_rows().ok()?;
            self.pace = Some((at, bl_core::stats::book_pace(&sessions, &self.book_id)));
        }
        let pace = self.pace?.1?;
        let epub = &self.book.epub;
        let chapters = self.chapter_chars.get_or_insert_with(|| crate::stats_view::chapter_chars(epub));
        let (chapter, book) = bl_core::stats::chars_left(chapters, &self.skipped, self.chapter, self.page, pages);
        // Rounded up: "0 min" left with a page still to read would be wrong.
        let minutes = |chars| duration((bl_core::stats::reading_ms(chars, pace) / 60_000.0).ceil() as i64);
        Some(format!("Quedan {} del capítulo · {} del libro", minutes(chapter), minutes(book)))
    }

    /// The footer's "time left" as drawn (tests).
    #[cfg(test)]
    pub fn time_left_shown(&mut self, window: &Window) -> Option<String> {
        let pages = self.current(window).pages.len();
        self.time_left(pages)
    }

    /// The next chapter not set aside.
    fn next_chapter(&self) -> Option<usize> {
        (self.chapter + 1..self.book.chapters()).find(|c| !self.skipped.contains(c))
    }

    fn previous_page(&mut self, _: &PreviousPage, window: &mut Window, cx: &mut Context<Self>) {
        self.found = None;
        if self.arrow(-1, window, cx) {
            return;
        }
        if self.page > 0 {
            self.page -= 1;
        } else if let Some(previous) = (0..self.chapter).rev().find(|c| !self.skipped.contains(c)) {
            self.chapter = previous;
            self.pending_last_page = true;
        }
        self.restart_voice_here(window, cx);
        cx.notify();
    }

    /// The transcript shows while the voice is reading and the reader wants it.
    fn transcript_shown(&self) -> bool {
        self.transcript_open && self.voice.as_ref().is_some_and(|v| v.active)
    }

    fn toggle_transcript(&mut self, _: &ToggleTranscript, _: &mut Window, cx: &mut Context<Self>) {
        self.transcript_open = !self.transcript_open;
        cx.notify();
    }

    /// Reads from sentence `index` of the current plan (a click in the transcript).
    fn read_from(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.voice {
            let plan = v.plan.clone();
            v.start(plan, index);
            self.heard = Some(index);
            cx.notify();
        }
    }

    /// Space: start reading at the top of this page, or pause / resume.
    fn toggle_voice(&mut self, _: &ToggleVoice, window: &mut Window, cx: &mut Context<Self>) {
        let Some(voice) = &mut self.voice else { return };
        if voice.active {
            if voice.is_paused() {
                // After a long pause, from the start of the paragraph, to pick
                // the thread up again.
                let long = self.paused_at.is_some_and(|t| t.elapsed() >= LONG_PAUSE);
                self.paused_at = None;
                self.pick = None;
                if long && let Some(h) = self.heard {
                    let anchor = &voice.plan[h].anchor;
                    let start = (0..=h).rev().take_while(|&i| &voice.plan[i].anchor == anchor).last().unwrap_or(h);
                    self.read_from(start, cx);
                    return;
                }
            } else {
                self.paused_at = Some(std::time::Instant::now());
                self.pick = self.heard;
            }
            voice.toggle_pause();
            cx.notify();
            return;
        }
        self.start_voice_at_page(window, cx);
    }

    /// ← → while the voice is on: reading, the sentence before or after (it
    /// is read again); paused, the sentence `h` will highlight. Otherwise the
    /// arrows turn pages.
    fn arrow(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(v) = &self.voice else { return false };
        if !v.active || v.plan.is_empty() {
            return false;
        }
        if v.is_paused() {
            let from = self.pick.or(self.heard).unwrap_or(0) as isize + delta;
            // Past the chapter's first or last sentence: the page turns, as
            // without the voice, instead of the arrow doing nothing.
            if from < 0 || from >= v.plan.len() as isize {
                return false;
            }
            self.pick = Some(from as usize);
            cx.notify();
            true
        } else {
            self.voice_step(delta, window, cx)
        }
    }

    /// `h`: the sentence being heard, or while paused the one ← → chose,
    /// highlighted or taken back. A mistake is ← then `h` again.
    fn highlight_heard(&mut self, _: &HighlightHeard, _: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = &self.voice else { return };
        if !v.active {
            return;
        }
        let index = if v.is_paused() { self.pick.or(self.heard) } else { self.heard };
        let Some(s) = index.and_then(|i| v.plan.get(i)).cloned() else { return };
        self.toggle_highlight(&s.anchor, &s.range, &s.text, cx);
    }

    /// Whether a just-caught sentence is flashing (for tests).
    #[cfg(test)]
    pub fn flashing(&self) -> bool {
        self.flash.is_some()
    }

    fn toggle_highlight(&mut self, anchor: &str, range: &std::ops::Range<usize>, text: &str, cx: &mut Context<Self>) {
        let Some(store) = &self.store else { return };
        let caught = store.borrow().toggle_highlight(&self.book_id, self.chapter as i64, anchor, range, text, now_ms());
        self.highlights = None;
        if let Ok(caught) = caught {
            self.celebrate(caught, anchor, range, cx);
        }
        cx.notify();
    }

    /// The catch_sentences plugin: a coin (higher in a run) and a flash on a
    /// new highlight, a tick when one is taken back. The voice goes on.
    fn celebrate(&mut self, caught: bool, anchor: &str, range: &std::ops::Range<usize>, cx: &mut Context<Self>) {
        use crate::plugins::catch_sentences as cs;
        use crate::sounds::{Cue, Sounds};
        let Some(store) = &self.store else { return };
        if !crate::plugins::on(&store.borrow(), cs::MANIFEST.id) {
            return;
        }
        // Tests stay silent.
        let volume = if cfg!(test) { 0.0 } else { std::env::var("BL_VOLUME").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0) };
        let sounds = self.catch_sounds.get_or_insert_with(|| Sounds::new(volume));
        if !caught {
            sounds.play(Cue::Release);
            return;
        }
        let speed = self.combo.catch(std::time::Instant::now());
        sounds.play_at(Cue::Catch, speed);
        let lit = (anchor.to_string(), range.clone());
        self.flash = Some(lit.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(cs::FLASH).await;
            let _ = this.update(cx, |r, cx| {
                if r.flash.as_ref() == Some(&lit) {
                    r.flash = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// This chapter's highlights, read again after a change or a new chapter.
    fn chapter_highlights(&mut self) -> &[bl_store::highlights::Highlight] {
        if self.highlights.as_ref().is_none_or(|(c, _)| *c != self.chapter) {
            let list = self
                .store
                .as_ref()
                .and_then(|s| s.borrow().highlights(&self.book_id, self.chapter as i64).ok())
                .unwrap_or_default();
            self.highlights = Some((self.chapter, list));
        }
        &self.highlights.as_ref().expect("just set").1
    }

    /// A click on the page: the sentence under it, highlighted or taken back.
    fn click_page(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // A click elsewhere only closes the definition.
        if self.lookup.take().is_some() {
            cx.notify();
            return;
        }
        let layout = self.current(window);
        let (vw, _) = self.viewport.get();
        let left = ((vw - layout.page.width) / 2.0).max(look().margin_side);
        let side = if self.side_open() { TOC_W } else { 0.0 };
        let (x, y) = (f32::from(position.x) - side - left, f32::from(position.y) - look().margin_top);
        let Ok(chapter) = self.book.epub.chapter(self.chapter) else { return };
        for (el, block) in bl_epub::anchors::blocks_with_elements(&chapter.body) {
            let pre = el.local_name().eq_ignore_ascii_case("pre");
            for u in bl_core::speech::utterances(&block.text, pre) {
                let hit = layout.anchor_rects(&block.anchor_id, &u.range).iter().any(|r| {
                    r.page == self.page && x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height
                });
                if hit {
                    let anchor = block.anchor_id.clone();
                    self.toggle_highlight(&anchor, &u.range, &u.text, cx);
                    return;
                }
            }
        }
    }

    /// The pointer over the page: which drawn entity it is on, if any, for
    /// the tooltip.
    fn hover_page(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.hovered.map(|h| h.0);
        self.hovered = None;
        if self.entities.is_some() && !self.leaving {
            let layout = self.current(window);
            let (vw, vh) = self.viewport.get();
            let left = ((vw - layout.page.width) / 2.0).max(look().margin_side);
            let side = if self.side_open() { TOC_W } else { 0.0 };
            let key = (self.chapter, self.page, vw.to_bits(), vh.to_bits());
            if self.hover_spots.as_ref().is_none_or(|(k, _)| *k != key) {
                let mut spots = Vec::new();
                if let Some((shown, _)) = &self.entities {
                    for (i, e) in shown.entities.iter().enumerate().filter(|(_, e)| e.hidden.is_none()) {
                        for &m in &e.mentions {
                            let m = &shown.mentions[m];
                            if m.chapter_index != self.chapter as i64 || m.start >= m.end {
                                continue;
                            }
                            let range = m.start as usize..m.end as usize;
                            spots.extend(
                                layout.anchor_rects(&m.block_id, &range).into_iter().filter(|r| r.page == self.page).map(|r| (r, i)),
                            );
                        }
                    }
                }
                self.hover_spots = Some((key, spots));
            }
            let (x, y) = (f32::from(position.x) - side - left, f32::from(position.y) - look().margin_top);
            if let Some((_, spots)) = &self.hover_spots
                && let Some(&(_, i)) =
                    spots.iter().find(|(r, _)| x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height)
            {
                let at = gpui::point(position.x - px(side), position.y);
                self.hovered = Some((i, at, self.chapter, self.page));
            }
        }
        if self.hovered.map(|h| h.0) != before || self.hovered.is_some() {
            cx.notify();
        }
    }

    /// Puts the pointer on the first drawn mention of the page and gives the
    /// entity the tooltip names, for tests.
    #[cfg(test)]
    pub fn hover_first_mention(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        self.hover_page(gpui::point(px(0.0), px(0.0)), window, cx);
        let (_, spots) = self.hover_spots.as_ref()?;
        let r = spots.first()?.0;
        let layout = self.current(window);
        let (vw, _) = self.viewport.get();
        let left = ((vw - layout.page.width) / 2.0).max(look().margin_side);
        let side = if self.side_open() { TOC_W } else { 0.0 };
        let at = gpui::point(px(side + left + r.x + r.width / 2.0), px(look().margin_top + r.y + r.height / 2.0));
        self.hover_page(at, window, cx);
        let (i, ..) = self.hovered?;
        self.entity_tooltip()?;
        Some(self.entities.as_ref()?.0.entities[i].name.clone())
    }

    /// Over a drawn entity: its name, kind, mentions and description.
    fn entity_tooltip(&self) -> Option<impl IntoElement> {
        let (i, at, chapter, page) = self.hovered?;
        if (chapter, page) != (self.chapter, self.page) {
            return None;
        }
        let (shown, _) = self.entities.as_ref()?;
        let e = shown.entities.get(i)?;
        let kind = shown.kinds.iter().position(|l| l.key == e.label)?;
        const W: f32 = 320.0;
        let (vw, _) = self.viewport.get();
        let side = if self.side_open() { TOC_W } else { 0.0 };
        let x = f32::from(at.x);
        let left = if x + 16.0 + W > vw - side { (x - 16.0 - W).max(8.0) } else { x + 16.0 };
        let description = shown.descriptions.get(&e.key);
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(at.y + px(20.0))
                .w(px(W))
                .p(look().sp(12.0))
                .rounded(look().r(8.0))
                .bg(look().card)
                .border_1()
                .border_color(look().rule)
                .shadow_md()
                .flex()
                .flex_col()
                .gap(look().sp(4.0))
                .child(
                    div()
                        .text_size(look().fs(15.0))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(look().entity(kind as u8))
                        .child(e.name.clone()),
                )
                .child(
                    div()
                        .text_size(look().fs(12.0))
                        .text_color(look().muted)
                        .child(format!("{} · {} menciones", shown.kinds[kind].name, e.mentions.len())),
                )
                .child(match description {
                    Some(d) => div().text_size(look().fs(13.0)).line_height(look().fs(19.0)).text_color(look().text).child(d.clone()),
                    None => div()
                        .text_size(look().fs(12.0))
                        .text_color(look().faint)
                        .child("Sin descripción todavía: ⇧L, y d la pide o e la escribes."),
                }),
        )
    }

    /// `j` / `k`: the next or previous sentence while the voice reads.
    /// The voice bar's ⏮ ⏭ and their keys: a sentence back or on, or the
    /// page when the voice has none to step from.
    fn step_or_turn(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice_step(delta, window, cx) {
            return;
        }
        if delta > 0 {
            self.next_page(&NextPage, window, cx);
        } else {
            self.previous_page(&PreviousPage, window, cx);
        }
    }

    /// False when the voice has no sentence to step from yet: the arrow
    /// turns the page instead.
    fn voice_step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (Some(v), Some(h)) = (&self.voice, self.heard) else { return false };
        if !v.active || v.plan.is_empty() {
            return false;
        }
        // Past the chapter's last sentence: on to the next chapter, read from
        // its start, the page following (as when the voice gets there itself);
        // past the book's last, its last page.
        if delta > 0 && h + 1 >= v.plan.len() {
            if let Some(next) = self.next_chapter() {
                self.chapter = next;
                self.page = 0;
                self.start_voice_at_page(window, cx);
            } else {
                self.reach_end(window, cx);
            }
            return true;
        }
        // Before the chapter's first sentence: back to the previous chapter
        // not skipped that has something to read, from its last sentence.
        if delta < 0 && h == 0 {
            let earlier: Vec<usize> = (0..self.chapter).rev().filter(|c| !self.skipped.contains(c)).collect();
            for previous in earlier {
                let Some(sentences) = self.voice_sentences(previous) else { return true };
                if sentences.is_empty() {
                    continue;
                }
                let from = sentences.len() - 1;
                self.chapter = previous;
                self.pending_last_page = true;
                self.play(sentences, from, window, cx);
                return true;
            }
            return true;
        }
        let to = (h as isize + delta).clamp(0, v.plan.len() as isize - 1) as usize;
        self.read_from(to, cx);
        true
    }

    /// `>` / `<`: the voice's speed by a tenth (v1's `ttsRate`, 0.5-3), kept
    /// for next time; a reading voice starts the sentence again at the new pace.
    fn voice_nudge(&mut self, delta: f32, cx: &mut Context<Self>) {
        let Some(v) = &mut self.voice else { return };
        let rate = ((v.rate() + delta) * 10.0).round() / 10.0;
        let rate = rate.clamp(0.5, 3.0);
        v.set_rate(rate);
        if let Some(s) = &mut self.voice_settings {
            s.rate = rate;
        }
        if let Some(store) = &self.store {
            crate::prefs::set_tts_rate(&store.borrow(), rate);
        }
        if v.active
            && let Some(h) = self.heard
        {
            self.read_from(h, cx);
        }
        cx.notify();
    }

    /// The voice's loudness, for tests.
    #[cfg(test)]
    pub fn voice_volume(&self) -> Option<f32> {
        self.voice.as_ref().map(|v| v.volume())
    }

    /// `-` / `=`: the voice a tenth quieter or louder, kept for next time.
    fn voice_loudness(&mut self, delta: f32, cx: &mut Context<Self>) {
        let Some(v) = &mut self.voice else { return };
        let mut volume = ((v.volume() + delta) * 10.0).round() / 10.0;
        if let Some(store) = &self.store {
            volume = crate::prefs::set_tts_volume(&store.borrow(), volume);
        }
        v.set_volume(volume.clamp(0.0, 1.0));
        cx.notify();
    }

    fn voice_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.voice {
            v.stop();
        }
        self.heard = None;
        cx.notify();
    }

    /// The read-aloud bar: play alone while quiet; the steps, stop and the
    /// pace around it while the voice reads (v1's `ReadAloudBar`).
    fn voice_bar(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let v = self.voice.as_ref()?;
        let button = |id: &'static str, glyph: String, tip: &'static str| {
            div()
                .id(id)
                .min_w(px(28.0))
                .h(px(28.0))
                .px(look().sp(6.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(look().r(6.0))
                .text_size(look().fs(13.0))
                .text_color(look().text)
                .hover(|d| d.bg(look().tint.alpha(0.1)))
                .cursor_pointer()
                .tooltip(crate::tooltip::tip(tip))
                .child(glyph)
        };
        let rule = || div().w(px(1.0)).h(px(16.0)).mx(look().sp(4.0)).bg(look().rule);
        let playing = v.active && !v.is_paused();
        let mut bar = div()
            .flex()
            .items_center()
            .gap(look().sp(2.0))
            .p(look().sp(4.0))
            .rounded(look().r(8.0))
            .bg(look().sunken)
            .border_1()
            .border_color(look().rule);
        if v.active {
            bar = bar.child(
                button("voice-prev", "‹".into(), "Frase anterior (k)")
                    .on_click(cx.listener(|this, _, window, cx| this.step_or_turn(-1, window, cx))),
            );
        }
        bar = bar.child(
            button(
                "voice-play",
                if playing { "❚❚".into() } else { "▶".into() },
                if playing {
                    "Pausar (espacio)"
                } else if v.active {
                    "Seguir leyendo (espacio)"
                } else {
                    "Leer en voz alta desde esta página (espacio)"
                },
            )
            .on_click(cx.listener(|this, _, window, cx| this.toggle_voice(&ToggleVoice, window, cx))),
        );
        if v.active {
            bar = bar
                .child(
                    button("voice-next", "›".into(), "Frase siguiente (j)")
                        .on_click(cx.listener(|this, _, window, cx| this.step_or_turn(1, window, cx))),
                )
                .child(
                    button("voice-stop", "■".into(), "Parar la lectura")
                        .on_click(cx.listener(|this, _, _, cx| this.voice_stop(cx))),
                )
                .child(rule())
                .child(
                    button("voice-slower", "−".into(), "Más despacio (<)")
                        .on_click(cx.listener(|this, _, _, cx| this.voice_nudge(-0.1, cx))),
                )
                .child(
                    div()
                        .min_w(px(36.0))
                        .flex()
                        .justify_center()
                        .text_size(look().fs(12.0))
                        .text_color(look().muted)
                        .child(format!("{:.1}×", v.rate())),
                )
                .child(
                    button("voice-faster", "+".into(), "Más rápido (>)")
                        .on_click(cx.listener(|this, _, _, cx| this.voice_nudge(0.1, cx))),
                );
        }
        bar = bar
            .child(rule())
            .child(
                button("voice-quieter", "🔈".into(), "Más bajo (-)")
                    .on_click(cx.listener(|this, _, _, cx| this.voice_loudness(-0.1, cx))),
            )
            .child(
                div()
                    .min_w(px(40.0))
                    .flex()
                    .justify_center()
                    .text_size(look().fs(12.0))
                    .text_color(look().muted)
                    .child(format!("{:.0}%", v.volume() * 100.0)),
            )
            .child(
                button("voice-louder", "🔊".into(), "Más alto (=)")
                    .on_click(cx.listener(|this, _, _, cx| this.voice_loudness(0.1, cx))),
            );
        bar = bar.child(rule()).child(
            button(
                "voice-transcript",
                "≡".into(),
                if self.transcript_open { "Ocultar la transcripción (t)" } else { "Mostrar la transcripción (t)" },
            )
            .when(self.transcript_open, |d| d.bg(look().accent.alpha(0.2)))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_transcript(&ToggleTranscript, window, cx))),
        );
        bar = bar.child(
            button("voice-search", "⌕".into(), if cfg!(target_os = "macos") { "Buscar en el libro (⌘F)" } else { "Buscar en el libro (Ctrl+F)" })
                .gap(look().sp(4.0))
                .child(div().text_size(look().fs(11.0)).text_color(look().muted).child(if cfg!(target_os = "macos") { "⌘F" } else { "Ctrl+F" }))
                .when(self.search.is_some(), |d| d.bg(look().accent.alpha(0.2)))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_search(&ToggleSearch, window, cx))),
        );
        Some(bar.into_any_element())
    }

    /// The reader turned the page while the voice was reading: it follows.
    fn restart_voice_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice.as_ref().is_some_and(|v| v.active && !v.is_paused()) {
            self.start_voice_at_page(window, cx);
        }
    }

    /// The middle of the first sentence drawn on this page, in window
    /// coordinates, for tests that click it.
    #[cfg(test)]
    pub fn first_sentence_point(&mut self, window: &Window) -> Option<gpui::Point<Pixels>> {
        let layout = self.current(window);
        let (vw, _) = self.viewport.get();
        let left = ((vw - layout.page.width) / 2.0).max(look().margin_side);
        let chapter = self.book.epub.chapter(self.chapter).ok()?;
        for (el, block) in bl_epub::anchors::blocks_with_elements(&chapter.body) {
            let pre = el.local_name().eq_ignore_ascii_case("pre");
            for u in bl_core::speech::utterances(&block.text, pre) {
                if let Some(r) = layout.anchor_rects(&block.anchor_id, &u.range).into_iter().find(|r| r.page == self.page) {
                    return Some(point(px(left + r.x + r.width / 2.0), px(look().margin_top + r.y + r.height / 2.0)));
                }
            }
        }
        None
    }

    /// The entry under the mouse, for tests.
    #[cfg(test)]
    pub fn toc_hovered(&self) -> Option<usize> {
        self.toc_hover
    }

    /// The open contents panel, for tests.
    #[cfg(test)]
    pub fn toc_state(&self) -> Option<&TocPanel> {
        self.toc.as_ref()
    }

    /// (chapter, page), for tests.
    #[cfg(test)]
    pub fn position(&self) -> (usize, usize) {
        (self.chapter, self.page)
    }

    /// The book's type size the layouts are made with (tests).
    #[cfg(test)]
    pub fn book_font_size(&self) -> f32 {
        self.book.reader.font_size
    }

    /// Every paragraph with a line on the page shown (tests).
    #[cfg(test)]
    pub fn blocks_on_page(&self) -> Vec<String> {
        let Some(layout) = self.book.cached(self.chapter) else { return Vec::new() };
        let Some(page) = layout.pages.get(self.page) else { return Vec::new() };
        page.lines.iter().filter_map(|l| layout.blocks[l.block].anchor.clone()).collect()
    }

    /// The paragraph at the top of the page shown (tests).
    #[cfg(test)]
    pub fn top_block(&self) -> Option<String> {
        let layout = self.book.cached(self.chapter)?;
        let page = layout.pages.get(self.page)?;
        page.lines.iter().find_map(|l| layout.blocks[l.block].anchor.clone())
    }

    /// (the sentence the voice is on, how many the chapter has), for tests.
    #[cfg(test)]
    pub fn voice_at(&self) -> Option<(usize, usize)> {
        Some((self.heard?, self.voice.as_ref()?.plan.len()))
    }

    /// Where finished stretches are sent to have their questions written.
    pub fn set_study(&mut self, jobs: StudyJobs) {
        self.study = jobs;
    }

    pub fn set_warmer(&mut self, warmer: std::sync::Arc<bl_voice::Warmer>) {
        self.warmer = Some(warmer);
    }

    /// `p`: this chapter's audio on disk; pressed while it runs, stops it.
    pub fn prepare_chapter(&mut self, _: &PrepareChapter, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_chapter_at(self.chapter, window, cx);
    }

    /// One chapter's audio (the contents' dots prepare any chapter).
    fn prepare_chapter_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_sections(index, None, format!("capítulo {}", index + 1), window, cx);
    }

    /// One section's audio (the contents' dots and ♪).
    fn prepare_section_at(&mut self, ch: usize, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.chapter_sections(ch).get(idx).map(|s| s.title.clone()).unwrap_or_default();
        self.prepare_sections(ch, Some(idx), format!("«{title}»"), window, cx);
    }

    /// A chapter's sentences to the preparer, counted per section (all of
    /// them, or only `only`); sections set aside are left out. They queue
    /// behind whatever is being prepared; asked for again while they wait,
    /// they are taken back out.
    fn prepare_sections(&mut self, ch: usize, only: Option<usize>, label: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(warmer), Some(settings)) = (self.warmer.clone(), self.voice_settings.clone()) else { return };
        let sections: Vec<(usize, _)> = self
            .chapter_sections(ch)
            .into_iter()
            .enumerate()
            .filter(|(idx, sec)| match only {
                Some(o) => o == *idx,
                None => !self.section_skipped(ch, &sec.key),
            })
            .collect();
        let groups: Vec<usize> = sections.iter().map(|(idx, _)| group_of(ch, *idx)).collect();
        if warmer.drop_groups(&groups) {
            cx.notify();
            return;
        }
        let lang = self.book.epub.meta.language.clone();
        let mut parts = Vec::new();
        if let Ok(chapter) = self.book.epub.chapter(ch) {
            let sentences = plan(&chapter, &settings, &lang);
            for (idx, sec) in &sections {
                let part: Vec<_> = sentences.iter().filter(|s| sec.anchors.contains(&s.anchor)).cloned().collect();
                parts.push((group_of(ch, *idx), crate::read_aloud::requests(&part, &settings, &lang)));
            }
        }
        warmer.enqueue(&label, parts);
        self.watch_warmer(window, cx);
    }

    /// `P`: the whole book, from this chapter on and then the ones before.
    /// The chapters are read on a thread, so a long book does not hold the
    /// window; sentences reach the preparer chapter by chapter.
    pub fn prepare_book(&mut self, _: &PrepareBook, window: &mut Window, cx: &mut Context<Self>) {
        let label = "libro entero".to_string();
        let (Some(warmer), Some(settings), Some(store)) =
            (self.warmer.clone(), self.voice_settings.clone(), self.store.clone())
        else {
            return;
        };
        if self.stop_if_running(&warmer, &label, cx) {
            return;
        }
        let Ok(Some(book)) = store.borrow().book(&self.book_id) else { return };
        let job = warmer.start(&label);
        let (first, count) = (self.chapter, self.book.chapters());
        let w = warmer.clone();
        let skipped = self.skipped.clone();
        let units_skipped = self.units_skipped.clone();
        let mut generated: std::collections::HashMap<usize, Vec<(String, String)>> = Default::default();
        for e in store.borrow().outline(&self.book_id).unwrap_or_default() {
            generated.entry(e.chapter_index.max(0) as usize).or_default().push((e.anchor_id, e.label));
        }
        std::thread::spawn(move || {
            if let Ok(epub) = bl_epub::Epub::open(&book.file_path) {
                let lang = epub.meta.language.clone();
                for i in (first..count).chain(0..first).filter(|i| !skipped.contains(i)) {
                    if w.status().job != job {
                        return;
                    }
                    let Ok(chapter) = epub.chapter(i) else { continue };
                    let sentences = plan(&chapter, &settings, &lang);
                    let secs = stretch::sections_of(&epub, i, generated.get(&i).cloned().unwrap_or_default());
                    for (idx, sec) in secs.iter().enumerate() {
                        if units_skipped.contains(&(i as i64, sec.key.clone())) {
                            continue;
                        }
                        let part: Vec<_> =
                            sentences.iter().filter(|s| sec.anchors.contains(&s.anchor)).cloned().collect();
                        w.add(job, group_of(i, idx), crate::read_aloud::requests(&part, &settings, &lang));
                    }
                }
            }
            w.seal(job);
        });
        self.watch_warmer(window, cx);
    }

    /// Stops the job when the same one is pressed again while it runs.
    fn stop_if_running(&mut self, warmer: &bl_voice::Warmer, label: &str, cx: &mut Context<Self>) -> bool {
        let s = warmer.status();
        if s.phase == bl_voice::warm::Phase::Running && s.label == label {
            warmer.stop();
            self.warm_shown_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(8));
            cx.notify();
            return true;
        }
        false
    }

    /// Redraws twice a second while a job runs, and keeps its end on show
    /// for a few seconds.
    fn watch_warmer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.warm_shown_until = None;
        cx.notify();
        self._warm_poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let running = this
                    .update(cx, |r, cx| {
                        cx.notify();
                        let running = r
                            .warmer
                            .as_ref()
                            .is_some_and(|w| w.status().phase == bl_voice::warm::Phase::Running);
                        if !running && r.toc.is_some() {
                            r.audio_rescan = true;
                        }
                        if !running && r.warm_shown_until.is_none() {
                            r.warm_shown_until =
                                Some(std::time::Instant::now() + std::time::Duration::from_secs(8));
                        }
                        running
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        }));
    }

    /// The preparing job for the status line, while it runs and a little after.
    fn warm_note(&self) -> Option<String> {
        self.warm_note_in(false)
    }

    /// `brief`: for the status line, where the contents say the rest.
    fn warm_note_in(&self, brief: bool) -> Option<String> {
        use bl_voice::warm::Phase;
        let s = self.warmer.as_ref()?.status();
        let recent = self.warm_shown_until.is_some_and(|t| std::time::Instant::now() < t);
        let pct = |s: &bl_voice::WarmStatus| (s.done * 100).checked_div(s.total).unwrap_or(0);
        match s.phase {
            Phase::Running if brief => Some(format!("generando voces {}%", pct(&s))),
            Phase::Running => Some(format!("Generando voces, {}: {} de {} ({}%)", s.label, s.done, s.total, pct(&s))),
            Phase::Done if recent => Some(format!("audio listo: {} ({} nuevas)", s.label, s.made)),
            Phase::Stopped if recent => Some(format!("audio parado: {}, {} de {}", s.label, s.done, s.total)),
            Phase::Failed if recent || s.done < s.total => Some(format!(
                "no se pudo preparar el audio ({} de {} en disco): {}",
                s.done,
                s.total,
                s.error.unwrap_or_default()
            )),
            _ => None,
        }
    }

    /// The chapter's stretches and how much of each the voice has read; kept
    /// while the chapter stays the same, so stopping and starting adds up.
    fn track_stretches(&mut self, sentences: &[crate::read_aloud::Spoken]) {
        if self.stretches.as_ref().is_some_and(|t| t.chapter == self.chapter) {
            return;
        }
        let (Some(store), Ok(ch)) = (&self.store, self.book.epub.chapter(self.chapter)) else { return };
        let blocks = bl_epub::blocks(&ch.body);
        let found = stretch::stretches(&store.borrow(), &self.book_id, &self.book.epub, self.chapter, &blocks);
        let plan: Vec<(String, usize)> = sentences.iter().map(|s| (s.anchor.clone(), s.range.start)).collect();
        self.stretches = Some(Tracker::new(self.chapter, &blocks, found, &plan));
    }

    /// The voice finished a stretch: its questions are written in the
    /// background, once.
    fn stretch_read(&mut self, s: stretch::Stretch) {
        let Some(store) = &self.store else { return };
        if self.section_skipped(self.chapter, &s.key) {
            return;
        }
        let chapter = self.chapter as i64;
        if store.borrow().unit_studied(&self.book_id, chapter, &s.key).unwrap_or(true) {
            return;
        }
        let Ok(ch) = self.book.epub.chapter(self.chapter) else { return };
        let blocks = bl_epub::blocks(&ch.body);
        let text = bl_ai::study::UnitText {
            book_title: self.book.epub.meta.title.clone(),
            language: self.book.epub.meta.language.clone(),
            section_title: s.title.clone(),
            blocks: blocks
                .get(s.blocks.clone())
                .unwrap_or_default()
                .iter()
                .filter(|b| !b.text.trim().is_empty())
                .map(|b| (b.anchor_id.clone(), b.text.clone()))
                .collect(),
        };
        self.study.submit(Job::Unit { book_id: self.book_id.clone(), chapter, unit_key: s.key, text });
    }

    /// Opens the transcript strip (the dev hook `BL_AUTOPLAY=transcript`).
    pub fn show_transcript(&mut self) {
        self.transcript_open = true;
    }

    /// Starts reading aloud from this page (the dev hook `BL_AUTOPLAY` uses it).
    pub fn start_voice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_voice_at_page(window, cx);
    }

    /// Starts the voice at the first sentence that shows on the current page.
    fn start_voice_at_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let layout = self.current(window);
        let Some(sentences) = self.voice_sentences(self.chapter) else { return };
        let from = sentences
            .iter()
            .position(|s| layout.page_of_range(&s.anchor, &s.range).is_some_and(|p| p >= self.page))
            .unwrap_or(sentences.len());
        self.play(sentences, from, window, cx);
    }

    /// What the voice reads of chapter `ch`: its sentences, without the
    /// sections set aside.
    fn voice_sentences(&self, ch: usize) -> Option<Vec<crate::read_aloud::Spoken>> {
        let (Some(settings), Ok(chapter)) = (&self.voice_settings, self.book.epub.chapter(ch)) else {
            return None;
        };
        let lang = self.book.epub.meta.language.clone();
        let mut sentences = plan(&chapter, settings, &lang);
        let passed: std::collections::HashSet<String> = self
            .chapter_sections(ch)
            .into_iter()
            .filter(|sec| self.section_skipped(ch, &sec.key))
            .flat_map(|sec| sec.anchors)
            .collect();
        sentences.retain(|s| !passed.contains(&s.anchor));
        Some(sentences)
    }

    /// Reads `sentences` of the current chapter from sentence `from`; the page
    /// follows the voice.
    fn play(
        &mut self,
        sentences: Vec<crate::read_aloud::Spoken>,
        from: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.track_stretches(&sentences);
        let Some(voice) = &mut self.voice else { return };
        voice.start(sentences, from);
        self.heard = None;
        self._voice_loop = Some(cx.spawn_in(window, async move |this, cx| {
            let mut missed = 0u32;
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                let beat = this.update_in(cx, |r, window, cx| r.voice_tick(window, cx));
                match (&beat, missed) {
                    (Err(e), 0) => crate::voice_log::note(&format!("a voice beat failed: {e}")),
                    (Ok(_), 1..) => crate::voice_log::note(&format!("the voice caught up after {missed} failed beats")),
                    _ => {}
                }
                missed = if beat.is_err() { missed + 1 } else { 0 };
                match beat {
                    Ok(true) => {}
                    // The app or the window was busy this beat (a menu, a
                    // resize): the next beat catches up. Ending here would
                    // leave the voice reading its queued clips with nothing
                    // following it.
                    Err(_) if this.upgrade().is_some() => {}
                    _ => break,
                }
            }
        }));
        cx.notify();
    }

    /// The stretch_moment plugin: a card for a few seconds, the voice reading on.
    fn show_moment(&mut self, done: &stretch::Stretch, window: &mut Window, cx: &mut Context<Self>) {
        use crate::plugins::stretch_moment as sm;
        let Some(store) = self.store.clone() else { return };
        if !crate::plugins::on(&store.borrow(), sm::MANIFEST.id) {
            return;
        }
        let Some(t) = &self.stretches else { return };
        let Some(idx) = t.stretches.iter().position(|s| s.key == done.key) else { return };
        let next = t.stretches.get(idx + 1).and_then(|n| {
            let first = self
                .voice
                .as_ref()?
                .plan
                .iter()
                .find(|s| t.unit_of(&s.anchor) == Some(idx + 1))?
                .text
                .clone();
            Some((n.title.clone(), first))
        });
        let st = store.borrow();
        self.moment = Some(sm::Moment {
            title: done.title.clone(),
            n: idx + 1,
            of: t.stretches.len(),
            today_ms: sm::today_ms(&st),
            goal_ms: crate::prefs::daily_goal_ms(&st),
            next,
        });
        drop(st);
        self._moment_timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(sm::SHOWN_FOR).await;
            let _ = this.update(cx, |r, cx| {
                r.moment = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Development (`BL_SCREEN=moment`): the card for the chapter's first
    /// stretch, as if the voice had just read it.
    pub fn dev_moment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_voice(window, cx);
        if let Some(first) = self.stretches.as_ref().and_then(|t| t.stretches.first().cloned()) {
            self.show_moment(&first, window, cx);
        }
    }

    /// The card itself, over the foot of the page.
    fn moment_view(&self) -> Option<gpui::AnyElement> {
        use gpui::AnimationExt as _;
        let m = self.moment.as_ref()?;
        let ring = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let (size, stroke) = (44.0_f32, 5.0_f32);
                let centre = bounds.origin + point(px(size / 2.0), px(size / 2.0));
                let r = size / 2.0 - stroke;
                let mut p = gpui::PathBuilder::stroke(px(stroke));
                for i in 0..=72 {
                    let a = i as f32 / 72.0 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                    let at = centre + point(px(r * a.cos()), px(r * a.sin()));
                    if i == 0 { p.move_to(at) } else { p.line_to(at) }
                }
                if let Ok(path) = p.build() {
                    window.paint_path(path, look().accent);
                }
            },
        )
        .w(px(44.0))
        .h(px(44.0));
        let minutes = format!("hoy {} de {} min", m.today_ms / 60_000, m.goal_ms / 60_000);
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(70.0))
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(520.0))
                        .p(look().sp(16.0))
                        .rounded(look().r(8.0))
                        .bg(look().card)
                        .border_1()
                        .border_color(look().ideas)
                        .flex()
                        .gap(look().sp(16.0))
                        .items_center()
                        .child(div().flex_none().child(ring))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(look().sp(4.0))
                                .child(div().text_size(look().fs(15.0)).text_color(look().text).child(format!("Tramo terminado: {}", m.title)))
                                .child(
                                    div()
                                        .text_size(look().fs(12.0))
                                        .text_color(look().muted)
                                        .child(format!("{} de {} en este capítulo · {minutes}", m.n, m.of)),
                                )
                                .children(m.next.clone().map(|(title, first)| {
                                    div()
                                        .mt(look().sp(4.0))
                                        .text_size(look().fs(13.0))
                                        .line_height(look().fs(19.0))
                                        .text_color(look().text)
                                        .line_clamp(2)
                                        .child(format!("Sigue «{title}»: {first}"))
                                })),
                        )
                        .with_animation(
                            "moment-in",
                            gpui::Animation::new(std::time::Duration::from_millis(260)).with_easing(gpui::ease_out_quint()),
                            |d, t| d.opacity(t),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The stretch being read, and how much of it the voice has sounded
    /// (stretch_moment's bar).
    fn stretch_bar(&self) -> Option<gpui::AnyElement> {
        let store = self.store.as_ref()?;
        if !crate::plugins::on(&store.borrow(), crate::plugins::stretch_moment::MANIFEST.id) {
            return None;
        }
        let (v, h) = (self.voice.as_ref()?, self.heard?);
        if !v.active {
            return None;
        }
        let t = self.stretches.as_ref()?;
        let (idx, frac) = t.progress(&v.plan.get(h)?.anchor)?;
        let title = t.stretches.get(idx)?.title.clone();
        Some(
            div()
                .absolute()
                .top(px(18.0))
                .right(px(24.0))
                .w(px(260.0))
                .flex()
                .flex_col()
                .gap(look().sp(4.0))
                .child(
                    div()
                        .text_size(look().fs(11.0))
                        .text_color(look().muted)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(format!("Tramo {} de {} · {title}", idx + 1, t.stretches.len())),
                )
                .child(
                    div()
                        .h(px(4.0))
                        .w_full()
                        .rounded_full()
                        .bg(look().tint.alpha(0.08))
                        .child(div().h_full().rounded_full().w(gpui::relative(frac)).bg(look().accent)),
                )
                .into_any_element(),
        )
    }

    /// One beat of the voice loop; `false` ends the loop.
    fn voice_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let keep = self.voice_beat(window, cx);
        if let Some(done) = self.finished_stretch.take() {
            self.show_moment(&done, window, cx);
            // This session's exercises come from it (a section set aside never asks).
            let chapter = self.chapter as i64;
            if !self.section_skipped(self.chapter, &done.key)
                && !self.session_stretches.iter().any(|(c, k, _)| *c == chapter && *k == done.key)
            {
                self.session_stretches.push((chapter, done.key.clone(), done.title.clone()));
            }
            self.stretch_read(done);
        }
        keep
    }

    fn voice_beat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(voice) = &mut self.voice else { return false };
        if !voice.active {
            return false;
        }
        let heard = voice.tick();
        self.sounding = matches!(heard, Heard::Sentence(_));
        // Every tick a sentence sounds counts it toward its stretch (a
        // sentence that waited for audio first is counted once it plays).
        if let Heard::Sentence(i) = heard
            && let (Some(t), Some(sp)) = (&mut self.stretches, voice.plan.get(i))
            && let Some(done) = t.heard(&sp.anchor, sp.range.start).cloned()
        {
            self.finished_stretch = Some(done);
        }
        // What this session read, for its summary.
        if let Heard::Sentence(i) = heard
            && let Some(sp) = voice.plan.get(i)
            && self.session_heard_set.insert((self.chapter, sp.anchor.clone()))
        {
            self.session_heard.push((self.chapter, sp.anchor.clone()));
        }
        // Where in its sentence the voice is: a long sentence runs over a
        // page break, and the page turns when the voice reaches it, not when
        // the next sentence begins.
        let progress = match heard {
            Heard::Sentence(_) => voice.progress().unwrap_or(0.0),
            _ => 0.0,
        };
        match heard {
            Heard::Sentence(i) | Heard::Waiting(i) => {
                let changed = self.heard != Some(i);
                self.heard = Some(i);
                // The page follows the voice.
                if let Some(s) = voice.plan.get(i).cloned() {
                    let layout = self.current(window);
                    let rects = layout.anchor_rects(&s.anchor, &s.range);
                    if let Some(p) = page_at(&rects, progress)
                        && p != self.page
                    {
                        self.page = p;
                        cx.notify();
                    }
                }
                if changed {
                    cx.notify();
                }
                true
            }
            Heard::End => {
                // The voice read the chapter to its end: it is read.
                let chapter = self.chapter as i64;
                if let Some(m) = &mut self.measure {
                    m.chapter_finished(chapter, now_ms());
                }
                // On to the next chapter, reading from its start.
                if let Some(next) = self.next_chapter() {
                    self.chapter = next;
                    self.page = 0;
                    self.start_voice_at_page(window, cx);
                    cx.notify();
                } else {
                    if let Some(v) = &mut self.voice {
                        v.stop();
                    }
                    self.reach_end(window, cx);
                }
                false
            }
        }
    }
}

fn margins() -> (f32, f32, f32) {
    let l = look();
    (l.margin_side, l.margin_top, l.margin_bottom)
}

fn ink(brush: Brush) -> Hsla {
    match brush {
        Brush::Text => look().text.into(),
        Brush::Muted => look().muted.into(),
        Brush::Entity(k) => look().entity(k).into(),
    }
}

/// Paints one page of `layout` with its top-left corner at `origin`.
fn paint_page(
    layout: &ChapterLayout,
    page: usize,
    origin: gpui::Point<Pixels>,
    fonts: &mut FontMap,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(pg) = layout.pages.get(page) else { return };
    let at = |x: f32, y: f32| origin + point(px(x), px(y));

    for rule in &pg.rules {
        window.paint_quad(fill(
            Bounds::new(at(rule.x, rule.top), size(px(rule.width), px(1.0))),
            look().rule,
        ));
    }

    for placed in &pg.lines {
        let block = &layout.blocks[placed.block];
        let Some(line) = block.layout.get(placed.line) else { continue };
        let m = line.metrics();
        // Where the block's own layout origin falls on this page.
        let oy = placed.top - m.block_min_coord;

        for rx in &block.rules {
            window.paint_quad(fill(
                Bounds::new(at(*rx, placed.top), size(px(2.0), px(placed.height))),
                look().rule,
            ));
        }

        if placed.line == 0
            && let Some(marker) = &block.marker
            && let Some(ml) = marker.get(0)
        {
            let gap = 0.4 * marker.height().max(1.0);
            let mx = block.x - ml.metrics().advance - gap;
            let my = oy + m.baseline - ml.metrics().baseline;
            paint_line_glyphs(&ml, mx, my, false, origin, fonts, window, cx);
        }
        let hyphen = block.line_ends_hyphenated(placed.line);
        paint_line_glyphs(&line, block.x, oy, hyphen, origin, fonts, window, cx);
    }
}

/// Paints a line's glyphs; with `hyphen`, a `-` after the last one, in the
/// last run's font, hanging into the margin.
#[allow(clippy::too_many_arguments)]
fn paint_line_glyphs(
    line: &parley::Line<'_, Brush>,
    x: f32,
    y: f32,
    hyphen: bool,
    origin: gpui::Point<Pixels>,
    fonts: &mut FontMap,
    window: &mut Window,
    cx: &mut App,
) {
    let mut last = None;
    for item in line.items() {
        let PositionedLayoutItem::GlyphRun(run) = item else { continue };
        let font = run.run().font();
        let font_id = fonts.id(font, cx);
        let size = px(run.run().font_size());
        let color = ink(run.style().brush);
        for g in run.positioned_glyphs() {
            let _ = window.paint_glyph(
                origin + point(px(x + g.x), px(y + g.y)),
                font_id,
                GlyphId(g.id),
                size,
                color,
            );
            last = Some((font.clone(), font_id, size, color, g.x + g.advance, g.y));
        }
    }
    if hyphen
        && let Some((font, font_id, size, color, end, gy)) = last
        && let Some(glyph) = fonts.hyphen(&font)
    {
        let _ = window.paint_glyph(
            origin + point(px(x + end), px(y + gy)),
            font_id,
            GlyphId(glyph),
            size,
            color,
        );
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.current(window);
        let page = self.page;
        self.save_progress(&layout);
        let (vw, _) = self.viewport.get();
        let left = ((vw - layout.page.width) / 2.0).max(look().margin_side);

        // Images are elements, absolutely placed over the page.
        let images: Vec<_> = layout.pages[page]
            .images
            .iter()
            .filter_map(|im| {
                let image = self.book.image(self.chapter, &im.src)?;
                Some(
                    img(image)
                        .absolute()
                        .left(px(left + im.x))
                        .top(px(look().margin_top + im.top))
                        .w(px(im.width))
                        .h(px(im.height)),
                )
            })
            .collect();

        let fonts = self.fonts.clone();
        let paint_layout = layout.clone();
        let list = self.chapter_highlights().to_vec();
        let kept: Vec<bl_layout::PageRect> = list
            .iter()
            .flat_map(|h| layout.anchor_rects(&h.block_id, &h.range))
            .filter(|r| r.page == page)
            .collect();
        // A sentence just caught, flashing for a moment.
        let flashing: Vec<bl_layout::PageRect> = self
            .flash
            .as_ref()
            .map(|(a, r)| layout.anchor_rects(a, r).into_iter().filter(|r| r.page == page).collect())
            .unwrap_or_default();
        let matched: Vec<bl_layout::PageRect> = self
            .found
            .as_ref()
            .filter(|(chapter, ..)| *chapter == self.chapter)
            .map(|(_, a, r)| layout.anchor_rects(a, r).into_iter().filter(|r| r.page == page).collect())
            .unwrap_or_default();
        // A highlight with a note carries a small mark after its last line.
        let noted: Vec<bl_layout::PageRect> = list
            .iter()
            .filter(|h| h.note.is_some())
            .filter_map(|h| layout.anchor_rects(&h.block_id, &h.range).into_iter().rfind(|r| r.page == page))
            .map(|r| bl_layout::PageRect { page: r.page, x: r.x + r.width + 4.0, y: r.y + r.height * 0.3, width: 5.0, height: r.height * 0.4 })
            .collect();
        let focused: Vec<bl_layout::PageRect> = match (&self.voice, self.pick) {
            (Some(v), Some(i)) if v.active && v.is_paused() => v
                .plan
                .get(i)
                .map(|s| layout.anchor_rects(&s.anchor, &s.range).into_iter().filter(|r| r.page == page).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        // The sentence being heard, lit on this page.
        let lit: Vec<bl_layout::PageRect> = match (&self.voice, self.heard) {
            (Some(v), Some(i)) if v.active => v
                .plan
                .get(i)
                .map(|s| {
                    layout
                        .anchor_rects(&s.anchor, &s.range)
                        .into_iter()
                        .filter(|r| r.page == page)
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let mut voice_note = match &self.voice {
            Some(v) if v.active && v.is_paused() => " · voz en pausa".to_string(),
            Some(v) if v.active && v.fallback => " · voz del sistema".to_string(),
            Some(v) if v.active => " · leyendo".to_string(),
            _ => String::new(),
        };
        if let Some(m) = &self.measure {
            use bl_core::sitting::Phase;
            let mins = m.sitting.active_ms / 60_000;
            match m.sitting.phase {
                Phase::Rest => {
                    let left = m.sitting.rest_left_ms / 1000;
                    voice_note += &format!(" · descanso {}:{:02} (d para volver)", left / 60, left % 60);
                }
                Phase::Running if m.sitting.rest_earned(&m.config) => {
                    voice_note += &format!(" · {mins} min seguidos: te has ganado un descanso (d)");
                }
                _ if mins > 0 => voice_note += &format!(" · {mins} min hoy en esta sentada"),
                _ => {}
            }
        }
        if let Some(n) = self.warm_note_in(true) {
            voice_note += &format!(" · {n}");
        }
        let status = format!(
            "{} · capítulo {} de {} · página {} de {}{voice_note}",
            self.title,
            self.chapter + 1,
            self.book.chapters(),
            page + 1,
            layout.pages.len()
        );
        let time_left = self.time_left(layout.pages.len());

        // The transcript: the sentence before, the one being said, two after.
        let transcript = match (&self.voice, self.heard) {
            (Some(v), Some(h)) if self.transcript_shown() => {
                let first = h.saturating_sub(1);
                let rows: Vec<_> = (first..(h + 3).min(v.plan.len()))
                    .map(|i| {
                        let text = v.plan[i].text.clone();
                        div()
                            .id(("transcript", i))
                            .px(look().sp(16.0))
                            .py(look().sp(4.0))
                            .rounded(look().r(4.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(look().fs(16.0))
                            .text_color(if i == h { look().text } else { look().muted })
                            .when(i == h, |d| d.bg(look().accent.alpha(0.2)))
                            .on_click(cx.listener(move |this, _, _, cx| this.read_from(i, cx)))
                            .child(text)
                    })
                    .collect();
                Some(
                    div()
                        .absolute()
                        .left(px(left - 16.0))
                        .w(px(layout.page.width + 32.0))
                        .bottom(px(look().margin_bottom - 8.0))
                        .h(px(TRANSCRIPT_H))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .border_t_1()
                        .border_color(look().rule)
                        .children(rows),
                )
            }
            _ => None,
        };

        let voice_bar = self.voice_bar(cx);
        let page_view = div()
            .key_context("Reader")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::next_page))
            .on_action(cx.listener(Self::previous_page))
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::end_session))
            .on_action(cx.listener(Self::leave_to_library))
            .on_action(cx.listener(Self::stay_in_book))
            .on_action(cx.listener(Self::confirm_leaving))
            .on_action(cx.listener(Self::toggle_entities))
            .on_action(cx.listener(Self::toggle_entity_panel))
            .on_action(cx.listener(Self::toggle_voice))
            .on_action(cx.listener(Self::toggle_transcript))
            .on_action(cx.listener(Self::take_rest))
            .on_action(cx.listener(Self::toggle_toc))
            .on_action(cx.listener(Self::prepare_chapter))
            .on_action(cx.listener(Self::prepare_book))
            .on_action(cx.listener(|this, _: &VoiceNext, window, cx| this.step_or_turn(1, window, cx)))
            .on_action(cx.listener(|this, _: &VoicePrevious, window, cx| this.step_or_turn(-1, window, cx)))
            .on_action(cx.listener(|this, _: &VoiceFaster, _, cx| this.voice_nudge(0.1, cx)))
            .on_action(cx.listener(|this, _: &VoiceSlower, _, cx| this.voice_nudge(-0.1, cx)))
            .on_action(cx.listener(|this, _: &VoiceQuieter, _, cx| this.voice_loudness(-0.1, cx)))
            .on_action(cx.listener(|this, _: &VoiceLouder, _, cx| this.voice_loudness(0.1, cx)))
            .on_action(cx.listener(|this, _: &VoiceStop, _, cx| this.voice_stop(cx)))
            .on_action(cx.listener(Self::highlight_heard))
            .on_action(cx.listener(Self::write_note))
            .on_action(cx.listener(Self::toggle_highlight_list))
            .on_action(cx.listener(Self::toggle_search))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, e: &gpui::MouseUpEvent, window, cx| this.click_page(e.position, window, cx)),
            )
            .on_mouse_up(
                gpui::MouseButton::Right,
                cx.listener(|this, e: &gpui::MouseUpEvent, window, cx| this.look_up_at(e.position, window, cx)),
            )
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, window, cx| this.hover_page(e.position, window, cx)))
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(look().page)
            .relative()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let origin = bounds.origin + point(px(left), px(look().margin_top));
                        let wash = |window: &mut Window, rects: &[bl_layout::PageRect], colour: gpui::Rgba| {
                            for r in rects {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        origin + point(px(r.x - 2.0), px(r.y)),
                                        size(px(r.width + 4.0), px(r.height)),
                                    ),
                                    colour,
                                ));
                            }
                        };
                        wash(window, &kept, look().ideas.alpha(0.28));
                        wash(window, &noted, look().ideas);
                        wash(window, &flashing, look().ideas.alpha(0.6));
                        wash(window, &focused, look().accent.alpha(0.3));
                        wash(window, &matched, look().accent.alpha(0.35));
                        for r in &lit {
                            window.paint_quad(fill(
                                Bounds::new(
                                    origin + point(px(r.x - 2.0), px(r.y)),
                                    size(px(r.width + 4.0), px(r.height)),
                                ),
                                look().accent.alpha(0.2),
                            ));
                        }
                        paint_page(
                            &paint_layout,
                            page,
                            origin,
                            &mut fonts.borrow_mut(),
                            window,
                            cx,
                        );
                    },
                )
                .size_full(),
            )
            .children(images)
            .children(transcript)
            .children(self.entity_legend())
            .children(self.entity_tooltip())
            .children(self.leaving.then(|| self.leaving_view(cx)))
            // The way back and the side panels, named with their keys and
            // clickable: otherwise they are invisible.
            .child({
                let link = |id: &'static str, label: &'static str| {
                    div()
                        .id(id)
                        .px(look().sp(8.0))
                        .py(look().sp(4.0))
                        .rounded(look().r(4.0))
                        .text_size(look().fs(12.0))
                        .text_color(look().muted)
                        .hover(|d| d.text_color(look().text).bg(look().tint.alpha(0.06)))
                        .cursor_pointer()
                        .child(label)
                };
                div()
                    .absolute()
                    .top(px(16.0))
                    .left(px(16.0))
                    .flex()
                    .gap(look().sp(4.0))
                    .child(
                        link("back-hint", "← Cerrar libro · Esc")
                            .on_click(cx.listener(|this, _, window, cx| this.back(&Back, window, cx))),
                    )
                    .child(
                        link("toc-hint", "o · índice")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_toc(&ToggleToc, window, cx))),
                    )
                    .child(link("marks-hint", "⇧H · resaltados").on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_highlight_list(&ToggleHighlightList, window, cx)
                    })))
                    .child(link("entity-panel-hint", "⇧L · lista").on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_entity_panel(&ToggleEntityPanel, window, cx)
                    })))
                    .child(
                        link("entities-hint", "⇧E · entidades")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_entities(&ToggleEntities, window, cx))),
                    )
                    .child(
                        link("end-hint", "Terminar sesión · e")
                            .ml(look().sp(8.0))
                            .border_1()
                            .border_color(look().accent)
                            .text_color(look().text)
                            .on_click(cx.listener(|this, _, window, cx| this.end_session(&EndSession, window, cx))),
                    )
            })
            .child(
                div()
                    .absolute()
                    .bottom(px(22.0))
                    .left(px(16.0))
                    .right(px(if self.voice.is_some() { 400.0 } else { 16.0 }))
                    .flex()
                    .gap(look().sp(16.0))
                    .whitespace_nowrap()
                    .text_size(look().fs(12.0))
                    .text_color(look().muted)
                    .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().text_center().child(status))
                    .children(time_left.map(|t| div().flex_none().child(t))),
            )
            .children(voice_bar.map(|b| div().absolute().bottom(px(12.0)).right(px(16.0)).child(b)))
            .children(self.stretch_bar())
            .children(self.moment_view())
            .children(self.lookup_view(&layout, left).into_iter().flatten())
            // The voices being generated, as a hairline along the window's foot.
            .children(
                self.warmer
                    .as_ref()
                    .map(|w| w.status())
                    .filter(|s| s.phase == bl_voice::warm::Phase::Running)
                    .map(|s| div().absolute().left_0().right_0().bottom_0().child(progress_bar(s.done, s.total, 3.0))),
            );

        // The contents panel: a sibling of the page, never inside it, so its
        // keys never reach the reader.
        if std::mem::take(&mut self.audio_rescan) {
            self.scan_audio(window, cx);
        }
        let live = self.warmer.as_ref().map(|w| w.status());
        let toc_panel = self.toc.as_ref().map(|p| {
            let mut dotted = std::collections::HashSet::new();
            let item_sections: Vec<Option<(usize, usize)>> = self.sections.lock().unwrap().items.clone();
            let keys: std::collections::HashMap<(usize, usize), String> = {
                let m = self.sections.lock().unwrap();
                m.chapters
                    .iter()
                    .flat_map(|(&c, v)| v.iter().enumerate().map(move |(k, s)| ((c, k), s.section.key.clone())))
                    .collect()
            };
            let selected_section = item_sections.get(p.selected).copied().flatten();
            let rows = p.items.iter().enumerate().map(|(i, it)| {
                // Each section's first entry carries its dot, mark and actions.
                let section = item_sections.get(i).copied().flatten();
                let first_of_section = section.is_some_and(|sec| !dotted.contains(&sec));
                let key = section.and_then(|sec| keys.get(&sec).cloned()).unwrap_or_default();
                let skipped = match section {
                    Some((c, _)) => self.section_skipped(c, &key),
                    None => self.skipped.contains(&it.chapter),
                };
                let read = first_of_section && section.is_some_and(|(c, _)| self.section_read(c, &key));
                let generating = section.is_some_and(|(c, k)| {
                    live.as_ref().is_some_and(|s| {
                        s.phase == bl_voice::warm::Phase::Running && s.working.contains_key(&group_of(c, k))
                    })
                });
                let queued = !generating
                    && section.is_some_and(|(c, k)| self.warmer.as_ref().is_some_and(|w| w.queued(group_of(c, k))));
                let dot = section
                    .filter(|sec| dotted.insert(*sec))
                    .and_then(|(c, k)| self.section_audio(c, k, live.as_ref()))
                    .map(|(d, t)| match (d, t) {
                        (_, 0) => ("", look().faint),
                        _ if generating => ("◉", look().accent),
                        _ if queued => ("◌", look().accent),
                        (d, t) if d >= t => ("●", look().done),
                        (0, _) => ("○", look().faint),
                        _ => ("◐", look().ideas),
                    });
                div()
                    .id(("toc", i))
                    .flex_none()
                    .pl(px(12.0 + 16.0 * it.depth as f32))
                    .pr(look().sp(12.0))
                    .py(look().sp(4.0))
                    .rounded(look().r(4.0))
                    .text_size(look().fs(14.0))
                    .text_color(if i == p.selected { look().text } else { look().muted })
                    .when(skipped, |d| d.opacity(0.45))
                    .when(i == p.selected, |d| d.bg(look().accent.alpha(0.2)))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .flex()
                    .gap(look().sp(6.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(p) = &mut this.toc {
                            p.selected = i;
                        }
                        this.toc_open(&TocOpen, window, cx);
                    }))
                    .child({
                        let (chapter, idx) = section.unwrap_or((it.chapter, 0));
                        div()
                            .id(("dot", i))
                            .flex_none()
                            .w(px(12.0))
                            .text_size(look().fs(10.0))
                            .text_color(dot.map_or(look().faint, |d| d.1))
                            .when(dot.is_some(), |d| {
                                d.cursor_pointer().hover(|d| d.text_color(look().text)).on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.prepare_section_at(chapter, idx, window, cx);
                                    },
                                ))
                            })
                            .when(dot.is_some(), |d| {
                                d.tooltip(crate::tooltip::tip(if generating {
                                    "Generando las voces de esta sección: clic para quitar lo que falta"
                                } else if queued {
                                    "En cola: clic para quitarla"
                                } else {
                                    "Preparar el audio de esta sección (se suma a la cola)"
                                }))
                            })
                            .child({
                                let glyph = div().child(dot.map_or("", |d| d.0));
                                if generating {
                                    use gpui::AnimationExt as _;
                                    glyph
                                        .with_animation(
                                            ("dot-pulse", i),
                                            gpui::Animation::new(std::time::Duration::from_millis(1100))
                                                .repeat()
                                                .with_easing(gpui::pulsating_between(0.3, 1.0)),
                                            |d, delta| d.opacity(delta),
                                        )
                                        .into_any_element()
                                } else {
                                    glyph.into_any_element()
                                }
                            })
                    })
                    .child(div().flex_1().overflow_hidden().text_ellipsis().child(it.label.clone()))
                    .when(read, |d| d.child(div().flex_none().text_size(look().fs(12.0)).text_color(look().done).child("✓")))
                    .when(skipped && first_of_section, |d| {
                        d.child(div().flex_none().text_size(look().fs(11.0)).child("saltado"))
                    })
                    // On hover, the chapter's actions, without opening it.
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.toc_hover = Some(i);
                        } else if this.toc_hover == Some(i) {
                            this.toc_hover = None;
                        }
                        cx.notify();
                    }))
                    .when(first_of_section && self.toc_hover == Some(i), |d| {
                        let (chapter, idx) = section.unwrap_or((it.chapter, 0));
                        let is_read = self.section_read(chapter, &key);
                        let action = |id: &'static str, glyph: &'static str, tip: String| {
                            div()
                                .id((id, i))
                                .flex_none()
                                .w(px(22.0))
                                .h(px(20.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(look().r(4.0))
                                .text_size(look().fs(12.0))
                                .text_color(look().muted)
                                .hover(|d| d.bg(look().tint.alpha(0.12)).text_color(look().text))
                                .cursor_pointer()
                                .tooltip(crate::tooltip::tip(tip))
                                .child(glyph)
                        };
                        d.relative().child(
                            div()
                                .absolute()
                                .right(px(4.0))
                                .top_0()
                                .bottom_0()
                                .flex()
                                .items_center()
                                .gap(look().sp(2.0))
                                .pl(look().sp(6.0))
                                .bg(look().raised)
                                .child(
                                    action("act-audio", "♪", "Preparar el audio de esta sección".into()).on_click(
                                        cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.prepare_section_at(chapter, idx, window, cx);
                                        }),
                                    ),
                                )
                                .child(
                                    action(
                                        "act-read",
                                        "✓",
                                        if is_read { "Marcar como no leído" } else { "Marcar como leído" }.into(),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_read_at(chapter, idx, cx);
                                    })),
                                )
                                .child(
                                    action(
                                        "act-skip",
                                        "⤼",
                                        if skipped { "Dejar de saltar esta sección" } else { "Saltar esta sección" }
                                            .into(),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_skip_at(chapter, idx, cx);
                                    })),
                                ),
                        )
                    })
            });
            let running = live
                .as_ref()
                .filter(|s| s.phase == bl_voice::warm::Phase::Running)
                .map(|s| s.label.clone());
            let chapter_label = format!("capítulo {}", self.chapter + 1);
            let button = |id: &'static str, key: &'static str, text: String| {
                div()
                    .id(id)
                    .flex()
                    .gap(look().sp(8.0))
                    .px(look().sp(8.0))
                    .py(look().sp(4.0))
                    .rounded(look().r(4.0))
                    .text_size(look().fs(13.0))
                    .text_color(look().text)
                    .bg(look().tint.alpha(0.04))
                    .hover(|d| d.bg(look().tint.alpha(0.1)))
                    .cursor_pointer()
                    .child(div().flex_none().w(px(28.0)).whitespace_nowrap().text_color(look().muted).child(key))
                    .child(text)
            };
            let audio = self.voice_settings.is_some().then(|| {
                let stop_chapter = running.as_deref() == Some(chapter_label.as_str());
                let stop_book = running.as_deref() == Some("libro entero");
                div()
                    .flex()
                    .flex_col()
                    .gap(look().sp(4.0))
                    .pt(look().sp(8.0))
                    .border_t_1()
                    .border_color(look().rule)
                    .child(div().text_size(look().fs(12.0)).text_color(look().muted).child(
                        "Audio · ● listo  ◐ a medias  ○ sin preparar · clic en el punto: prepararlo",
                    ))
                    .child(
                        button(
                            "prep-chapter",
                            "p",
                            if stop_chapter { "Parar".into() } else { "Preparar este capítulo".into() },
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.prepare_chapter(&PrepareChapter, window, cx))),
                    )
                    .child(
                        button(
                            "prep-book",
                            "⇧P",
                            if stop_book { "Parar".into() } else { "Preparar el libro entero".into() },
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.prepare_book(&PrepareBook, window, cx))),
                    )
                    .children(self.warm_note().map(|n| div().text_size(look().fs(12.0)).text_color(look().text).child(n)))
                    .children(live.as_ref().filter(|s| s.phase == bl_voice::warm::Phase::Running).map(|s| {
                        progress_bar(s.done, s.total, 6.0)
                    }))
            });
            let marks = selected_section.map(|(ch, k)| {
                let key = keys.get(&(ch, k)).cloned().unwrap_or_default();
                let read = self.section_read(ch, &key);
                let skipped = self.section_skipped(ch, &key);
                div()
                    .flex()
                    .flex_col()
                    .gap(look().sp(4.0))
                    .pt(look().sp(8.0))
                    .border_t_1()
                    .border_color(look().rule)
                    .child(
                        div()
                            .text_size(look().fs(12.0))
                            .text_color(look().muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(format!(
                                "Elegido: {}",
                                p.items.get(p.selected).map_or(String::new(), |it| it.label.clone())
                            )),
                    )
                    .child(
                        button(
                            "toggle-read",
                            "l",
                            if read { "Marcar como no leído".into() } else { "Marcar como leído".into() },
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.toc_toggle_read(&TocToggleRead, window, cx))),
                    )
                    .child(
                        button(
                            "toggle-skip",
                            "s",
                            if skipped { "No saltar".into() } else { "Saltar esta sección".into() },
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.toc_toggle_skip(&TocToggleSkip, window, cx))),
                    )
            });
            let source = if p.generated { "índice generado" } else { "índice del libro" };
            let advice = match (p.generated, p.verdict) {
                (false, bl_epub::outline::TocVerdict::Good) => "g: escribir uno con Claude",
                (false, _) => "este índice no sirve bien · g: escribir uno con Claude",
                (true, _) => "g: volver a escribirlo",
            };
            div()
                .key_context("Toc")
                .track_focus(&self.toc_focus)
                .on_action(cx.listener(|this, _: &TocUp, _, cx| this.toc_move(-1, cx)))
                .on_action(cx.listener(|this, _: &TocDown, _, cx| this.toc_move(1, cx)))
                .on_action(cx.listener(Self::toc_open))
                .on_action(cx.listener(Self::toc_close))
                .on_action(cx.listener(Self::toc_generate))
                .on_action(cx.listener(Self::toggle_toc))
                .on_action(cx.listener(Self::prepare_chapter))
                .on_action(cx.listener(Self::prepare_book))
                .on_action(cx.listener(Self::toc_toggle_read))
                .on_action(cx.listener(Self::toc_toggle_skip))
                .flex_none()
                .h_full()
                .w(px(TOC_W))
                .bg(look().sunken)
                .border_r_1()
                .border_color(look().rule)
                .p(look().sp(16.0))
                .flex()
                .flex_col()
                .gap(look().sp(8.0))
                .child(div().text_size(look().fs(16.0)).text_color(look().text).child(format!("Índice · {source}")))
                .child(
                    div()
                        .id("toc-list")
                        .track_scroll(&self.toc_scroll)
                        .flex_1()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .children(self.outline_note.clone().map(|n| div().text_size(look().fs(12.0)).text_color(look().text).child(n)))
                .child(
                    div()
                        .text_size(look().fs(12.0))
                        .text_color(look().muted)
                        .child(format!("↑ ↓ elegir · Enter ir · Esc cerrar · {advice}")),
                )
                .children(marks)
                .children(audio)
        });

        // The sidebar sits beside the page, which moves over for it.
        let last = self.last_page.clone().map(|s| self.last_page_view(&s, cx));
        let marks = self.marks_view(cx);
        let entity_panel = self.entity_panel_view(cx);
        let note = self.note_view(cx);
        let search = self.search_view(cx);
        div()
            .size_full()
            .relative()
            .flex()
            .children(toc_panel)
            .children(marks)
            .children(entity_panel)
            .child(page_view)
            .children(note)
            .children(search)
            .children(last)
    }
}

impl Drop for Reader {
    /// Closing the window mid-chapter still stores the session and the sitting.
    fn drop(&mut self) {
        if let Some(m) = &mut self.measure {
            m.close();
        }
    }
}

/// Minutes as "25 min" or "16 h 20 min".
fn duration(m: i64) -> String {
    if m >= 60 { format!("{} h {:02} min", m / 60, m % 60) } else { format!("{m} min") }
}

/// A thin bar `done` of `total` full, for the voices being generated.
fn progress_bar(done: usize, total: usize, height: f32) -> gpui::Div {
    let frac = if total == 0 { 0.0 } else { (done as f32 / total as f32).clamp(0.0, 1.0) };
    div()
        .w_full()
        .h(px(height))
        .rounded_full()
        .bg(look().tint.alpha(0.08))
        .child(div().h_full().rounded_full().w(gpui::relative(frac)).bg(look().accent))
}

/// The page the voice is on, `progress` (0-1) of the way through a sentence
/// drawn as `rects` (its line pieces, in reading order): measured along the
/// lines' widths, as the voice speaks at an even pace, near enough.
fn page_at(rects: &[bl_layout::PageRect], progress: f32) -> Option<usize> {
    let total: f32 = rects.iter().map(|r| r.width).sum();
    let target = total * progress.clamp(0.0, 1.0);
    let mut run = 0.0;
    for r in rects {
        run += r.width;
        if run >= target {
            return Some(r.page);
        }
    }
    rects.last().map(|r| r.page)
}

#[cfg(test)]
mod spoken_tests {
    use super::page_at;
    use bl_layout::PageRect;

    fn line(page: usize, width: f32) -> PageRect {
        PageRect { page, x: 0.0, y: 0.0, width, height: 20.0 }
    }

    #[test]
    fn a_sentence_over_a_page_break_turns_the_page_when_the_voice_gets_there() {
        // Three lines on page 4, one on page 5: the last quarter is over the page.
        let rects = [line(4, 100.0), line(4, 100.0), line(4, 100.0), line(5, 100.0)];
        assert_eq!(page_at(&rects, 0.0), Some(4));
        assert_eq!(page_at(&rects, 0.7), Some(4));
        assert_eq!(page_at(&rects, 0.8), Some(5));
        assert_eq!(page_at(&rects, 1.0), Some(5));
        assert_eq!(page_at(&[], 0.5), None);
    }
}

/// One section and how much of its audio is on disk.
#[derive(Clone)]
struct SectionAudio {
    section: stretch::Section,
    on_disk: usize,
    total: usize,
}

/// What the contents scan found: each chapter's sections, and the section
/// each contents entry falls in.
#[derive(Default)]
struct SectionMap {
    chapters: std::collections::HashMap<usize, Vec<SectionAudio>>,
    items: Vec<Option<(usize, usize)>>,
}

/// The preparer's group for a section: chapters hold far fewer than a
/// thousand.
fn group_of(chapter: usize, section: usize) -> usize {
    chapter * 1000 + section
}

/// The stretch a note is being written on.
#[derive(Clone)]
struct NoteTarget {
    chapter: usize,
    anchor: String,
    range: std::ops::Range<usize>,
    text: String,
}

/// The book's highlights, in the sidebar.
struct MarksList {
    items: Vec<bl_store::highlights::BookHighlight>,
    selected: usize,
    /// What the last export said.
    notice: Option<String>,
}
