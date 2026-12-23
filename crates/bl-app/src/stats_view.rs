//! The statistics screen (v1's `StatsView`): today against the goal, the
//! streak, words this week, twelve weeks of days, the weekly pace, each book,
//! and the recent sessions. Everything is derived (`bl_core::stats`) from the
//! stored sessions, so it is never out of step with them.
//!
//! What waits for study (M7): the XP figures and "reading against recall".

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

use bl_core::stats::{
    self, BookStats, SessionRow, calendar_days, coverage_of, cpm_of, eta_ms, overview,
    weekly_pace, words_per_minute,
};
use bl_store::Store;
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, Hsla, SharedString, Window, actions, canvas, div, fill, point,
    prelude::*, px, size,
};

use crate::measure::{now_ms, tz_offset_min};

use crate::theme::look;

actions!(stats, [CloseStats]);

pub struct StatsClosed;

const DAY_MS: i64 = 86_400_000;

/// One book's reading: the stats table's row, and the library card's line.
#[derive(Clone)]
pub struct BookLine {
    pub book_id: String,
    pub title: String,
    pub active_ms: i64,
    /// 0..1 of the book less what was set aside; 1 once marked finished.
    pub coverage: f64,
    pub wpm: i64,
    /// Days to the end at the reader's pace, when there is enough to go on.
    pub eta_days: Option<f64>,
    pub last: Option<String>,
}

struct SessionLine {
    day: String,
    title: String,
    chapter: i64,
    minutes: f64,
    wpm: i64,
}

pub struct StatsView {
    focus: FocusHandle,
    store: Rc<RefCell<Store>>,
    /// The missed day guarding would carry the streak over, when one is
    /// offered (at most once a week).
    guardable: Option<String>,
    goal_ms: i64,
    today_ms: i64,
    streak: i64,
    week_words: i64,
    total_ms: i64,
    median_wpm: i64,
    days: Vec<(String, i64)>,
    pace: Vec<(String, i64)>,
    books: Vec<BookLine>,
    recent: Vec<SessionLine>,
    /// Reading against recall: three sentences, or why there are none yet.
    recall: Vec<String>,
}

impl EventEmitter<StatsClosed> for StatsView {}

impl Focusable for StatsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Total characters of a book's paragraphs (UTF-16 units, as v1 measured),
/// for how much of it has been read.
pub fn chars_total(path: &str) -> i64 {
    let Ok(epub) = bl_epub::Epub::open(path) else { return 0 };
    chapter_chars(&epub).iter().sum()
}

/// The same, chapter by chapter.
pub fn chapter_chars(epub: &bl_epub::Epub) -> Vec<i64> {
    (0..epub.spine.len())
        .map(|i| {
            epub.chapter(i)
                .map(|ch| bl_epub::blocks(&ch.body).iter().map(|b| b.text_len() as i64).sum())
                .unwrap_or(0)
        })
        .collect()
}

impl StatsView {
    /// Keeps the streak through the offered day, and counts it again.
    fn guard(&mut self, cx: &mut Context<Self>) {
        let Some(day) = self.guardable.take() else { return };
        let st = self.store.borrow();
        let now = now_ms();
        if st.guard_day(&day, now).is_ok() {
            let sessions = st.session_rows().unwrap_or_default();
            let guarded = st.guarded_days().unwrap_or_default();
            self.streak = overview(&sessions, now, tz_offset_min(), self.goal_ms, &guarded).streak;
        }
        cx.notify();
    }

    pub fn new(
        store: Rc<RefCell<Store>>,
        totals_cache: &mut HashMap<String, i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let st = store.borrow();
        let now = now_ms();
        let tz = tz_offset_min();
        let goal_ms = crate::prefs::daily_goal_ms(&st);
        let sessions: Vec<SessionRow> = st.session_rows().unwrap_or_default();
        let guarded = st.guarded_days().unwrap_or_default();
        let ov = overview(&sessions, now, tz, goal_ms, &guarded);
        let guard_due = st
            .last_guard_at()
            .ok()
            .flatten()
            .is_none_or(|at| now - at >= stats::GUARD_EVERY_DAYS * DAY_MS);
        let guardable = guard_due
            .then(|| stats::day_to_guard(&ov.days, now, tz, goal_ms, &guarded))
            .flatten();
        let library = st.library().unwrap_or_default();
        let titles: HashMap<String, (String, String, String)> = library
            .iter()
            .map(|e| {
                (
                    e.book.id.clone(),
                    (
                        e.book.title.clone(),
                        e.book.language.clone().unwrap_or_default(),
                        e.book.file_path.clone(),
                    ),
                )
            })
            .collect();
        let lang_of = |id: &str| titles.get(id).map(|t| t.1.clone()).unwrap_or_default();

        let week_words = week_words(&sessions, &library, now, tz);

        let books = book_lines(&st, totals_cache, &sessions, &ov.days, &library, now, tz);
        let recall = recall_sentences(&st.recall_links().unwrap_or_default());

        let mut recent: Vec<SessionLine> = Vec::new();
        {
            let mut stmt = st
                .conn()
                .prepare(
                    "SELECT book_id, chapter_index, started_at, active_ms, chars_seen, tz_offset_min
                     FROM reading_sessions ORDER BY started_at DESC LIMIT 8",
                )
                .expect("recent sessions");
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })
                .expect("recent sessions");
            for (book, chapter, at, ms, chars, tz) in rows.flatten() {
                let lang = lang_of(&book);
                recent.push(SessionLine {
                    day: stats::local_day_key(at, tz),
                    title: titles.get(&book).map(|t| t.0.clone()).unwrap_or_default(),
                    chapter: chapter + 1,
                    minutes: ms as f64 / 60_000.0,
                    wpm: words_per_minute(cpm_of(chars, ms), &lang, None),
                });
            }
        }

        let days = twelve_weeks(&ov.days, now, tz);
        let pace = weekly_pace(&sessions, now, tz, 12)
            .into_iter()
            .map(|w| (w.week, words_per_minute(w.cpm, "es", None)))
            .collect();

        drop(st);
        StatsView {
            focus,
            store,
            guardable,
            goal_ms,
            today_ms: ov.today_ms,
            streak: ov.streak,
            week_words,
            total_ms: ov.total_ms,
            median_wpm: words_per_minute(ov.median_cpm, "es", None),
            days,
            pace,
            books,
            recent,
            recall,
        }
    }
}

/// Each book read so far: time, coverage, speed and days left, in the order
/// the store gives (most read first). `totals` caches each book's length.
pub fn book_lines(
    st: &Store,
    totals_cache: &mut HashMap<String, i64>,
    sessions: &[SessionRow],
    days: &[bl_core::stats::Day],
    library: &[bl_store::LibraryEntry],
    now: i64,
    tz: i64,
) -> Vec<BookLine> {
    let titles: HashMap<String, (String, String, String)> = library
        .iter()
        .map(|e| {
            (
                e.book.id.clone(),
                (e.book.title.clone(), e.book.language.clone().unwrap_or_default(), e.book.file_path.clone()),
            )
        })
        .collect();
    // The reader's usual day: the median of the days with reading in the
    // last four weeks (what the finish estimate divides by).
    let recent_days: Vec<f64> = calendar_days(days, now, tz, 4)
        .iter()
        .filter(|d| d.active_ms > 0)
        .map(|d| d.active_ms as f64)
        .collect();
    let median_daily = stats::median(&recent_days);

    let mut books = Vec::new();
    for t in st.book_totals().unwrap_or_default() {
        let Some((title, lang, path)) = titles.get(&t.book_id) else { continue };
        let cpms: Vec<f64> = sessions
            .iter()
            .filter(|s| s.book_id == t.book_id && s.active_ms > 0 && s.chars_seen > 0)
            .map(|s| cpm_of(s.chars_seen, s.active_ms))
            .collect();
        let median_cpm = stats::median(&cpms);
        let total = *totals_cache.entry(t.book_id.clone()).or_insert_with(|| chars_total(path));
        let bs = BookStats {
            sessions: t.sessions,
            chars_total: total,
            chars_skipped: st.skipped_chars(&t.book_id).unwrap_or(0),
            chars_covered: t.chars_new,
            median_cpm: (median_cpm > 0.0).then_some(median_cpm),
        };
        let finished = library.iter().any(|e| e.book.id == t.book_id && e.finished_at.is_some());
        books.push(BookLine {
            book_id: t.book_id.clone(),
            title: title.clone(),
            active_ms: t.active_ms,
            coverage: if finished { 1.0 } else { coverage_of(&bs) },
            wpm: words_per_minute(median_cpm, lang, None),
            eta_days: if finished { None } else { eta_ms(&bs, median_daily).map(|ms| ms as f64 / DAY_MS as f64) },
            last: t.last_read_at.map(|at| stats::local_day_key(at, tz)),
        });
    }
    books
}

/// Words read in the last seven local days (characters seen, in words of
/// each book's language).
pub fn week_words(sessions: &[SessionRow], library: &[bl_store::LibraryEntry], now: i64, tz: i64) -> i64 {
    let lang_of = |id: &str| {
        library
            .iter()
            .find(|e| e.book.id == id)
            .and_then(|e| e.book.language.clone())
            .unwrap_or_default()
    };
    let week: HashSet<String> = (0..7).map(|i| stats::local_day_key(now - i * DAY_MS, tz)).collect();
    sessions
        .iter()
        .filter(|s| week.contains(&stats::local_day_key(s.started_at, s.tz_offset_min)))
        .map(|s| (s.chars_seen as f64 / stats::chars_per_word(&lang_of(&s.book_id))).round() as i64)
        .sum()
}

/// The last twelve weeks of days, oldest first: (day, ms read).
pub fn twelve_weeks(days: &[bl_core::stats::Day], now: i64, tz: i64) -> Vec<(String, i64)> {
    calendar_days(days, now, tz, 12).into_iter().map(|d| (d.day, d.active_ms)).collect()
}

/// Weeks as columns, days as rows, each square shaded by how much of the
/// goal it reached.
pub fn calendar(days: Vec<(String, i64)>, goal: i64, cell: f32, gap: f32) -> impl IntoElement {
    let cols = days.len().div_ceil(7).max(1) as f32;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for (i, (_, ms)) in days.iter().enumerate() {
                let (col, row) = (i / 7, i % 7);
                let at = bounds.origin + point(px(col as f32 * (cell + gap)), px(row as f32 * (cell + gap)));
                window.paint_quad(fill(gpui::Bounds::new(at, size(px(cell), px(cell))), shade(*ms, goal)));
            }
        },
    )
    .w(px(cols * (cell + gap)))
    .h(px(7.0 * (cell + gap)))
}

/// Reading against recall as three sentences, each with its n (v1's §8: a
/// number without an n is a superstition). Below twenty chapters it says to
/// take it as a hint; below eight, or with no other side, it says nothing.
pub fn recall_sentences(links: &[bl_core::recall::ChapterLink]) -> Vec<String> {
    use bl_core::recall::{MIN_SPLIT_CHAPTERS, SplitKind, recall_splits};
    let pct = |r: f64| (r * 100.0).round() as i64;
    let mut out = Vec::new();
    for s in recall_splits(links) {
        if !s.enough {
            continue;
        }
        let hint = if s.n < 20 { ", tómalo como pista" } else { "" };
        let (a, b) = (pct(s.above.again_rate), pct(s.below.again_rate));
        out.push(match s.kind {
            SplitKind::Speed => format!(
                "Tus capítulos rápidos (más de {} palabras por minuto) volvieron con «otra vez» el {a} % de las veces; el resto, el {b} %. {} capítulos{hint}.",
                words_per_minute(s.threshold, "es", None),
                s.n
            ),
            SplitKind::Voice => format!(
                "Los capítulos sobre todo escuchados volvieron con «otra vez» el {a} %; los sobre todo leídos, el {b} %. {} capítulos{hint}.",
                s.n
            ),
            SplitKind::Spacing => {
                let d = s.threshold.round().max(1.0) as i64;
                let days = if d == 1 { "1 día".to_string() } else { format!("{d} días") };
                format!(
                    "Cuando respondiste más de {days} después de leer, el {a} % fue «otra vez»; antes, el {b} %. {} capítulos{hint}.",
                    s.n
                )
            }
        });
    }
    if out.is_empty() {
        let joined = links.iter().filter(|l| l.cpm.is_some() && l.attempts > 0).count();
        out.push(format!(
            "Aún no hay bastante: hacen falta {MIN_SPLIT_CHAPTERS} capítulos leídos con el reloj y con ideas respondidas (tienes {joined})."
        ));
    }
    out
}

fn figure(value: String, label: &str) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(look().sp(4.0))
        .p(look().sp(16.0))
        .rounded(look().r(6.0))
        .bg(look().card)
        .min_w(px(150.0))
        .child(div().text_size(look().fs(28.0)).text_color(look().text).child(value))
        .child(div().text_size(look().fs(12.0)).text_color(look().muted).child(label.to_string()))
}

fn heading(t: &str) -> impl IntoElement {
    div().mt(look().sp(8.0)).text_size(look().fs(15.0)).text_color(look().text).child(t.to_string())
}

/// A day's square: empty, part of the goal, or the goal met.
fn shade(ms: i64, goal: i64) -> Hsla {
    let base: Hsla = look().accent.into();
    if ms <= 0 {
        look().card.into()
    } else {
        let f = (ms as f32 / goal.max(1) as f32).min(1.0);
        base.opacity(0.25 + 0.75 * f)
    }
}

/// `2026-12-08` as `8/12`.
fn short_day(key: &str) -> String {
    let mut parts = key.split('-').skip(1);
    match (parts.next(), parts.next()) {
        (Some(m), Some(d)) => format!("{}/{}", d.trim_start_matches('0'), m.trim_start_matches('0')),
        _ => key.to_string(),
    }
}

fn hours(ms: i64) -> String {
    let m = ms / 60_000;
    if m >= 60 { format!("{} h {:02} min", m / 60, m % 60) } else { format!("{m} min") }
}

impl Render for StatsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let goal = self.goal_ms;
        // 12 weeks of days: columns are weeks, rows the days in order.
        let days = self.days.clone();
        let calendar = calendar(days, goal, 16.0, 4.0);

        // The weekly pace, as a line over twelve weeks.
        let pace = self.pace.clone();
        let max_wpm = pace.iter().map(|p| p.1).max().unwrap_or(0).max(1) as f32;
        let sparkline = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let n = pace.len().max(2) as f32;
                for (i, (_, wpm)) in pace.iter().enumerate() {
                    if *wpm <= 0 {
                        continue;
                    }
                    let x = i as f32 / (n - 1.0) * (w - 8.0);
                    let y = h - (*wpm as f32 / max_wpm) * (h - 8.0) - 4.0;
                    window.paint_quad(fill(
                        gpui::Bounds::new(bounds.origin + point(px(x), px(y)), size(px(8.0), px(8.0))),
                        look().accent,
                    ));
                }
            },
        )
        .w(px(360.0))
        .h(px(80.0));
        let last_pace = self.pace.iter().rev().find(|p| p.1 > 0).map(|p| p.1).unwrap_or(0);

        let book_rows = self.books.iter().map(|b| {
            let cells: [(String, f32); 6] = [
                (b.title.clone(), 300.0),
                (hours(b.active_ms), 110.0),
                (format!("{:.0} %", b.coverage * 100.0), 70.0),
                (if b.wpm > 0 { b.wpm.to_string() } else { "—".into() }, 60.0),
                (
                    match b.eta_days {
                        Some(d) if d < 1.5 => "1 día".into(),
                        Some(d) => format!("{:.0} días", d),
                        None => "—".into(),
                    },
                    80.0,
                ),
                (b.last.clone().unwrap_or_default(), 100.0),
            ];
            div().flex().py(look().sp(4.0)).text_size(look().fs(13.0)).text_color(look().text).children(
                cells.into_iter().map(|(t, w)| {
                    div()
                        .w(px(w))
                        .flex_none()
                        .pr(look().sp(12.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(SharedString::from(t))
                }),
            )
        });
        let header = ["Libro", "Tiempo", "Visto", "ppm", "Faltan", "Último"];
        let widths = [300.0, 110.0, 70.0, 60.0, 80.0, 100.0];
        let book_header = div().flex().text_size(look().fs(12.0)).text_color(look().muted).children(
            header
                .iter()
                .zip(widths)
                .map(|(h, w)| div().w(px(w)).flex_none().child(h.to_string())),
        );

        let sessions = self.recent.iter().map(|s| {
            div().text_size(look().fs(13.0)).text_color(look().text).child(SharedString::from(format!(
                "{} · {} · cap. {} · {:.0} min · {} ppm",
                s.day, s.title, s.chapter, s.minutes, s.wpm
            )))
        });

        div()
            .key_context("Stats")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseStats, _, cx| cx.emit(StatsClosed)))
            .id("stats")
            .size_full()
            .overflow_y_scroll()
            .bg(look().page)
            .p(look().sp(40.0))
            .flex()
            .flex_col()
            .gap(look().sp(14.0))
            .child(div().text_size(look().fs(24.0)).text_color(look().text).child("Estadísticas"))
            .child(
                div()
                    .flex()
                    .gap(look().sp(12.0))
                    .child(figure(
                        format!("{} / {}", self.today_ms / 60_000, self.goal_ms / 60_000),
                        "minutos hoy / meta",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(look().sp(6.0))
                            .child(figure(self.streak.to_string(), "días seguidos con la meta"))
                            .children(self.guardable.clone().map(|day| {
                                div()
                                    .id("guard-day")
                                    .px(look().sp(10.0))
                                    .py(look().sp(6.0))
                                    .rounded(look().r(6.0))
                                    .border_1()
                                    .border_color(look().accent)
                                    .text_size(look().fs(12.0))
                                    .text_color(look().text)
                                    .cursor_pointer()
                                    .hover(|d| d.bg(look().card))
                                    .tooltip(crate::tooltip::tip(
                                        "Cuenta ese día como cumplido: una vez por semana",
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| this.guard(cx)))
                                    .child(format!("Proteger el {}", short_day(&day)))
                            })),
                    )
                    .child(figure(self.week_words.to_string(), "palabras esta semana"))
                    .child(figure(hours(self.total_ms), "en total"))
                    .child(figure(
                        if self.median_wpm > 0 { self.median_wpm.to_string() } else { "—".into() },
                        "palabras por minuto",
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(look().sp(40.0))
                    .child(div().flex().flex_col().gap(look().sp(8.0)).child(heading("Últimas 12 semanas")).child(calendar))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(look().sp(8.0))
                            .child(heading("Ritmo semanal"))
                            .child(sparkline)
                            .child(
                                div()
                                    .text_size(look().fs(12.0))
                                    .text_color(look().muted)
                                    .child(format!("esta semana: {last_pace} ppm")),
                            ),
                    ),
            )
            .child(heading("Lectura frente a recuerdo"))
            .children(self.recall.iter().map(|line| {
                div().max_w(px(760.0)).text_size(look().fs(14.0)).line_height(look().fs(21.0)).text_color(look().text).child(line.clone())
            }))
            .child(heading("Por libro"))
            .child(book_header)
            .children(book_rows)
            .child(heading("Sesiones recientes"))
            .children(sessions)
            .child(div().text_size(look().fs(12.0)).text_color(look().muted).child("Esc vuelve a la biblioteca"))
    }
}

#[cfg(test)]
mod recall_tests {
    use super::recall_sentences;
    use bl_core::recall::ChapterLink;

    fn link(cpm: f64, again: i64) -> ChapterLink {
        ChapterLink {
            book_id: "b".into(),
            chapter_index: 0,
            cpm: Some(cpm),
            listened_share: 1.0,
            read_at: Some(0),
            first_answered_at: Some(86_400_000),
            attempts: 10,
            again,
        }
    }

    #[test]
    fn says_why_there_is_nothing_yet_then_the_speed_sentence_with_its_n() {
        let few: Vec<_> = (0..3).map(|i| link(1_000.0 + i as f64, 1)).collect();
        assert!(recall_sentences(&few)[0].contains("tienes 3"));
        let mut many = Vec::new();
        for i in 0..4 {
            many.push(link(2_000.0 + i as f64, 4));
            many.push(link(1_000.0 + i as f64, 1));
        }
        let out = recall_sentences(&many);
        assert!(out[0].contains("el 40 %") && out[0].contains("el 10 %") && out[0].contains("8 capítulos, tómalo como pista"), "{out:?}");
    }
}
