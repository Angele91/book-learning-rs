//! When a concept comes back (v1's `shared/schedule.ts`), on a ladder of two
//! rungs: true/false (`Recognise`) and the written question (`Recall`).
//!
//! SM-2, not FSRS: FSRS is fitted to a review history and this library has
//! barely one. `attempts` keeps every answer so a fitted scheduler can replace
//! this function later. No interval fuzz, so every output can be asserted.

pub const DAY_MS: i64 = 86_400_000;
const MINUTE_MS: i64 = 60_000;

/// How long a lapsed or struggling concept waits before its next attempt.
pub const RELEARN_MINUTES: i64 = 10;
const MIN_EASE: f64 = 1.3;
const MAX_EASE: f64 = 2.7;
pub const START_EASE: f64 = 2.5;
const MAX_INTERVAL_DAYS: f64 = 365.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Recognise,
    Recall,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Recognise => "recognise",
            Tier::Recall => "recall",
        }
    }

    /// v1's `produce` is gone; a concept that reached it is asked as `recall`.
    pub fn parse(s: &str) -> Tier {
        if s == "recognise" { Tier::Recognise } else { Tier::Recall }
    }

    /// How far the interval grows for an answer given at this rung.
    fn growth(self) -> f64 {
        match self {
            Tier::Recognise => 0.7,
            Tier::Recall => 1.0,
        }
    }

    /// Consecutive successes that earn the next rung; `None` is the top.
    fn promote_after(self) -> Option<u32> {
        match self {
            Tier::Recognise => Some(1),
            Tier::Recall => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    New,
    Learning,
    Review,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::New => "new",
            State::Learning => "learning",
            State::Review => "review",
        }
    }

    pub fn parse(s: &str) -> State {
        match s {
            "learning" => State::Learning,
            "review" => State::Review,
            _ => State::New,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grade {
    Again,
    Hard,
    Good,
    Easy,
}

impl Grade {
    pub fn as_str(self) -> &'static str {
        match self {
            Grade::Again => "again",
            Grade::Hard => "hard",
            Grade::Good => "good",
            Grade::Easy => "easy",
        }
    }

    pub fn parse(s: &str) -> Option<Grade> {
        Some(match s {
            "again" => Grade::Again,
            "hard" => Grade::Hard,
            "good" => Grade::Good,
            "easy" => Grade::Easy,
            _ => return None,
        })
    }

    /// A correct answer reached with help is at most `hard`.
    pub fn helped(self, helped: bool) -> Grade {
        if helped && matches!(self, Grade::Good | Grade::Easy) { Grade::Hard } else { self }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Schedule {
    pub tier: Tier,
    pub state: State,
    pub streak: u32,
    pub due_at: i64,
    pub interval_days: f64,
    pub ease: f64,
    pub lapses: u32,
    pub reps: u32,
}

fn clamp_ease(e: f64) -> f64 {
    e.clamp(MIN_EASE, MAX_EASE)
}

fn clamp_interval(d: f64) -> f64 {
    d.clamp(0.0, MAX_INTERVAL_DAYS)
}

fn round2(n: f64) -> f64 {
    (n * 100.0).round() / 100.0
}

fn days(d: f64) -> i64 {
    (d * DAY_MS as f64).round() as i64
}

/// Whether an answer given outside the due queue may move the concept: only
/// when it was owed a review anyway, or has been forgotten before.
pub fn practice_counts(due_at: i64, lapses: u32, now: i64) -> bool {
    due_at <= now || lapses > 0
}

/// The next schedule. The rung the answer was *given at* sets the growth; a
/// failure drops one rung, never past the bottom.
pub fn next_review(c: &Schedule, grade: Grade, now: i64) -> Schedule {
    next_review_with(c, grade, now, 1.0)
}

/// The shortest the reading lever may make a first interval.
const MIN_FIRST_INTERVAL_SCALE: f64 = 0.25;

/// [`next_review`] with the reading lever (`recall::reading_lever`): the
/// first interval out of learning, times `first_interval_scale`. A broken
/// scale (not in 0..=1) is read as 1: doing nothing beats doing something
/// in the wrong direction.
pub fn next_review_with(c: &Schedule, grade: Grade, now: i64, first_interval_scale: f64) -> Schedule {
    let scale = if first_interval_scale.is_finite() && first_interval_scale > 0.0 && first_interval_scale <= 1.0 {
        first_interval_scale.max(MIN_FIRST_INTERVAL_SCALE)
    } else {
        1.0
    };
    let reps = c.reps + 1;
    let growth = c.tier.growth();
    let learning = matches!(c.state, State::New | State::Learning);
    match grade {
        Grade::Again => Schedule {
            tier: Tier::Recognise,
            streak: 0,
            state: State::Learning,
            due_at: now + RELEARN_MINUTES * MINUTE_MS,
            interval_days: 0.0,
            ease: clamp_ease(c.ease - 0.2),
            lapses: c.lapses + 1,
            reps,
        },
        Grade::Hard if learning => Schedule {
            streak: 0,
            state: State::Learning,
            due_at: now + RELEARN_MINUTES * MINUTE_MS,
            interval_days: 0.0,
            reps,
            ..*c
        },
        Grade::Hard => {
            let interval_days = clamp_interval(round2(c.interval_days.max(1.0) * 1.2));
            Schedule {
                streak: 0,
                state: State::Review,
                due_at: now + days(interval_days),
                interval_days,
                ease: clamp_ease(c.ease - 0.15),
                reps,
                ..*c
            }
        }
        Grade::Good | Grade::Easy => {
            let easy = grade == Grade::Easy;
            let streak = c.streak + 1;
            let climbed = c.tier.promote_after().is_some_and(|n| streak >= n);
            let tier = if climbed { Tier::Recall } else { c.tier };
            let streak = if climbed { 0 } else { streak };
            let (interval_days, ease) = if learning {
                (clamp_interval(round2(if easy { 4.0 } else { 1.0 } * growth * scale)), c.ease)
            } else {
                let base = c.interval_days.max(1.0);
                let ease = if easy { clamp_ease(c.ease + 0.15) } else { c.ease };
                let grown = if easy { base * ease * 1.3 * growth } else { base * ease * growth };
                (clamp_interval(round2(grown)), ease)
            };
            Schedule {
                tier,
                streak,
                state: State::Review,
                due_at: now + days(interval_days),
                interval_days,
                ease,
                lapses: c.lapses,
                reps,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_concept() -> Schedule {
        Schedule {
            tier: Tier::Recognise,
            state: State::New,
            streak: 0,
            due_at: 0,
            interval_days: 0.0,
            ease: START_EASE,
            lapses: 0,
            reps: 0,
        }
    }

    #[test]
    fn one_right_true_false_climbs_to_the_written_question() {
        let s = next_review(&new_concept(), Grade::Good, 0);
        assert_eq!(s.tier, Tier::Recall);
        assert_eq!(s.state, State::Review);
        assert_eq!(s.interval_days, 0.7, "a recognised answer grows by 0.7");
        assert_eq!(s.streak, 0, "climbing resets the count");
    }

    #[test]
    fn again_goes_back_ten_minutes_and_one_rung() {
        let mut c = new_concept();
        c.tier = Tier::Recall;
        c.state = State::Review;
        c.interval_days = 10.0;
        let s = next_review(&c, Grade::Again, 1_000);
        assert_eq!(s.tier, Tier::Recognise);
        assert_eq!(s.due_at, 1_000 + 10 * 60_000);
        assert_eq!(s.lapses, 1);
        assert!((s.ease - 2.3).abs() < 1e-9);
    }

    #[test]
    fn review_intervals_grow_by_ease_and_easy_by_more() {
        let mut c = new_concept();
        c.tier = Tier::Recall;
        c.state = State::Review;
        c.interval_days = 4.0;
        assert_eq!(next_review(&c, Grade::Good, 0).interval_days, 10.0);
        let easy = next_review(&c, Grade::Easy, 0);
        assert_eq!(easy.interval_days, round2(4.0 * 2.65 * 1.3));
        assert_eq!(next_review(&c, Grade::Hard, 0).interval_days, 4.8);
        c.interval_days = 300.0;
        assert_eq!(next_review(&c, Grade::Good, 0).interval_days, 365.0, "capped at a year");
    }

    #[test]
    fn hard_while_learning_stays_on_the_ten_minute_step() {
        let s = next_review(&new_concept(), Grade::Hard, 0);
        assert_eq!((s.tier, s.state, s.interval_days), (Tier::Recognise, State::Learning, 0.0));
    }

    #[test]
    fn help_caps_a_grade_at_hard() {
        assert_eq!(Grade::Good.helped(true), Grade::Hard);
        assert_eq!(Grade::Again.helped(true), Grade::Again);
        assert_eq!(Grade::Easy.helped(false), Grade::Easy);
    }

    #[test]
    fn the_lever_shortens_only_the_first_interval() {
        let first = next_review_with(&new_concept(), Grade::Good, 0, 1.0).interval_days;
        let lever = next_review_with(&new_concept(), Grade::Good, 0, 0.6).interval_days;
        assert!((lever - round2(first * 0.6)).abs() < 1e-9);
        assert_eq!(next_review_with(&new_concept(), Grade::Good, 0, 7.0).interval_days, first, "a broken scale is 1");
        let review = next_review(&new_concept(), Grade::Good, 0);
        assert_eq!(
            next_review_with(&review, Grade::Good, 0, 0.6).interval_days,
            next_review(&review, Grade::Good, 0).interval_days,
            "once reviewed, the concept speaks for itself"
        );
    }
}
