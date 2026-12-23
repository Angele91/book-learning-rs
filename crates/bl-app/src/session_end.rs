//! The end of a reading session («Terminar sesión», `e` in the reader,
//! 2026-12-11): what the sitting came to, Claude's summary of what the voice
//! read, then the study screen with only this session's ideas.
//!
//! Keys: Enter starts the exercises (or, with none, goes to the library);
//! Esc goes to the library.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::mpsc::{Receiver, channel},
};

use bl_store::Store;
use gpui::{App, Context, EventEmitter, FocusHandle, Focusable, Window, actions, div, prelude::*, px};

use crate::study_view::Scope;

use crate::theme::look;

actions!(session_end, [StartExercises, CloseSummary]);


/// What the reader hands over when the session ends.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionReport {
    pub book_id: String,
    pub book_title: String,
    pub language: String,
    /// The chapters the voice read in, in order (from 0).
    pub chapters: Vec<usize>,
    /// The reading time credited in this sitting.
    pub active_ms: i64,
    /// The stretches heard to their end, in order: (chapter, key, title).
    pub stretches: Vec<(i64, String, String)>,
    /// The stretch left half heard: its title and how much of it (%).
    pub partial: Option<(String, u32)>,
    /// What the voice read, paragraph by paragraph.
    pub heard_text: String,
}

impl SessionReport {
    pub fn scope(&self) -> Scope {
        Scope {
            book_id: self.book_id.clone(),
            units: self.stretches.iter().map(|(c, k, _)| (*c, k.clone())).collect(),
        }
    }
}

/// Leaving the summary for the library.
pub struct SummaryClosed;
/// Enter: the study screen with this session's ideas.
pub struct StudySession(pub Scope);

pub type Written = Receiver<Result<Vec<String>, String>>;

/// Claude's summary of `text`, written on a thread of its own.
pub fn summarize_in_background(model: Option<String>, text: String, language: String) -> Written {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let claude = bl_ai::Claude::from_keychain(model);
        let _ = tx.send(bl_ai::summary::write(&claude, &text, &language).map_err(|e| e.to_string()));
    });
    rx
}

#[derive(Debug, Clone, PartialEq)]
enum Points {
    Writing,
    Ready(Vec<String>),
    Failed(String),
    /// The voice read nothing: no call was made.
    Nothing,
}

/// The session's ideas as they stand.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Ideas {
    count: usize,
    /// Stretches whose questions are still being written.
    waiting: usize,
}

pub struct SessionSummary {
    focus: FocusHandle,
    store: Rc<RefCell<Store>>,
    report: SessionReport,
    points: Points,
    written: Option<Written>,
    ideas: Ideas,
    _poll: Option<gpui::Task<()>>,
}

impl EventEmitter<SummaryClosed> for SessionSummary {}
impl EventEmitter<StudySession> for SessionSummary {}

impl Focusable for SessionSummary {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl SessionSummary {
    /// `written` brings Claude's summary; None when there is nothing to
    /// summarize.
    pub fn new(
        store: Rc<RefCell<Store>>,
        report: SessionReport,
        written: Option<Written>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let points = if written.is_some() { Points::Writing } else { Points::Nothing };
        let mut view = SessionSummary {
            focus,
            store,
            report,
            points,
            written,
            ideas: Ideas { count: 0, waiting: 0 },
            _poll: None,
        };
        view.ideas = view.count_ideas();
        view._poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                if this.update(cx, |v, cx| v.poll(cx)).is_err() {
                    break;
                }
            }
        }));
        view
    }

    fn count_ideas(&self) -> Ideas {
        let st = self.store.borrow();
        let scope = self.report.scope();
        let count = st.unit_concepts(&scope.book_id, &scope.units).map_or(0, |c| c.len());
        let waiting = scope
            .units
            .iter()
            .filter(|(c, k)| !st.unit_studied(&scope.book_id, *c, k).unwrap_or(true))
            .count();
        Ideas { count, waiting }
    }

    /// The summary when it arrives, and the ideas as their questions are
    /// written in the background.
    fn poll(&mut self, cx: &mut Context<Self>) {
        if let Some(rx) = &self.written
            && let Ok(result) = rx.try_recv()
        {
            self.written = None;
            self.points = match result {
                Ok(p) if p.is_empty() => Points::Failed("Claude no devolvió ningún punto.".into()),
                Ok(p) => Points::Ready(p),
                Err(e) => Points::Failed(e),
            };
            cx.notify();
        }
        let ideas = self.count_ideas();
        if ideas != self.ideas {
            self.ideas = ideas;
            cx.notify();
        }
    }

    /// There is something to practise, now or once it is written.
    fn has_exercises(&self) -> bool {
        self.ideas.count > 0 || self.ideas.waiting > 0
    }

    /// Stretches heard to their end that left nothing to practise.
    fn bare_stretches(&self) -> Vec<String> {
        let st = self.store.borrow();
        self.report
            .stretches
            .iter()
            .filter(|(c, k, _)| {
                st.unit_studied(&self.report.book_id, *c, k).unwrap_or(false)
                    && st.unit_concepts(&self.report.book_id, &[(*c, k.clone())]).is_ok_and(|v| v.is_empty())
            })
            .map(|(_, _, title)| title.clone())
            .collect()
    }

    fn start(&mut self, _: &StartExercises, _: &mut Window, cx: &mut Context<Self>) {
        if self.has_exercises() {
            cx.emit(StudySession(self.report.scope()));
        } else {
            cx.emit(SummaryClosed);
        }
    }

    fn close(&mut self, _: &CloseSummary, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SummaryClosed);
    }

    /// «Book · chapter 58», or «chapters 58-60».
    fn where_line(&self) -> String {
        let mut parts = vec![crate::library::shown_title(&self.report.book_title)];
        match (self.report.chapters.first(), self.report.chapters.last()) {
            (Some(a), Some(b)) if a == b => parts.push(format!("capítulo {}", a + 1)),
            (Some(a), Some(b)) => parts.push(format!("capítulos {}–{}", a + 1, b + 1)),
            _ => {}
        }
        parts.retain(|p| !p.is_empty());
        parts.join(" · ")
    }

    #[cfg(test)]
    pub fn report(&self) -> &SessionReport {
        &self.report
    }

    #[cfg(test)]
    pub fn points_shown(&self) -> Option<Vec<String>> {
        match &self.points {
            Points::Ready(p) => Some(p.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn notes_shown(&self) -> Vec<String> {
        self.notes()
    }

    /// The muted lines under the summary.
    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if let Some((title, pct)) = &self.report.partial {
            notes.push(format!("«{title}» quedó a medias ({pct} %): sus preguntas llegan cuando lo termines."));
        }
        for title in self.bare_stretches() {
            notes.push(format!("«{title}» no tiene ejercicios: los tramos muy cortos no generan preguntas."));
        }
        if self.report.stretches.is_empty() {
            notes.push("No terminaste ningún tramo, así que esta sesión no tiene ejercicios.".into());
        }
        notes
    }
}

impl Render for SessionSummary {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let minutes = (self.report.active_ms + 30_000) / 60_000;
        let tile = |big: String, small: String| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(look().sp(4.0))
                .px(look().sp(18.0))
                .py(look().sp(16.0))
                .rounded(look().r(8.0))
                .bg(look().card)
                .child(div().text_size(look().fs(26.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(look().text).child(big))
                .child(div().text_size(look().fs(12.0)).text_color(look().muted).child(small))
        };
        let stretches = self.report.stretches.len();
        let tiles = div()
            .flex()
            .gap(look().sp(12.0))
            .child(tile(format!("{minutes} min"), "escuchando".into()))
            .child(tile(
                plural(stretches, "tramo", "tramos"),
                if stretches == 1 { "terminado" } else { "terminados" }.into(),
            ))
            .child(tile(
                plural(self.ideas.count, "idea", "ideas"),
                if self.ideas.waiting > 0 { "preparando más…" } else { "para practicar" }.into(),
            ));

        let muted = |text: String| div().text_size(look().fs(14.0)).text_color(look().muted).child(text);
        let body = match &self.points {
            Points::Writing => muted("Claude está escribiendo el resumen…".into()).into_any_element(),
            Points::Nothing => muted("La voz no leyó nada en esta sesión, así que no hay resumen.".into()).into_any_element(),
            Points::Failed(e) => muted(format!("No se pudo escribir el resumen: {e}")).into_any_element(),
            Points::Ready(points) => div()
                .flex()
                .flex_col()
                .gap(look().sp(10.0))
                .children(points.iter().map(|p| {
                    div()
                        .flex()
                        .gap(look().sp(10.0))
                        .text_size(look().fs(16.0))
                        .line_height(look().fs(24.0))
                        .text_color(look().text)
                        .child(div().text_color(look().muted).child("•"))
                        // min_w_0: without it the line keeps its full width
                        // and is cut at the edge instead of wrapping.
                        .child(div().flex_1().min_w_0().child(p.clone()))
                }))
                .into_any_element(),
        };
        let byline = matches!(self.points, Points::Ready(_))
            .then(|| div().text_size(look().fs(12.0)).text_color(look().muted).child("resumen escrito por Claude"));
        let summary = div()
            .flex()
            .flex_col()
            .gap(look().sp(14.0))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(look().sp(10.0))
                    .child(div().text_size(look().fs(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(look().text).child("Lo que leíste"))
                    .children(byline),
            )
            .child(body)
            .children(self.notes().into_iter().map(|n| div().text_size(look().fs(13.0)).text_color(look().muted).child(n)));

        let button = |id: &'static str, label: String, primary: bool| {
            let b = div()
                .id(id)
                .px(look().sp(20.0))
                .py(look().sp(12.0))
                .rounded(look().r(6.0))
                .text_size(look().fs(15.0))
                .cursor_pointer()
                .child(label);
            if primary {
                b.bg(look().accent).text_color(look().page).font_weight(gpui::FontWeight::SEMIBOLD).hover(|d| d.bg(look().lift(look().accent, 0.1)))
            } else {
                b.border_1().border_color(look().rule).text_color(look().muted).hover(|d| d.text_color(look().text))
            }
        };
        let buttons = if self.has_exercises() {
            let label = if self.ideas.count > 0 && self.ideas.waiting == 0 {
                format!("Empezar {} · Enter", plural(self.ideas.count, "ejercicio", "ejercicios"))
            } else {
                "Empezar ejercicios · Enter".into()
            };
            div()
                .flex()
                .gap(look().sp(12.0))
                .child(button("start", label, true).on_click(cx.listener(|v, _, w, cx| v.start(&StartExercises, w, cx))))
                .child(button("library", "Biblioteca · Esc".into(), false).on_click(cx.listener(|v, _, w, cx| v.close(&CloseSummary, w, cx))))
        } else {
            div().flex().child(
                button("library", "Biblioteca · Enter".into(), true).on_click(cx.listener(|v, _, w, cx| v.close(&CloseSummary, w, cx))),
            )
        };

        div()
            .key_context("SessionSummary")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::start))
            .on_action(cx.listener(Self::close))
            .size_full()
            .bg(look().page)
            .flex()
            .justify_center()
            .child(
                div()
                    .id("session-summary")
                    .w(px(680.0))
                    .pt(look().sp(56.0))
                    .pb(look().sp(48.0))
                    .flex()
                    .flex_col()
                    .gap(look().sp(28.0))
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(look().sp(10.0))
                            .child(div().text_size(look().fs(13.0)).text_color(look().muted).child(self.where_line()))
                            .child(
                                div()
                                    .text_size(look().fs(32.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(look().text)
                                    .child("Sesión terminada"),
                            ),
                    )
                    .child(tiles)
                    .child(summary)
                    .child(buttons),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bl_store::{
        library::{self, Book},
        study::NewConcept,
    };
    use gpui::TestAppContext;

    fn store() -> Rc<RefCell<Store>> {
        let store = Store::open_in_memory().unwrap();
        library::upsert_book(
            store.conn(),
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
        Rc::new(RefCell::new(store))
    }

    fn concept(claim: &str) -> NewConcept {
        NewConcept {
            anchor_id: "b0001".into(),
            claim: claim.into(),
            context: None,
            topic: "tema".into(),
            source_quote: "q".into(),
            importance: 2,
            false_statement: Some(format!("No es cierto que {claim}")),
            question: None,
            why: None,
            suspended: None,
        }
    }

    fn report(stretches: &[(i64, &str, &str)]) -> SessionReport {
        SessionReport {
            book_id: "bk".into(),
            book_title: "Libro".into(),
            language: "es".into(),
            chapters: vec![1],
            active_ms: 16 * 60_000,
            stretches: stretches.iter().map(|(c, k, t)| (*c, k.to_string(), t.to_string())).collect(),
            partial: Some(("Tercero".into(), 62)),
            heard_text: "Texto.".into(),
        }
    }

    fn keys(cx: &mut App) {
        cx.bind_keys(crate::key_bindings());
    }

    #[gpui::test]
    fn the_summary_arrives_and_enter_studies_only_the_sessions_stretches(cx: &mut TestAppContext) {
        let store = store();
        store.borrow_mut().store_unit("bk", 1, "b0000", &[concept("Una."), concept("Dos.")], 1, 0).unwrap();
        // Heard to its end but too short: stored with nothing.
        store.borrow_mut().store_unit("bk", 1, "b0040", &[], 1, 0).unwrap();
        let (tx, rx) = channel();
        cx.update(keys);
        let (view, cx) = cx.add_window_view(|window, cx| {
            SessionSummary::new(store.clone(), report(&[(1, "b0000", "Primero"), (1, "b0040", "Corto")]), Some(rx), window, cx)
        });
        let asked = Rc::new(RefCell::new(Vec::new()));
        let got = asked.clone();
        cx.update(|_, cx| cx.subscribe(&view, move |_, e: &StudySession, _| got.borrow_mut().push(e.0.clone())).detach());
        assert_eq!(view.read_with(cx, |v, _| v.points_shown()), None, "still writing");
        tx.send(Ok(vec!["Primera idea.".into(), "Segunda idea.".into()])).unwrap();
        cx.executor().advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |v, _| v.points_shown()),
            Some(vec!["Primera idea.".to_string(), "Segunda idea.".to_string()])
        );
        assert_eq!(
            view.read_with(cx, |v, _| v.notes_shown()),
            [
                "«Tercero» quedó a medias (62 %): sus preguntas llegan cuando lo termines.",
                "«Corto» no tiene ejercicios: los tramos muy cortos no generan preguntas.",
            ]
        );
        cx.simulate_keystrokes("enter");
        assert_eq!(
            *asked.borrow(),
            [Scope { book_id: "bk".into(), units: vec![(1, "b0000".into()), (1, "b0040".into())] }]
        );
    }

    #[gpui::test]
    fn with_nothing_finished_enter_goes_to_the_library_and_no_summary_is_asked(cx: &mut TestAppContext) {
        let store = store();
        cx.update(keys);
        let (view, cx) = cx.add_window_view(|window, cx| SessionSummary::new(store.clone(), report(&[]), None, window, cx));
        let events = Rc::new(RefCell::new((0, 0)));
        let (a, b) = (events.clone(), events.clone());
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, _: &StudySession, _| a.borrow_mut().0 += 1).detach();
            cx.subscribe(&view, move |_, _: &SummaryClosed, _| b.borrow_mut().1 += 1).detach();
        });
        assert!(view.read_with(cx, |v, _| v.notes_shown()).iter().any(|n| n.starts_with("No terminaste")));
        cx.simulate_keystrokes("enter");
        assert_eq!(*events.borrow(), (0, 1), "Enter leaves: there is nothing to practise");
    }

    #[gpui::test]
    fn a_stretch_still_being_written_counts_as_exercises_coming(cx: &mut TestAppContext) {
        let store = store();
        cx.update(keys);
        let (view, cx) =
            cx.add_window_view(|window, cx| SessionSummary::new(store.clone(), report(&[(1, "b0000", "Primero")]), None, window, cx));
        let asked = Rc::new(RefCell::new(0));
        let got = asked.clone();
        cx.update(|_, cx| cx.subscribe(&view, move |_, _: &StudySession, _| *got.borrow_mut() += 1).detach());
        assert_eq!(view.read_with(cx, |v, _| v.ideas), Ideas { count: 0, waiting: 1 });
        // The worker stores the stretch's ideas; the count follows.
        store.borrow_mut().store_unit("bk", 1, "b0000", &[concept("Una.")], 1, 0).unwrap();
        cx.executor().advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.ideas), Ideas { count: 1, waiting: 0 });
        cx.simulate_keystrokes("escape");
        cx.simulate_keystrokes("enter");
        assert_eq!(*asked.borrow(), 1);
    }
}
