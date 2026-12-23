//! The study screen (`docs/exercises.md`): what is due, one concept at a
//! time, asked at its rung — true/false, or a written question marked by the
//! model — with the idea always shown after answering.
//!
//! Keys: `v`/`f` true or false; type and Enter for a written answer; Tab is
//! «no lo sé» (first the topic, then the idea, counted as a miss without
//! penalty beyond the schedule); after answering, 1-4 change the grade, Enter
//! goes on, `x` turns the exercise down; Esc back to the library.
//!
//! Every kind of turn is an exercise plugin (`crate::plugins`): each
//! concept gets one of those switched on, picked by the concept and how many
//! times it was answered, so a concept is asked a different way each time.
//! Above every question, where it comes from (book, chapter, section);
//! `p` shows what the book says just before the idea (never the idea's
//! own sentence, which is the answer), and a right answer after it counts
//! as «difícil». Their keys: Space turns a card; 1-6 pick an option or a piece; Backspace
//! takes back the last piece; ← → (or v/f) put a statement in its box. Every
//! turn says at the top what to do and with which keys.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};

use bl_ai::Claude;
use bl_ai::marking::{self, Marking};
use bl_core::reward::{self, Reward};
use bl_core::srs::{self, Grade, Tier};
use bl_store::Store;
use bl_store::study::{Attempt, Concept, Exercise};

use crate::plugins::{self, cloze::Cloze, match_pairs::Pairs, word_tiles::Tiles};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Window, actions, div, prelude::*, px,
};

use crate::answer_box::AnswerBox;
use crate::measure::now_ms;
use crate::sounds::{Cue, Sounds};
use crate::study_jobs::{Job, StudyJobs};

use crate::theme::look;

actions!(
    study,
    [
        AnswerTrue, AnswerFalse, Submit, DontKnow, Next, Reject, CloseStudy, Grade1, Grade2, Grade3, Grade4, Pick5, Pick6,
        BetUp, BetDown, Flip, TakeBack, ShowPassage, AddNote, AddSessionNote, SaveNote, CancelNote
    ]
);

pub struct StudyClosed;

/// A reading session's stretches (`crate::session_end`): the screen asks
/// their ideas, due or not and past the day's cap on new ones, and nothing
/// else.
#[derive(Debug, Clone, PartialEq)]
pub struct Scope {
    pub book_id: String,
    /// (chapter, stretch key), in the order they were heard.
    pub units: Vec<(i64, String)>,
}


/// How many due concepts one opening loads; more come as these are answered.
const BATCH: usize = 40;
/// Concepts sent at once to have their missing exercises written.
const PREPARE: usize = 10;


#[derive(Debug, Clone, PartialEq)]
enum Ask {
    /// `statement` is the claim when `shown_true`, else the false statement.
    TrueFalse { exercise: Exercise, statement: String, shown_true: bool },
    /// A written answer marked by the model. No exercise asks this way
    /// since free writing was dropped (2026-12-10) and the own-example
    /// plugin was removed; the marking path stays for when one does.
    #[allow(dead_code)]
    Written { exercise: Exercise, question: String },
    /// «Find the lie» (plugin): three statements, two ideas of the chapter
    /// and this concept's false statement at `lie`.
    Lie { exercise: Exercise, options: Vec<String>, lie: usize },
    /// The exercise plugins (`crate::plugins`).
    Flip { exercise: Exercise, front: String },
    Cloze { exercise: Exercise, cloze: Cloze },
    Match { exercise: Exercise, pairs: Pairs },
    Tiles { exercise: Exercise, tiles: Tiles },
}

impl Ask {
    /// The kind stored with the answer.
    fn kind(&self) -> &'static str {
        match self {
            Ask::TrueFalse { .. } => "tf",
            Ask::Written { .. } => "recall",
            Ask::Lie { .. } => "lie",
            Ask::Flip { .. } => "flip",
            Ask::Cloze { .. } => "cloze",
            Ask::Match { .. } => "match",
            Ask::Tiles { .. } => "tiles",
        }
    }

    fn exercise(&self) -> &Exercise {
        match self {
            Ask::TrueFalse { exercise, .. }
            | Ask::Written { exercise, .. }
            | Ask::Lie { exercise, .. }
            | Ask::Flip { exercise, .. }
            | Ask::Cloze { exercise, .. }
            | Ask::Match { exercise, .. }
            | Ask::Tiles { exercise, .. } => exercise,
        }
    }

    /// The reader sets the grade after seeing the idea (1-4), so the answer
    /// is stored when they move on, not when it is shown.
    fn self_graded(&self) -> bool {
        matches!(self, Ask::Written { .. } | Ask::Flip { .. })
    }

    /// How many things 1-6 choose from while asking, if any.
    fn choices(&self) -> usize {
        match self {
            Ask::Lie { options, .. } => options.len(),
            Ask::Cloze { cloze, .. } => cloze.options.len(),
            Ask::Match { pairs, .. } => pairs.claims.len(),
            Ask::Tiles { tiles, .. } => tiles.tiles.len(),
            _ => 0,
        }
    }
}

/// What each bet wins and loses (certainty-based marking): low, mid, sure.
const STAKES: [(i64, i64); 3] = [(1, 0), (2, -2), (3, -6)];

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    Asking,
    /// The model is marking the written answer.
    Marking,
    Revealed { grade: Grade, model_grade: Option<Grade>, right: bool, marking: Option<Marking>, response: Option<String> },
    /// Typing the reason for turning the exercise down.
    Rejecting { grade: Grade, model_grade: Option<Grade>, right: bool, response: Option<String> },
}

struct Turn {
    concept: Concept,
    ask: Ask,
    phase: Phase,
    started: i64,
    /// «No lo sé»: 0 none, 1 topic shown, 2 idea shown.
    hint: u8,
    /// The answer is stored: once per turn, whatever path got there.
    recorded: bool,
    /// «Find the lie»: how sure the reader says they are (0..3) and which
    /// statement they picked.
    bet: usize,
    picked: Option<usize>,
    /// «Empareja»: the topic chosen, waiting for its idea, and the idea
    /// joined to each topic.
    sel: Option<usize>,
    joined: Vec<Option<usize>>,
    /// «Empareja» says at once whether a pair is right: a right one stays,
    /// a wrong one shows red until the next pick and makes the turn a miss.
    wrong: Option<(usize, usize)>,
    missed: bool,
    /// «Construye la frase»: the pieces placed, in order.
    placed: Vec<usize>,
    /// «Con cuenta atrás»: when the statement goes, and whether it went.
    deadline: Option<i64>,
    timed_out: bool,
    /// Where the idea comes from, as the line above the question shows it.
    source: String,
    /// `p`: what the book says just before the idea, and whether it was
    /// looked at before answering.
    lead_in: Option<String>,
    peeked: bool,
    /// Why the idea holds, shown with it once answered.
    why: Option<String>,
}

impl Turn {
    fn new(concept: Concept, ask: Ask, deadline: Option<i64>, source: String, lead_in: Option<String>, why: Option<String>) -> Self {
        let joined = match &ask {
            Ask::Match { pairs, .. } => vec![None; pairs.topics.len()],
            _ => Vec::new(),
        };
        Turn {
            concept,
            ask,
            phase: Phase::Asking,
            started: now_ms(),
            hint: 0,
            recorded: false,
            bet: 0,
            picked: None,
            sel: None,
            joined,
            wrong: None,
            missed: false,
            placed: Vec::new(),
            deadline,
            timed_out: false,
            source,
            lead_in,
            peeked: false,
            why,
        }
    }
}

pub struct StudyView {
    focus: FocusHandle,
    store: Rc<RefCell<Store>>,
    jobs: StudyJobs,
    sounds: Sounds,
    answer: Entity<AnswerBox>,
    queue: Vec<Concept>,
    turn: Option<Turn>,
    /// Concepts already sent to have exercises written, this opening.
    preparing: HashSet<String>,
    seen_jobs: u64,
    combo: u32,
    xp: i64,
    answered: usize,
    /// «Find the lie»: points won and lost on bets this opening.
    bet_points: i64,
    right: usize,
    last_reward: Option<Reward>,
    climbed: bool,
    marking: Option<Receiver<Result<(Marking, Grade), String>>>,
    note: Option<String>,
    /// The tutor plugin: how much each kind of exercise is wanted (empty
    /// when it is off), and what it changed, shown until the first answer.
    tutor: std::collections::BTreeMap<String, f32>,
    tutor_card: Vec<String>,
    /// `n` / `N`: a note being written, on this exercise (false) or on all
    /// of them (true), and how many were left this opening.
    noting: Option<(bool, Entity<AnswerBox>)>,
    notes_left: usize,
    _poll: Option<gpui::Task<()>>,
    /// Per (book, chapter), the first-interval scale reading against recall
    /// supports (`bl_core::recall::reading_lever`); absent means 1.
    lever: std::collections::HashMap<(String, i64), f64>,
    /// The paragraphs of chapters already asked from, for `p`.
    chapters: std::collections::HashMap<(String, i64), Vec<bl_epub::Block>>,
    /// Only a reading session's ideas, when opened from its summary.
    scope: Option<Scope>,
    /// With a scope: the ideas already put in the queue this opening, so a
    /// reload adds only those that came since.
    queued: HashSet<String>,
}

impl EventEmitter<StudyClosed> for StudyView {}

impl Focusable for StudyView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Half true, half false, decided by the code: alternates with each answer.
fn shows_true(concept: &Concept) -> bool {
    let seed: u32 = concept.id.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    seed.wrapping_add(concept.schedule.reps).is_multiple_of(2)
}

/// A label as a reader would write it: the all-capitals headings of some
/// books in sentence case.
fn readable(label: &str) -> String {
    let t = label.trim();
    if t.chars().any(char::is_lowercase) {
        return t.to_string();
    }
    let lower = t.to_lowercase();
    let mut out = String::new();
    let mut first = true;
    for ch in lower.chars() {
        if first && ch.is_alphabetic() {
            out.extend(ch.to_uppercase());
            first = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// «Book · chapter · section» for a concept: from the generated index when
/// the book has one, else the book alone.
fn source_line(store: &Store, c: &Concept) -> String {
    let book = store.book(&c.book_id).ok().flatten().map(|b| crate::library::shown_title(&b.title)).unwrap_or_default();
    let outline = store.outline(&c.book_id).unwrap_or_default();
    let at = outline
        .iter()
        .position(|e| e.chapter_index == c.chapter_index && e.anchor_id == c.unit_key)
        .or_else(|| outline.iter().rposition(|e| e.chapter_index <= c.chapter_index));
    let mut parts = vec![book];
    if let Some(at) = at {
        let chapter = outline[..=at].iter().rposition(|e| e.depth == 0).map(|i| readable(&outline[i].label));
        let section = readable(&outline[at].label);
        if let Some(ch) = chapter.filter(|ch| *ch != section) {
            parts.push(ch);
        }
        parts.push(section);
    }
    parts.retain(|p| !p.is_empty());
    parts.join(" · ")
}

fn roll() -> f64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    (nanos % 1000) as f64 / 1000.0
}

impl StudyView {
    /// Everything due (tests; the app opens it through [`Self::scoped`]).
    #[cfg(test)]
    pub fn new(store: Rc<RefCell<Store>>, jobs: StudyJobs, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::scoped(store, jobs, None, window, cx)
    }

    /// The same screen; with `scope`, only that reading session's ideas.
    pub fn scoped(
        store: Rc<RefCell<Store>>,
        jobs: StudyJobs,
        scope: Option<Scope>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let volume = std::env::var("BL_VOLUME").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let xp = store.borrow().total_xp().unwrap_or(0);
        // The reading lever, folded once per opening: fast-read chapters
        // come back sooner the first time, when the evidence says so.
        let lever = {
            let links = store.borrow().recall_links().unwrap_or_default();
            let splits = bl_core::recall::recall_splits(&links);
            links
                .iter()
                .map(|l| ((l.book_id.clone(), l.chapter_index), bl_core::recall::reading_lever(&splits, l.cpm)))
                .filter(|(_, scale)| *scale < 1.0)
                .collect()
        };
        let answer = cx.new(|cx| AnswerBox::new("Escribe la idea con tus palabras…", cx));
        let seen_jobs = jobs.snapshot().finished;
        let (tutor, tutor_card) = if plugins::on(&store.borrow(), plugins::tutor::MANIFEST.id) {
            plugins::tutor::open(&store.borrow(), now_ms())
        } else {
            Default::default()
        };
        let mut view = StudyView {
            focus,
            store,
            jobs,
            sounds: Sounds::new(volume),
            answer,
            queue: Vec::new(),
            turn: None,
            preparing: HashSet::new(),
            seen_jobs,
            combo: 0,
            xp,
            answered: 0,
            bet_points: 0,
            right: 0,
            last_reward: None,
            climbed: false,
            marking: None,
            note: None,
            tutor,
            tutor_card,
            noting: None,
            notes_left: 0,
            _poll: None,
            lever,
            chapters: std::collections::HashMap::new(),
            scope,
            queued: HashSet::new(),
        };
        view.reload();
        view.next_turn(window, cx);
        view._poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                if this.update_in(cx, |v, window, cx| v.poll(window, cx)).is_err() {
                    break;
                }
            }
        }));
        view
    }

    /// New concepts that may still be started today: the cap, less those
    /// already answered today and those already waiting in this queue.
    fn new_allowed(&self) -> usize {
        let now = now_ms();
        let since = bl_core::stats::local_day_start(now, crate::measure::tz_offset_min());
        let started = self.store.borrow().introduced_since(since).unwrap_or(0);
        let waiting = self
            .queue
            .iter()
            .chain(self.turn.iter().map(|t| &t.concept))
            .filter(|c| c.schedule.state == bl_core::srs::State::New)
            .count();
        crate::prefs::new_per_day(&self.store.borrow()).saturating_sub(started + waiting)
    }

    fn reload(&mut self) {
        if let Some(scope) = &self.scope {
            // The session's ideas once each: what is already queued, asked
            // or coming back after a miss stays as it is.
            let found = self.store.borrow().unit_concepts(&scope.book_id, &scope.units).unwrap_or_default();
            let current = self.turn.as_ref().map(|t| t.concept.id.clone());
            for c in found {
                if Some(&c.id) != current.as_ref() && self.queued.insert(c.id.clone()) {
                    self.queue.push(c);
                }
            }
            return;
        }
        self.queue.clear();
        let allowed = self.new_allowed();
        let due = self.store.borrow().due_concepts(now_ms(), BATCH, allowed).unwrap_or_default();
        let current = self.turn.as_ref().map(|t| t.concept.id.clone());
        self.queue = due.into_iter().filter(|c| Some(&c.id) != current.as_ref()).collect();
        // The by_book plugin: one book's ideas together, the current book first.
        if plugins::on(&self.store.borrow(), plugins::by_book::MANIFEST.id) {
            let queue = std::mem::take(&mut self.queue);
            let first = self.turn.as_ref().map(|t| t.concept.book_id.clone());
            let mut grouped = plugins::by_book::group(queue, |c| c.book_id.as_str());
            if let Some(b) = first {
                grouped.sort_by_key(|c| c.book_id != b);
            }
            self.queue = grouped;
        }
    }

    /// With the by_book plugin on: the book being studied and how many of
    /// its ideas are left after this one.
    fn book_now(&self) -> Option<(String, usize)> {
        let store = self.store.borrow();
        if self.scope.is_some() || !plugins::on(&store, plugins::by_book::MANIFEST.id) {
            return None;
        }
        let t = self.turn.as_ref()?;
        let title = store.book(&t.concept.book_id).ok().flatten().map(|b| b.title).unwrap_or_default();
        let left = self.queue.iter().filter(|c| c.book_id == t.concept.book_id).count();
        Some((title, left))
    }

    /// Development, for looking at exercises (`BL_STUDY_KIND=` a kind as
    /// `Ask::kind` names it, `BL_STUDY_PICK=n`, `BL_STUDY_TRUE=1|0` for a
    /// true/false one, and `BL_STUDY_DO=v|f|dontknow|hint|answer:<text>|keys:<1-6, space, b, p>`):
    /// the n-th concept that can be asked that way, asked at once and, if
    /// told, answered. It writes an attempt like any answer: run it on a
    /// copy of the library.
    pub fn dev_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(kind) = std::env::var("BL_STUDY_KIND") else { return };
        let pick: usize = std::env::var("BL_STUDY_PICK").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        let ids: Vec<String> = {
            let store = self.store.borrow();
            let mut stmt = match store.conn().prepare(
                "SELECT DISTINCT concept_id FROM exercises WHERE kind = 'tf' AND rejected_at IS NULL ORDER BY concept_id",
            ) {
                Ok(s) => s,
                Err(_) => return,
            };
            stmt.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        let mut found = 0;
        let mut chosen = None;
        for id in ids {
            let Some(c) = self.store.borrow().concept(&id).ok().flatten() else { continue };
            let Some(mut ask) = self.candidates(&c).into_iter().find(|a| a.kind() == kind) else { continue };
            if found == pick {
                if let Ask::TrueFalse { exercise, statement, shown_true } = &mut ask
                    && let Ok(v) = std::env::var("BL_STUDY_TRUE")
                {
                    *shown_true = v == "1";
                    *statement = if *shown_true { c.claim.clone() } else { exercise.prompt.clone() };
                }
                chosen = Some((c, ask));
                break;
            }
            found += 1;
        }
        let Some((c, ask)) = chosen else { return };
        self.queue.retain(|q| q.id != c.id);
        self.start_turn(c, ask, window, cx);
        match std::env::var("BL_STUDY_DO").unwrap_or_default().as_str() {
            "v" => self.answer_tf(true, cx),
            "f" => self.answer_tf(false, cx),
            "hint" => self.dont_know(&DontKnow, window, cx),
            "dontknow" => {
                self.dont_know(&DontKnow, window, cx);
                self.dont_know(&DontKnow, window, cx);
            }
            other => {
                if let Some(text) = other.strip_prefix("answer:") {
                    self.answer.update(cx, |b, cx| b.set(text, cx));
                    self.submit(&Submit, window, cx);
                } else if let Some(keys) = other.strip_prefix("keys:") {
                    for k in keys.chars() {
                        match k {
                            '1'..='6' => self.pick(k as usize - '1' as usize, cx),
                            ' ' => self.flip(cx),
                            'p' => self.peek(cx),
                            'b' => self.take_back(cx),
                            'v' | 'f' => self.answer_tf(k == 'v', cx),
                            _ => {}
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    /// Every way this concept can be asked now: each exercise plugin on
    /// that has what it needs, else true/false. Empty when the concept has
    /// no exercise yet.
    fn candidates(&self, c: &Concept) -> Vec<Ask> {
        let store = self.store.borrow();
        // Free writing was dropped (2026-12-10): every concept has its
        // true/false, and the plugins build on it.
        let Some(tf) = store.exercise(&c.id, "tf").ok().flatten() else { return Vec::new() };
        let on = |id: &str| plugins::on(&store, id);
        let seed = plugins::seed(&c.id);
        let mut out = Vec::new();
        let true_false = || {
            let shown_true = shows_true(c);
            let statement = if shown_true { c.claim.clone() } else { tf.prompt.clone() };
            Ask::TrueFalse { exercise: tf.clone(), statement, shown_true }
        };
        if on(plugins::true_false::MANIFEST.id) {
            out.push(true_false());
        }
        // Find the lie: the false statement among two of the chapter's
        // ideas, when the chapter has two others.
        if on(plugins::find_the_lie::MANIFEST.id) {
            let others = store.sibling_claims(c, 2).unwrap_or_default();
            if others.len() == 2 {
                let at = seed % 3;
                let mut options = others;
                options.insert(at, tf.prompt.clone());
                out.push(Ask::Lie { exercise: tf.clone(), options, lie: at });
            }
        }
        if on(plugins::flip_card::MANIFEST.id) {
            let recall = store.exercise(&c.id, "recall").ok().flatten();
            let front = plugins::flip_card::front(c, recall.as_ref().map(|e| e.prompt.as_str()));
            out.push(Ask::Flip { exercise: recall.unwrap_or_else(|| tf.clone()), front });
        }
        let wants_siblings = [plugins::cloze::MANIFEST.id, plugins::match_pairs::MANIFEST.id]
            .iter()
            .any(|id| on(id));
        let siblings = if wants_siblings { store.sibling_concepts(c, 6).unwrap_or_default() } else { Vec::new() };
        if on(plugins::cloze::MANIFEST.id) {
            let others: Vec<String> =
                siblings.iter().flat_map(|s| [s.source_quote.clone(), s.claim.clone()]).collect();
            if let Some(cloze) = plugins::cloze::build(&c.source_quote, &others, seed) {
                out.push(Ask::Cloze { exercise: tf.clone(), cloze });
            }
        }
        if on(plugins::match_pairs::MANIFEST.id) {
            let others: Vec<(String, String)> = siblings.iter().map(|s| (s.topic.clone(), s.claim.clone())).collect();
            if let Some(pairs) = plugins::match_pairs::build((&c.topic, &c.claim), &others, seed) {
                out.push(Ask::Match { exercise: tf.clone(), pairs });
            }
        }
        if on(plugins::word_tiles::MANIFEST.id)
            && let Some(tiles) = plugins::word_tiles::build(&c.claim, seed)
        {
            out.push(Ask::Tiles { exercise: tf.clone(), tiles });
        }
        // Every exercise off, or none with what it needs: true/false, so
        // what is due is still asked.
        if out.is_empty() {
            out.push(true_false());
        }
        out
    }

    /// The exercise this concept is asked with now, if one exists: one of
    /// its candidates, a different one each time it is answered.
    fn ask_for(&self, c: &Concept) -> Option<Ask> {
        let mut all = self.candidates(c);
        if all.is_empty() {
            return None;
        }
        let turn = (plugins::seed(&c.id) / 7).wrapping_add(c.schedule.reps as usize);
        // The tutor draws by how each kind goes; off, the kinds take turns.
        let at = if self.tutor.is_empty() {
            turn % all.len()
        } else {
            let kinds: Vec<&str> = all.iter().map(Ask::kind).collect();
            plugins::tutor::choose(&kinds, &self.tutor, turn.wrapping_mul(2_654_435_761))
        };
        Some(all.swap_remove(at))
    }

    /// Puts `ask` up: a written one takes the keyboard, a
    /// true/false one starts its clock when that plugin is on.
    fn start_turn(&mut self, c: Concept, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        let timed = matches!(ask, Ask::TrueFalse { .. })
            && plugins::on(&self.store.borrow(), plugins::timed_true_false::MANIFEST.id);
        let deadline = timed.then(|| now_ms() + plugins::timed_true_false::SECONDS * 1000);
        let written = matches!(ask, Ask::Written { .. });
        let source = source_line(&self.store.borrow(), &c);
        let lead_in = self.lead_in(&c);
        let why = self.store.borrow().concept_reason(&c.id).ok().flatten();
        self.turn = Some(Turn::new(c, ask, deadline, source, lead_in, why));
        if written {
            let f = self.answer.focus_handle(cx);
            window.focus(&f, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    /// «Find the lie»: 1-3 picks a statement.
    fn pick_lie(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(t) = &mut self.turn else { return };
        let Ask::Lie { lie, options, .. } = &t.ask else { return };
        if t.phase != Phase::Asking || i >= options.len() {
            return;
        }
        let right = i == *lie;
        let (win, lose) = STAKES[t.bet];
        self.bet_points += if right { win } else { lose };
        t.picked = Some(i);
        let grade = if right { Grade::Good } else { Grade::Again }.helped(t.peeked);
        t.phase = Phase::Revealed { grade, model_grade: None, right, marking: None, response: None };
        self.sounds.play(if right { Cue::Right } else { Cue::Wrong });
        self.record(cx);
    }

    /// ↑ ↓ before picking: how sure.
    fn change_bet(&mut self, d: isize, cx: &mut Context<Self>) {
        if let Some(t) = &mut self.turn
            && matches!(t.ask, Ask::Lie { .. })
            && t.phase == Phase::Asking
        {
            t.bet = (t.bet as isize + d).clamp(0, 2) as usize;
            cx.notify();
        }
    }

    /// The answer to an exercise checked by the code is in: shown and stored.
    fn reveal(&mut self, right: bool, cx: &mut Context<Self>) {
        let Some(t) = &mut self.turn else { return };
        // Looking at the passage first makes a right answer «difícil».
        let grade = if right { Grade::Good } else { Grade::Again }.helped(t.peeked);
        t.phase = Phase::Revealed { grade, model_grade: None, right, marking: None, response: None };
        self.sounds.play(if right { Cue::Right } else { Cue::Wrong });
        self.record(cx);
    }

    /// 1-6 while asking: an option, a topic and then its idea, or a piece.
    fn pick(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(t) = &mut self.turn else { return };
        if t.phase != Phase::Asking || i >= t.ask.choices() {
            return;
        }
        if matches!(t.ask, Ask::Lie { .. }) {
            return self.pick_lie(i, cx);
        }
        // Some(right) once the answer is complete.
        let done = match &t.ask {
            Ask::Cloze { cloze, .. } => {
                t.picked = Some(i);
                Some(i == cloze.answer)
            }
            Ask::Match { pairs, .. } => match t.sel.take() {
                None => {
                    // A topic already joined (rightly) is done.
                    if t.joined.get(i).copied().flatten().is_some() {
                        return;
                    }
                    t.sel = Some(i);
                    t.wrong = None;
                    None
                }
                Some(topic) => {
                    // An idea already joined is taken: keep waiting.
                    if t.joined.contains(&Some(i)) {
                        t.sel = Some(topic);
                        return;
                    }
                    if pairs.answer[topic] != i {
                        t.wrong = Some((topic, i));
                        t.missed = true;
                        self.sounds.play(Cue::Wrong);
                        cx.notify();
                        return;
                    }
                    t.joined[topic] = Some(i);
                    t.wrong = None;
                    let done = t.joined.iter().all(Option::is_some);
                    if !done {
                        self.sounds.play(Cue::Reveal);
                        cx.notify();
                        return;
                    }
                    Some(!t.missed)
                }
            },
            Ask::Tiles { tiles, .. } => {
                if t.placed.contains(&i) {
                    return;
                }
                t.placed.push(i);
                (t.placed.len() == tiles.tiles.len()).then(|| tiles.right(&t.placed))
            }
            _ => return,
        };
        match done {
            Some(right) => self.reveal(right, cx),
            None => {
                self.sounds.play(Cue::Pick);
                cx.notify();
            }
        }
    }

    /// Space: «Recuerda y gira» shows the idea; the reader grades it.
    fn flip(&mut self, cx: &mut Context<Self>) {
        let Some(t) = &mut self.turn else { return };
        if !matches!(t.ask, Ask::Flip { .. }) || t.phase != Phase::Asking {
            return;
        }
        let grade = Grade::Good.helped(t.peeked);
        t.phase = Phase::Revealed { grade, model_grade: None, right: true, marking: None, response: None };
        self.sounds.play(Cue::Reveal);
        cx.notify();
    }

    /// Backspace: the last piece or idea taken back.
    fn take_back(&mut self, cx: &mut Context<Self>) {
        let Some(t) = &mut self.turn else { return };
        if t.phase != Phase::Asking {
            return;
        }
        match &t.ask {
            Ask::Tiles { .. } => {
                t.placed.pop();
            }
            Ask::Match { .. } => t.sel = None,
            _ => return,
        }
        cx.notify();
    }

    /// What the book says before this concept's sentence, its chapter read
    /// once per opening.
    fn lead_in(&mut self, c: &Concept) -> Option<String> {
        let key = (c.book_id.clone(), c.chapter_index);
        if !self.chapters.contains_key(&key) {
            let path = self.store.borrow().book(&c.book_id).ok().flatten().map(|b| b.file_path);
            let blocks = path
                .and_then(|p| bl_epub::Epub::open(p).ok())
                .and_then(|e| e.chapter(usize::try_from(c.chapter_index).ok()?).ok())
                .map(|ch| bl_epub::blocks(&ch.body))
                .unwrap_or_default();
            self.chapters.insert(key.clone(), blocks);
        }
        crate::lead_in::before(&self.chapters[&key], &c.anchor_id, &c.source_quote)
    }

    fn passage(t: &Turn) -> Option<String> {
        t.lead_in.clone()
    }

    /// `p` while asking: the passage shows; the clock, if any, stops.
    fn peek(&mut self, cx: &mut Context<Self>) {
        let Some(t) = &mut self.turn else { return };
        if t.phase != Phase::Asking || t.peeked || Self::passage(t).is_none() {
            return;
        }
        t.peeked = true;
        t.deadline = None;
        self.sounds.play(Cue::Reveal);
        cx.notify();
    }

    /// The clock of a true/false turn ran out: a miss.
    fn time_up(&mut self, cx: &mut Context<Self>) {
        let Some(t) = &mut self.turn else { return };
        if t.phase != Phase::Asking || t.deadline.is_none() {
            return;
        }
        t.timed_out = true;
        self.reveal(false, cx);
    }

    fn next_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.turn = None;
        self.last_reward = None;
        self.climbed = false;
        self.answer.update(cx, |b, cx| b.clear(cx));
        let mut missing = Vec::new();
        while !self.queue.is_empty() {
            let c = self.queue.remove(0);
            if let Some(ask) = self.ask_for(&c) {
                self.start_turn(c, ask, window, cx);
                break;
            }
            // In a session, it comes back with the reload after its
            // exercises are written.
            self.queued.remove(&c.id);
            if !self.preparing.contains(&c.id) {
                missing.push(c.id);
            }
        }
        // Concepts that came due with nothing to ask: written now, in the background.
        for chunk in missing.chunks(PREPARE) {
            self.preparing.extend(chunk.iter().cloned());
            self.jobs.submit(Job::Exercises { concept_ids: chunk.to_vec() });
        }
        if self.turn.is_none() {
            window.focus(&self.focus, cx);
            if self.answered > 0 {
                self.sounds.play(Cue::Chest);
            }
        }
        cx.notify();
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let status = self.jobs.snapshot();
        if status.finished != self.seen_jobs {
            self.seen_jobs = status.finished;
            self.note = status.last.clone();
            self.reload();
            if self.turn.is_none() {
                self.next_turn(window, cx);
            }
            cx.notify();
        }
        // The true/false clock: redrawn as it empties, a miss when it ends.
        if let Some(Turn { deadline: Some(d), phase: Phase::Asking, .. }) = &self.turn {
            if now_ms() >= *d {
                self.time_up(cx);
            } else {
                cx.notify();
            }
        }
        if let Some(rx) = &self.marking
            && let Ok(result) = rx.try_recv()
        {
            self.marking = None;
            self.marked(result, cx);
        }
    }

    fn answer_tf(&mut self, said_true: bool, cx: &mut Context<Self>) {
        let Some(t) = &mut self.turn else { return };
        let Ask::TrueFalse { shown_true, .. } = &t.ask else { return };
        if t.phase != Phase::Asking {
            return;
        }
        let right = said_true == *shown_true;
        let grade = if right { Grade::Good } else { Grade::Again }.helped(t.peeked);
        t.phase = Phase::Revealed { grade, model_grade: None, right, marking: None, response: None };
        self.sounds.play(if right { Cue::Right } else { Cue::Wrong });
        self.record(cx);
    }

    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        let response = self.answer.read(cx).content.trim().to_string();
        let Some(t) = &mut self.turn else { return };
        match &t.phase {
            Phase::Rejecting { .. } => return self.confirm_reject(response, window, cx),
            Phase::Revealed { .. } => return self.next(&Next, window, cx),
            Phase::Marking => return,
            Phase::Asking => {}
        }
        let Ask::Written { question, .. } = &t.ask else { return };
        if response.is_empty() {
            return;
        }
        let (claim, question) = (t.concept.claim.clone(), question.clone());
        t.phase = Phase::Marking;
        window.focus(&self.focus, cx);
        let model = self.store.borrow().setting("anthropicModel").ok().flatten().map(|m| m.trim_matches('"').to_string());
        let (tx, rx) = channel();
        let answer = response.clone();
        std::thread::spawn(move || {
            let claude = Claude::from_keychain(model);
            let _ = tx.send(marking::mark(&claude, &claim, &question, &answer).map_err(|e| e.to_string()));
        });
        self.marking = Some(rx);
        self.sounds.play(Cue::Reveal);
        cx.notify();
    }

    fn marked(&mut self, result: Result<(Marking, Grade), String>, cx: &mut Context<Self>) {
        let response = self.answer.read(cx).content.trim().to_string();
        let Some(t) = &mut self.turn else { return };
        let (marking, model_grade) = match result {
            Ok((m, g)) => (Some(m), Some(g)),
            Err(e) => {
                self.note = Some(format!("no se pudo corregir: {e}. Pon tú la nota con 1-4."));
                (None, None)
            }
        };
        // A hint caps a correct answer at "hard".
        let grade = model_grade.unwrap_or(Grade::Hard).helped(t.hint > 0 || t.peeked);
        let right = grade != Grade::Again;
        t.phase = Phase::Revealed { grade, model_grade, right, marking, response: Some(response) };
        self.sounds.play(if right { Cue::Right } else { Cue::Wrong });
        cx.notify();
    }

    /// Tab: first the topic, then the idea (a miss).
    fn dont_know(&mut self, _: &DontKnow, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &mut self.turn else { return };
        if t.phase != Phase::Asking {
            return;
        }
        t.hint += 1;
        if t.hint >= 2 {
            t.phase = Phase::Revealed {
                grade: Grade::Again,
                model_grade: None,
                right: false,
                marking: None,
                response: None,
            };
            window.focus(&self.focus, cx);
            self.sounds.play(Cue::Reveal);
            // A written answer is stored when the reader moves on (its
            // grade can still change); a true/false one now.
            if !t.ask.self_graded() {
                self.record(cx);
            }
        }
        cx.notify();
    }

    fn set_grade(&mut self, g: Grade, cx: &mut Context<Self>) {
        let i = match g {
            Grade::Again => 0,
            Grade::Hard => 1,
            Grade::Good => 2,
            Grade::Easy => 3,
        };
        if let Some(Turn { phase: Phase::Asking, .. }) = &self.turn {
            return self.pick(i, cx);
        }
        if let Some(Turn { phase: Phase::Revealed { grade, right, .. }, ask, recorded: false, .. }) = &mut self.turn
            && ask.self_graded()
        {
            *grade = g;
            *right = g != Grade::Again;
            cx.notify();
        }
    }

    /// Stores the answer now for true/false (no grade to change); for a
    /// written answer, when the reader moves on with the grade they kept.
    fn record(&mut self, cx: &mut Context<Self>) {
        let Some(t) = &self.turn else { return };
        if t.recorded {
            return;
        }
        let Phase::Revealed { grade, model_grade, marking, response, .. } = &t.phase else { return };
        let (kind, exercise_id) = (t.ask.kind(), t.ask.exercise().id.clone());
        let shown_true = match &t.ask {
            Ask::TrueFalse { shown_true, .. } => Some(*shown_true),
            _ => None,
        };
        // What was built, for the pieces; what was written, for the rest.
        let response = match &t.ask {
            Ask::Tiles { tiles, .. } => Some(tiles.reads(&t.placed)),
            _ => response.clone(),
        };
        let now = now_ms();
        let scale = self
            .lever
            .get(&(t.concept.book_id.clone(), t.concept.chapter_index))
            .copied()
            .unwrap_or(1.0);
        let next = srs::next_review_with(&t.concept.schedule, *grade, now, scale);
        let r = reward::reward_for(reward::base(t.concept.schedule.tier), *grade, self.combo, roll());
        let attempt = Attempt {
            concept_id: t.concept.id.clone(),
            exercise_id: Some(exercise_id),
            kind: kind.into(),
            shown_true,
            response,
            grade: *grade,
            model_grade: *model_grade,
            marking_json: marking.as_ref().map(Marking::to_json),
            elapsed_ms: Some(now - t.started),
            answered_at: now,
        };
        if self.store.borrow_mut().record_attempt(&attempt, &next, &r).is_err() {
            self.note = Some("no se pudo guardar la respuesta".into());
            return;
        }
        let grade = *grade;
        if let Some(t) = &mut self.turn {
            t.recorded = true;
        }
        // The tutor's card has been read once an answer is in.
        self.tutor_card.clear();
        let Some(t) = &self.turn else { return };
        self.combo = r.combo;
        self.xp += r.xp;
        self.answered += 1;
        self.right += (grade != Grade::Again) as usize;
        self.climbed = next.tier == Tier::Recall && t.concept.schedule.tier == Tier::Recognise;
        self.last_reward = Some(r);
        if r.xp > 0 {
            self.sounds.play(Cue::Reward);
        }
        if self.climbed {
            self.sounds.play(Cue::Evolve);
        }
        // A miss comes back in ten minutes, within this sitting.
        if next.due_at <= now + 15 * 60_000 {
            let mut c = t.concept.clone();
            c.schedule = next;
            self.queue.push(c);
        }
        cx.notify();
    }

    fn next(&mut self, _: &Next, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.turn else { return };
        let Phase::Revealed { .. } = &t.phase else { return };
        if t.ask.self_graded() {
            self.record(cx);
        }
        self.sounds.play(Cue::Pick);
        // A session's ideas are all queued already; nothing else is added.
        if self.scope.is_none() && self.queue.len() < 5 {
            let have: HashSet<String> = self.queue.iter().map(|c| c.id.clone()).collect();
            let allowed = self.new_allowed();
            let more = self.store.borrow().due_concepts(now_ms(), BATCH, allowed).unwrap_or_default();
            let current = self.turn.as_ref().map(|t| t.concept.id.clone());
            self.queue.extend(more.into_iter().filter(|c| !have.contains(&c.id) && Some(&c.id) != current.as_ref()));
        }
        self.next_turn(window, cx);
    }

    fn reject(&mut self, _: &Reject, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &mut self.turn else { return };
        let Phase::Revealed { grade, model_grade, right, response, .. } = t.phase.clone() else { return };
        t.phase = Phase::Rejecting { grade, model_grade, right, response };
        self.answer.update(cx, |b, cx| b.clear(cx));
        let f = self.answer.focus_handle(cx);
        window.focus(&f, cx);
        cx.notify();
    }

    /// The reason becomes a rule for this book; the exercise is hidden and
    /// written again in the background. The answer itself was already kept.
    fn confirm_reject(&mut self, reason: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.turn else { return };
        let Phase::Rejecting { grade, model_grade, right, response } = t.phase.clone() else { return };
        let exercise = t.ask.exercise().clone();
        let now = now_ms();
        {
            let mut store = self.store.borrow_mut();
            let rule = (!reason.is_empty())
                .then(|| store.add_rule(Some(&t.concept.book_id), &reason, now).ok())
                .flatten();
            let _ = store.reject_exercise(&exercise, (!reason.is_empty()).then_some(reason.as_str()), rule.as_deref(), now);
        }
        let concept_id = t.concept.id.clone();
        let written = t.ask.self_graded();
        if let Some(t) = &mut self.turn {
            t.phase = Phase::Revealed { grade, model_grade, right, marking: None, response };
        }
        // Store the written answer before the exercise is gone, then write a new one.
        if written {
            self.record(cx);
        }
        self.jobs.submit(Job::Exercises { concept_ids: vec![concept_id] });
        self.note = Some("ejercicio descartado; se escribirá otro".into());
        self.turn = None;
        self.next_turn(window, cx);
    }

    /// Whether the current true/false turn shows the true statement, for tests.
    #[cfg(test)]
    pub fn shown_true_now(&self) -> Option<bool> {
        match &self.turn.as_ref()?.ask {
            Ask::TrueFalse { shown_true, .. } => Some(*shown_true),
            _ => None,
        }
    }

    /// The kind of the current turn, for tests.
    #[cfg(test)]
    pub fn claim_now(&self) -> Option<String> {
        Some(self.turn.as_ref()?.concept.claim.clone())
    }

    #[cfg(test)]
    pub fn kind_now(&self) -> Option<&'static str> {
        Some(self.turn.as_ref()?.ask.kind())
    }

    /// `n`: a note on this exercise; `N`: on all of them. The turn stays as
    /// it is.
    fn start_note(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.noting.is_some() || (!all && self.turn.is_none()) {
            return;
        }
        let hint = if all {
            "Tu nota para todos los ejercicios (p. ej. «quiero más ejemplos»)"
        } else {
            "Tu nota sobre este ejercicio (p. ej. «la frase falsa era obvia»)"
        };
        let b = cx.new(|cx| AnswerBox::new(hint, cx));
        window.focus(&b.focus_handle(cx), cx);
        self.noting = Some((all, b));
        cx.notify();
    }

    /// Enter in the note: kept, and a rule for the next exercises.
    fn save_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((all, b)) = self.noting.take() else { return };
        let text = b.read(cx).content.trim().to_string();
        if !text.is_empty() {
            let concept = self.turn.as_ref().filter(|_| !all).map(|t| (t.concept.id.clone(), t.ask.kind()));
            let book = self
                .turn
                .as_ref()
                .map(|t| t.concept.book_id.clone())
                .or_else(|| self.scope.as_ref().map(|s| s.book_id.clone()));
            let saved = self.store.borrow().add_study_note(
                book.as_deref(),
                concept.as_ref().map(|c| c.0.as_str()),
                concept.as_ref().map(|c| c.1),
                &text,
                now_ms(),
            );
            self.note = Some(match saved {
                Ok(_) => {
                    self.notes_left += 1;
                    "nota guardada: los próximos ejercicios la siguen (Ajustes → Reglas de los ejercicios)".into()
                }
                Err(e) => format!("no se pudo guardar la nota: {e}"),
            });
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn cancel_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.noting = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The note being written, typed into (for tests).
    #[cfg(test)]
    pub fn notes_now(&self) -> (bool, usize) {
        (self.noting.is_some(), self.notes_left)
    }

    /// The books of the turn and the queue, in order (for tests).
    #[cfg(test)]
    pub fn books_ahead(&self) -> Vec<String> {
        self.turn.iter().map(|t| t.concept.book_id.clone()).chain(self.queue.iter().map(|c| c.book_id.clone())).collect()
    }

    /// The book line (for tests).
    #[cfg(test)]
    pub fn book_line(&self) -> Option<(String, usize)> {
        self.book_now()
    }

    /// What the tutor's card says now (for tests).
    #[cfg(test)]
    pub fn tutor_card(&self) -> Vec<String> {
        self.tutor_card.clone()
    }

    /// «Empareja» now: (topics joined, the wrong pair shown, a miss so far).
    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    pub fn match_now(&self) -> Option<(usize, Option<(usize, usize)>, bool)> {
        let t = self.turn.as_ref()?;
        matches!(t.ask, Ask::Match { .. }).then(|| (t.joined.iter().flatten().count(), t.wrong, t.missed))
    }

    /// The keys of a wrong first pair: topic 1 with an idea not its own.
    #[cfg(test)]
    pub fn wrong_pair_keys(&self) -> Option<String> {
        let t = self.turn.as_ref()?;
        let Ask::Match { pairs, .. } = &t.ask else { return None };
        let other = (0..pairs.claims.len()).find(|j| *j != pairs.answer[0])?;
        Some(format!("1 {}", other + 1))
    }

    /// The keys that answer the current turn right, for tests.
    #[cfg(test)]
    pub fn right_keys(&self) -> String {
        let Some(t) = &self.turn else { return String::new() };
        let digit = |i: usize| (i + 1).to_string();
        match &t.ask {
            Ask::TrueFalse { shown_true, .. } => (if *shown_true { "v" } else { "f" }).into(),
            Ask::Lie { lie, .. } => digit(*lie),
            Ask::Flip { .. } => "space".into(),
            Ask::Cloze { cloze, .. } => digit(cloze.answer),
            Ask::Match { pairs, .. } => {
                pairs.answer.iter().enumerate().map(|(k, a)| format!("{} {}", digit(k), digit(*a))).collect::<Vec<_>>().join(" ")
            }
            Ask::Tiles { tiles, .. } => {
                let mut order: Vec<usize> = (0..tiles.tiles.len()).collect();
                order.sort_by_key(|&i| tiles.sentence.find(&tiles.tiles[i]).unwrap_or(0));
                order.into_iter().map(digit).collect::<Vec<_>>().join(" ")
            }
            Ask::Written { .. } => String::new(),
        }
    }

    /// Asks the current concept the way `kind` names, if it can be: for
    /// tests, as which way a new concept gets depends on its id.
    #[cfg(test)]
    pub fn ask_as(&mut self, kind: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.turn.as_ref().map(|t| t.concept.clone()) else { return false };
        let Some(ask) = self.candidates(&c).into_iter().find(|a| a.kind() == kind) else { return false };
        self.start_turn(c, ask, window, cx);
        cx.notify();
        true
    }

    /// The line above the question and whether the passage is open, for tests.
    #[cfg(test)]
    pub fn source_now(&self) -> Option<(String, bool)> {
        self.turn.as_ref().map(|t| (t.source.clone(), t.peeked))
    }

    /// Gives the current turn a text before the idea, for tests (theirs
    /// have no book file to read it from).
    #[cfg(test)]
    pub fn set_lead_in(&mut self, text: &str) {
        if let Some(t) = &mut self.turn {
            t.lead_in = Some(text.into());
        }
    }

    /// Runs the true/false clock out, for tests.
    #[cfg(test)]
    pub fn run_clock_out(&mut self, cx: &mut Context<Self>) {
        self.time_up(cx);
    }

    #[cfg(test)]
    pub fn timed_now(&self) -> bool {
        self.turn.as_ref().is_some_and(|t| t.deadline.is_some())
    }

    /// The lie's place in the current «find the lie» turn, for tests.
    #[cfg(test)]
    pub fn lie_now(&self) -> Option<usize> {
        match &self.turn.as_ref()?.ask {
            Ask::Lie { lie, .. } => Some(*lie),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn bet_points(&self) -> i64 {
        self.bet_points
    }


    fn close(&mut self, _: &CloseStudy, _: &mut Window, cx: &mut Context<Self>) {
        // A written answer that was marked but not yet moved past is kept.
        if let Some(Turn { phase: Phase::Revealed { .. }, ask, .. }) = &self.turn
            && ask.self_graded()
        {
            self.record(cx);
        }
        cx.emit(StudyClosed);
    }
}

fn grade_name(g: Grade) -> &'static str {
    match g {
        Grade::Again => "otra vez",
        Grade::Hard => "difícil",
        Grade::Good => "bien",
        Grade::Easy => "fácil",
    }
}

impl Render for StudyView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (level, into, span) = reward::standing(self.xp);
        // What is owed in the library, not just what this screen has loaded.
        let since = bl_core::stats::local_day_start(now_ms(), crate::measure::tz_offset_min());
        let started = self.store.borrow().introduced_since(since).unwrap_or(0);
        // In a session, what is left of it.
        let due_left = if self.scope.is_some() {
            (self.queue.len() + usize::from(self.turn.as_ref().is_some_and(|t| t.phase == Phase::Asking))) as i64
        } else {
            let st = self.store.borrow();
            st.due_count(now_ms(), crate::prefs::new_per_day(&st).saturating_sub(started)).map_or(0, |(due, _)| due)
        };
        let status = self.jobs.snapshot();
        let header = div()
            .flex()
            .justify_between()
            .items_center()
            .text_size(look().fs(13.0))
            .text_color(look().muted)
            .child(format!("Nivel {level} · {into}/{span} XP · racha {}", self.combo))
            .child(format!(
                "{} respondidas, {} bien · {due_left} pendientes{}",
                self.answered,
                self.right,
                if self.notes_left > 0 { format!(" · ✎ {}", self.notes_left) } else { String::new() }
            ));
        let bar = div()
            .h(px(4.0))
            .w_full()
            .rounded(look().r(4.0))
            .bg(look().card)
            .child(div().h_full().rounded(look().r(4.0)).bg(look().accent).w(gpui::relative(into as f32 / span.max(1) as f32)));

        let body = match &self.turn {
            None => {
                let msg: SharedString = if status.running.is_some() || status.queued > 0 {
                    "Preparando ejercicios…".into()
                } else if self.answered > 0 {
                    format!("Hecho por ahora: {} respuestas, {} bien.", self.answered, self.right).into()
                } else {
                    "Nada pendiente. Las preguntas nuevas llegan al terminar de escuchar un tramo.".into()
                };
                div().text_size(look().fs(20.0)).text_color(look().text).child(msg).into_any_element()
            }
            Some(t) => self.render_turn(t, cx).into_any_element(),
        };
        let book_line = self.book_now().map(|(title, left)| {
            div().text_size(look().fs(13.0)).text_color(look().text).child(if left == 0 {
                format!("📖 «{title}» · la última de este libro")
            } else {
                format!("📖 «{title}» · quedan {left} más de este libro")
            })
        });
        let tutor_card = (!self.tutor_card.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(look().sp(4.0))
                .p(look().sp(12.0))
                .rounded(look().r(8.0))
                .bg(look().card)
                .text_size(look().fs(13.0))
                .child(div().text_color(look().text).child("El tutor ajustó:"))
                .children(self.tutor_card.iter().map(|l| div().text_color(look().muted).child(l.clone())))
        });

        let note = status
            .running
            .clone()
            .or_else(|| self.note.clone())
            .map(|n| div().text_size(look().fs(12.0)).text_color(look().muted).child(n));
        // What answers the turn is at its top; this line has the rest.
        let keys = match self.turn.as_ref().map(|t| (&t.ask, &t.phase)) {
            Some((Ask::Written { .. }, Phase::Asking)) => "Enter corregir · Tab no lo sé · Esc salir",
            Some((_, Phase::Asking)) => "Tab no lo sé · n nota · Esc salir",
            Some((_, Phase::Marking)) => "corrigiendo…",
            Some((ask, Phase::Revealed { .. })) if ask.self_graded() => "1-4 cambiar nota · Enter seguir · n nota · x descartar ejercicio",
            Some((_, Phase::Revealed { .. })) => "Enter seguir · n nota · x descartar ejercicio",
            Some((_, Phase::Rejecting { .. })) => "por qué (opcional) · Enter descartar",
            None => "N nota para todos · Esc volver",
        };
        let keys = if self.noting.is_some() { "Enter guarda la nota · Esc cancela" } else { keys };
        let note_box = self.noting.as_ref().map(|(all, b)| {
            div()
                .key_context("StudyNote")
                .on_action(cx.listener(|v, _: &SaveNote, window, cx| v.save_note(window, cx)))
                .on_action(cx.listener(|v, _: &CancelNote, window, cx| v.cancel_note(window, cx)))
                .flex()
                .flex_col()
                .gap(look().sp(4.0))
                .child(
                    div()
                        .text_size(look().fs(12.0))
                        .text_color(look().muted)
                        .child(if *all { "✎ Nota para todos los ejercicios" } else { "✎ Nota sobre este ejercicio" }),
                )
                .child(b.clone())
        });

        // While the answer box takes text, letters and digits are text: the
        // keys that act on a turn live in a context that only exists otherwise.
        let typing = self.noting.is_some()
            || self.turn.as_ref().is_some_and(|t| {
                matches!((&t.ask, &t.phase), (Ask::Written { .. }, Phase::Asking) | (_, Phase::Rejecting { .. }))
            });
        div()
            .key_context(if typing { "Study" } else { "Study StudyIdle" })
            .track_focus(&self.focus)
            .on_action(cx.listener(|v, _: &AnswerTrue, _, cx| v.answer_tf(true, cx)))
            .on_action(cx.listener(|v, _: &AnswerFalse, _, cx| v.answer_tf(false, cx)))
            .on_action(cx.listener(|v, _: &Flip, _, cx| v.flip(cx)))
            .on_action(cx.listener(|v, _: &ShowPassage, _, cx| v.peek(cx)))
            .on_action(cx.listener(|v, _: &TakeBack, _, cx| v.take_back(cx)))
            .on_action(cx.listener(|v, _: &AddNote, window, cx| v.start_note(false, window, cx)))
            .on_action(cx.listener(|v, _: &AddSessionNote, window, cx| v.start_note(true, window, cx)))
            .on_action(cx.listener(|v, _: &Pick5, _, cx| v.pick(4, cx)))
            .on_action(cx.listener(|v, _: &Pick6, _, cx| v.pick(5, cx)))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::dont_know))
            .on_action(cx.listener(Self::next))
            .on_action(cx.listener(Self::reject))
            .on_action(cx.listener(Self::close))
            .on_action(cx.listener(|v, _: &Grade1, _, cx| v.set_grade(Grade::Again, cx)))
            .on_action(cx.listener(|v, _: &BetUp, _, cx| v.change_bet(1, cx)))
            .on_action(cx.listener(|v, _: &BetDown, _, cx| v.change_bet(-1, cx)))
            .on_action(cx.listener(|v, _: &Grade2, _, cx| v.set_grade(Grade::Hard, cx)))
            .on_action(cx.listener(|v, _: &Grade3, _, cx| v.set_grade(Grade::Good, cx)))
            .on_action(cx.listener(|v, _: &Grade4, _, cx| v.set_grade(Grade::Easy, cx)))
            .size_full()
            .bg(look().page)
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(680.0))
                    .pt(look().sp(48.0))
                    .flex()
                    .flex_col()
                    .gap(look().sp(20.0))
                    .child(header)
                    .child(bar)
                    .children(book_line)
                    .children(tutor_card)
                    .child(body)
                    .children(note_box)
                    .children(note)
                    .child(div().text_size(look().fs(12.0)).text_color(look().muted).child(keys)),
            )
    }
}

/// How an option, piece or box looks.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Plain,
    Chosen,
    Right,
    Wrong,
    Faded,
}


fn look_colors(l: Look) -> (gpui::Rgba, gpui::Rgba) {
    match l {
        Look::Plain | Look::Faded => (look().track, look().tint.alpha(0.03)),
        Look::Chosen => (look().ideas, look().ideas.alpha(0.14)),
        Look::Right => (look().right, look().done.alpha(0.12)),
        Look::Wrong => (look().wrong, look().wrong.alpha(0.12)),
    }
}

/// A key as it is drawn on the keyboard.
fn key_chip(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .flex_none()
        .px(look().sp(6.0))
        .min_w(px(22.0))
        .h(px(22.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(look().r(5.0))
        .border_1()
        .border_b_2()
        .border_color(look().rule_strong)
        .bg(look().raised)
        .text_size(look().fs(12.0))
        .text_color(look().text)
        .child(text.into())
}

/// The top of every turn: what to do, and with which keys.
fn head(verb: &str, keys: &[&str]) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(look().sp(8.0))
        .child(div().text_size(look().fs(17.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(look().text).child(verb.to_string()))
        .children(keys.iter().map(|k| key_chip(k.to_string())))
}

/// One option, piece or statement, numbered when a key picks it.
fn option_box(id: (&'static str, usize), n: Option<String>, text: String, kind: Look) -> gpui::Stateful<gpui::Div> {
    let (border, bg) = look_colors(kind);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(look().sp(12.0))
        .px(look().sp(14.0))
        .py(look().sp(12.0))
        .rounded(look().r(8.0))
        .border_1()
        .border_color(border)
        .bg(bg)
        .when(kind == Look::Faded, |d| d.opacity(0.45))
        .children(n.map(key_chip))
        .child(div().flex_1().min_w(px(0.0)).text_size(look().fs(17.0)).line_height(look().fs(25.0)).text_color(look().text).child(text))
}

fn quoted_sentence(text: String) -> gpui::Div {
    div().text_size(look().fs(21.0)).line_height(look().fs(32.0)).text_color(look().text).child(text)
}

impl StudyView {
    /// A click on a topic of «Empareja»: it becomes the one being joined.
    fn click_topic(&mut self, k: usize, cx: &mut Context<Self>) {
        if let Some(t) = &mut self.turn
            && matches!(t.ask, Ask::Match { .. })
            && t.phase == Phase::Asking
        {
            t.sel = Some(k);
            cx.notify();
        }
    }

    /// A click on an idea of «Empareja»: joined to the topic chosen.
    fn click_idea(&mut self, j: usize, cx: &mut Context<Self>) {
        if self.turn.as_ref().is_some_and(|t| t.sel.is_some()) {
            self.pick(j, cx);
        }
    }

    fn render_turn(&self, t: &Turn, cx: &mut Context<Self>) -> impl IntoElement {
        let asking = t.phase == Phase::Asking;
        let mut col = div().flex().flex_col().gap(look().sp(14.0));
        if !t.source.is_empty() {
            col = col.child(div().text_size(look().fs(13.0)).text_color(look().muted).child(t.source.clone()));
        }
        match &t.ask {
            Ask::TrueFalse { statement, .. } => {
                col = col.child(head("¿Verdadero o falso?", &["V", "F"]));
                if let (Some(d), true) = (t.deadline, asking) {
                    let left = plugins::timed_true_false::left(d, now_ms());
                    col = col.child(
                        div()
                            .h(px(3.0))
                            .w_full()
                            .rounded(look().r(4.0))
                            .bg(look().tint.alpha(0.08))
                            .child(div().h_full().rounded(look().r(4.0)).bg(look().ideas).w(gpui::relative(left))),
                    );
                }
                col = col.child(quoted_sentence(statement.clone()));
            }
            Ask::Lie { options, lie, .. } => {
                let bets = ["Poco · +1 / 0", "Bastante · +2 / −2", "Seguro · +3 / −6"];
                col = col
                    .child(head("Elige la falsa", &["↑ ↓ apuesta", "1-3"]))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(look().sp(8.0))
                            .items_center()
                            .children(bets.iter().enumerate().map(|(k, b)| {
                                let on = k == t.bet;
                                div()
                                    .px(look().sp(10.0))
                                    .py(look().sp(4.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(if on { look().ideas } else { look().rule })
                                    .text_size(look().fs(12.0))
                                    .text_color(if on { look().text } else { look().muted })
                                    .child(*b)
                            })),
                    )
                    .children(options.iter().enumerate().map(|(k, o)| {
                        let look = if asking {
                            Look::Plain
                        } else if k == *lie {
                            Look::Right
                        } else if t.picked == Some(k) {
                            Look::Wrong
                        } else {
                            Look::Faded
                        };
                        option_box(("lie-option", k), Some(format!("{}", k + 1)), o.clone(), look)
                            .when(asking, |d| d.cursor_pointer())
                            .on_click(cx.listener(move |v, _, _, cx| v.pick(k, cx)))
                    }));
            }
            Ask::Flip { front, .. } => {
                col = col
                    .child(head("Recuerda y gira", if asking { &["Espacio"] } else { &["1-4 tu nota"] }))
                    .child(quoted_sentence(front.clone()));
                if asking {
                    col = col.child(
                        div()
                            .id("flip")
                            .cursor_pointer()
                            .on_click(cx.listener(|v, _, _, cx| v.flip(cx)))
                            .flex()
                            .items_center()
                            .gap(look().sp(10.0))
                            .px(look().sp(14.0))
                            .py(look().sp(12.0))
                            .rounded(look().r(8.0))
                            .border_1()
                            .border_color(look().accent)
                            .bg(look().accent.alpha(0.14))
                            .child(key_chip("Espacio"))
                            .child(div().text_size(look().fs(15.0)).text_color(look().text).child("Mostrar la idea")),
                    );
                }
            }
            Ask::Cloze { cloze, .. } => {
                let gap = if asking { "＿＿＿＿".to_string() } else { format!("«{}»", cloze.options[cloze.answer]) };
                col = col
                    .child(head("Completa el hueco", &["1-3"]))
                    .child(quoted_sentence(format!("{}{gap}{}", cloze.before, cloze.after)))
                    .children(cloze.options.iter().enumerate().map(|(k, o)| {
                        let look = if asking {
                            Look::Plain
                        } else if k == cloze.answer {
                            Look::Right
                        } else if t.picked == Some(k) {
                            Look::Wrong
                        } else {
                            Look::Faded
                        };
                        option_box(("cloze-option", k), Some(format!("{}", k + 1)), o.clone(), look)
                            .when(asking, |d| d.cursor_pointer())
                            .on_click(cx.listener(move |v, _, _, cx| v.pick(k, cx)))
                    }));
            }
            Ask::Match { pairs, .. } => {
                let stage = match (t.sel, t.wrong) {
                    _ if !asking => String::new(),
                    (None, Some((k, _))) => format!("Esa no era la idea de «{}». Elige un tema (1-3)", pairs.topics[k]),
                    (None, None) => "Elige un tema (1-3)".into(),
                    (Some(k), _) => format!("Ahora su idea para «{}» (1-3)", pairs.topics[k]),
                };
                let topics = pairs.topics.iter().enumerate().map(|(k, topic)| {
                    let joined = t.joined.get(k).copied().flatten();
                    let look = match (asking, joined) {
                        (true, Some(_)) => Look::Right,
                        (true, None) if t.sel == Some(k) => Look::Chosen,
                        (true, None) if t.wrong.is_some_and(|(w, _)| w == k) => Look::Wrong,
                        (true, None) => Look::Plain,
                        (false, Some(j)) if j == pairs.answer[k] => Look::Right,
                        (false, _) => Look::Wrong,
                    };
                    let label = match joined {
                        Some(j) => format!("{topic}  → {}", j + 1),
                        None => topic.clone(),
                    };
                    option_box(("match-topic", k), Some(format!("{}", k + 1)), label, look)
                        .when(asking, |d| d.cursor_pointer())
                        .on_click(cx.listener(move |v, _, _, cx| v.click_topic(k, cx)))
                });
                let claims = pairs.claims.iter().enumerate().map(|(j, claim)| {
                    let by = t.joined.iter().position(|x| *x == Some(j));
                    let look = match (asking, by) {
                        (true, Some(_)) => Look::Right,
                        (true, None) if t.wrong.is_some_and(|(_, w)| w == j) => Look::Wrong,
                        (true, None) => Look::Plain,
                        (false, Some(k)) if pairs.answer[k] == j => Look::Right,
                        (false, _) => Look::Wrong,
                    };
                    option_box(("match-idea", j), Some(format!("{}", j + 1)), claim.clone(), look)
                        .when(asking, |d| d.cursor_pointer())
                        .on_click(cx.listener(move |v, _, _, cx| v.click_idea(j, cx)))
                });
                col = col
                    .child(head("Empareja", &["1-3 tema", "1-3 su idea"]))
                    .when(!stage.is_empty(), |c| c.child(div().text_size(look().fs(13.0)).text_color(look().muted).child(stage)))
                    .child(
                        div()
                            .flex()
                            .gap(look().sp(10.0))
                            .child(div().w(px(220.0)).flex_none().flex().flex_col().gap(look().sp(8.0)).children(topics))
                            .child(div().flex_1().min_w(px(0.0)).flex().flex_col().gap(look().sp(8.0)).children(claims)),
                    );
            }
            Ask::Tiles { tiles, .. } => {
                let n = tiles.tiles.len();
                let built = t.placed.iter().map(|&i| {
                    let look = if asking {
                        Look::Chosen
                    } else if tiles.right(&t.placed) {
                        Look::Right
                    } else {
                        Look::Wrong
                    };
                    option_box(("tile-placed", i), None, tiles.tiles[i].clone(), look).flex_none()
                });
                let bank = tiles.tiles.iter().enumerate().map(|(k, piece)| {
                    let look = if t.placed.contains(&k) { Look::Faded } else { Look::Plain };
                    option_box(("tile", k), Some(format!("{}", k + 1)), piece.clone(), look)
                        .flex_none()
                        .when(asking, |d| d.cursor_pointer())
                        .on_click(cx.listener(move |v, _, _, cx| v.pick(k, cx)))
                });
                let keys = format!("1-{n}");
                col = col
                    .child(head("Construye la frase", &[keys.as_str(), "⌫ quitar"]))
                    .child(div().text_size(look().fs(15.0)).text_color(look().muted).child(format!("La idea sobre «{}»", t.concept.topic)))
                    .child(
                        div()
                            .min_h(px(58.0))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(look().sp(8.0))
                            .pb(look().sp(8.0))
                            .border_b_1()
                            .border_color(look().rule)
                            .when(t.placed.is_empty(), |d| {
                                d.child(div().text_size(look().fs(14.0)).text_color(look().muted).child("Pulsa las fichas en orden"))
                            })
                            .children(built),
                    )
                    .child(div().flex().flex_wrap().gap(look().sp(8.0)).children(bank));
            }
            Ask::Written { question, .. } => {
                col = col.child(head("Escribe la idea", &["Enter"])).child(quoted_sentence(question.clone()));
                if matches!(t.phase, Phase::Asking | Phase::Marking) {
                    col = col.child(self.answer.clone());
                }
            }
        }
        if t.peeked
            && asking
            && let Some(p) = Self::passage(t)
        {
            col = col.child(
                div()
                    .p(look().sp(14.0))
                    .rounded(look().r(6.0))
                    .border_l_2()
                    .border_color(look().ideas)
                    .bg(look().ideas.alpha(0.08))
                    .flex()
                    .flex_col()
                    .gap(look().sp(6.0))
                    .child(div().text_size(look().fs(12.0)).text_color(look().muted).child("Justo antes, en el libro"))
                    .child(div().text_size(look().fs(16.0)).line_height(look().fs(24.0)).text_color(look().text).child(p)),
            );
        } else if asking && Self::passage(t).is_some() {
            col = col.child(
                div()
                    .id("peek")
                    .cursor_pointer()
                    .on_click(cx.listener(|v, _, _, cx| v.peek(cx)))
                    .flex()
                    .items_center()
                    .gap(look().sp(8.0))
                    .child(key_chip("p"))
                    .child(div().text_size(look().fs(13.0)).text_color(look().muted).child("¿No te suena? Ver lo que venía justo antes (si aciertas cuenta como difícil)")),
            );
        }
        if t.hint >= 1 && asking {
            col = col.child(div().text_size(look().fs(13.0)).text_color(look().muted).child(format!("Pista: {}", t.concept.topic)));
        }
        match &t.phase {
            Phase::Asking => {}
            Phase::Marking => {
                col = col.child(div().text_color(look().muted).child("Corrigiendo…"));
            }
            Phase::Revealed { grade, right, response, .. } | Phase::Rejecting { grade, right, response, .. } => {
                let verdict = match (&t.ask, right) {
                    (Ask::TrueFalse { shown_true, .. }, _) if t.timed_out => {
                        format!("Se acabó el tiempo: era {}", if *shown_true { "verdadera" } else { "falsa" })
                    }
                    (Ask::TrueFalse { shown_true, .. }, true) => {
                        format!("Correcto: era {}", if *shown_true { "verdadera" } else { "falsa" })
                    }
                    (Ask::TrueFalse { shown_true, .. }, false) => {
                        format!("No: era {}", if *shown_true { "verdadera" } else { "falsa" })
                    }
                    (Ask::Written { .. }, _) => format!("Nota: {}", grade_name(*grade)),
                    (Ask::Flip { .. }, _) => format!("Tu nota: {} · cámbiala con 1-4", grade_name(*grade)),
                    (Ask::Lie { lie, .. }, right) => {
                        let (win, lose) = STAKES[t.bet];
                        if *right {
                            format!("¡La pillaste! Apuesta +{win}")
                        } else {
                            format!("Era la {}. Apuesta {lose}", lie + 1)
                        }
                    }
                    (Ask::Cloze { cloze, .. }, true) => format!("Correcto: «{}»", cloze.options[cloze.answer]),
                    (Ask::Cloze { cloze, .. }, false) => format!("Era «{}»", cloze.options[cloze.answer]),
                    (Ask::Match { .. }, true) => "Los tres pares, bien".into(),
                    (Ask::Match { .. }, false) => "Algún par no era; estos son los buenos:".into(),
                    (Ask::Tiles { .. }, true) => "Frase bien montada".into(),
                    (Ask::Tiles { .. }, false) => "No era ese orden".into(),
                };
                col = col.child(
                    div().text_size(look().fs(16.0)).text_color(if *right { look().right } else { look().wrong }).child(verdict),
                );
                if let Ask::Match { pairs, .. } = &t.ask
                    && !*right
                {
                    col = col.child(div().flex().flex_col().gap(look().sp(4.0)).children(pairs.topics.iter().enumerate().map(
                        |(k, topic)| {
                            div()
                                .text_size(look().fs(14.0))
                                .text_color(look().muted)
                                .child(format!("{topic} → {}", pairs.claims[pairs.answer[k]]))
                        },
                    )));
                }
                if let Some(r) = response {
                    col = col.child(div().text_size(look().fs(14.0)).text_color(look().muted).child(format!("Tu respuesta: {r}")));
                }
                let mut idea = div()
                    .p(look().sp(16.0))
                    .rounded(look().r(6.0))
                    .bg(look().card)
                    .flex()
                    .flex_col()
                    .gap(look().sp(8.0))
                    .child(div().text_size(look().fs(12.0)).text_color(look().muted).child("La idea"))
                    .child(div().text_size(look().fs(18.0)).line_height(look().fs(26.0)).text_color(look().text).child(t.concept.claim.clone()));
                if let Some(w) = &t.why {
                    idea = idea.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(look().sp(2.0))
                            .pt(look().sp(4.0))
                            .child(div().text_size(look().fs(12.0)).text_color(look().muted).child("Por qué"))
                            .child(div().text_size(look().fs(15.0)).line_height(look().fs(22.0)).text_color(look().text).child(w.clone())),
                    );
                }
                if let Some(c) = &t.concept.context {
                    idea = idea.child(div().text_size(look().fs(14.0)).text_color(look().muted).child(format!("Ejemplo: {c}")));
                }
                // The idea already on screen is not shown again.
                let repeats = match &t.ask {
                    Ask::TrueFalse { shown_true: true, .. } => t.concept.context.is_none() && t.why.is_none(),
                    _ => false,
                };
                if !repeats {
                    col = col.child(idea);
                }
                if let Phase::Revealed { marking: Some(m), .. } = &t.phase {
                    for (label, items, color) in
                        [("Tenías", &m.covered, look().right), ("Faltó", &m.missing, look().muted), ("No se sigue de la idea", &m.wrong, look().wrong)]
                    {
                        if !items.is_empty() {
                            col = col.child(
                                div()
                                    .text_size(look().fs(14.0))
                                    .text_color(color)
                                    .child(format!("{label}: {}", items.join(" · "))),
                            );
                        }
                    }
                }
                if let Some(r) = &self.last_reward {
                    let mut line = if r.xp > 0 { format!("+{} XP", r.xp) } else { "sin XP esta vez".into() };
                    if r.critical {
                        line.push_str(" · crítico ×3");
                    }
                    if self.climbed {
                        line.push_str(" · idea consolidada");
                    }
                    col = col.child(div().text_size(look().fs(13.0)).text_color(look().accent).child(line));
                }
                if matches!(t.phase, Phase::Rejecting { .. }) {
                    col = col
                        .child(div().text_size(look().fs(13.0)).text_color(look().muted).child("¿Qué falla en este ejercicio? (se convierte en una regla)"))
                        .child(self.answer.clone());
                }
            }
        }
        col
    }
}
