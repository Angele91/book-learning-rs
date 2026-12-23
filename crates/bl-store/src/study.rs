//! Concepts, their two exercises, answers, rejections, notes and rules.

use bl_core::reward::Reward;
use bl_core::srs::{Grade, START_EASE, Schedule, State, Tier};
use rusqlite::{OptionalExtension, Row, params};

use crate::{Result, Store, reading::new_id};

#[derive(Debug, Clone, PartialEq)]
pub struct Concept {
    pub id: String,
    pub book_id: String,
    pub chapter_index: i64,
    pub unit_key: String,
    pub anchor_id: String,
    pub claim: String,
    pub context: Option<String>,
    pub topic: String,
    pub source_quote: String,
    pub importance: i64,
    pub schedule: Schedule,
    pub suspended: bool,
    pub judged: bool,
}

/// A concept as generation hands it over, with the exercises that passed.
#[derive(Debug, Clone, PartialEq)]
pub struct NewConcept {
    pub anchor_id: String,
    pub claim: String,
    pub context: Option<String>,
    pub topic: String,
    pub source_quote: String,
    pub importance: i64,
    /// The false statement for true/false, when it passed.
    pub false_statement: Option<String>,
    /// The written question, when it passed.
    pub question: Option<String>,
    /// Why the idea holds, as the book argues it, when the book gives a reason.
    pub why: Option<String>,
    /// Set aside by the judge: stored, never asked.
    pub suspended: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Exercise {
    pub id: String,
    pub concept_id: String,
    pub kind: String,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    pub concept_id: String,
    pub exercise_id: Option<String>,
    pub kind: String,
    pub shown_true: Option<bool>,
    pub response: Option<String>,
    pub grade: Grade,
    pub model_grade: Option<Grade>,
    pub marking_json: Option<String>,
    pub elapsed_ms: Option<i64>,
    pub answered_at: i64,
}

const CONCEPT_COLUMNS: &str = "id, book_id, chapter_index, unit_key, anchor_id, claim, context, topic, source_quote, \
     importance, tier, state, streak, due_at, interval_days, ease, lapses, reps, suspended, judged";

fn concept_row(r: &Row) -> rusqlite::Result<Concept> {
    Ok(Concept {
        id: r.get(0)?,
        book_id: r.get(1)?,
        chapter_index: r.get(2)?,
        unit_key: r.get(3)?,
        anchor_id: r.get(4)?,
        claim: r.get(5)?,
        context: r.get(6)?,
        topic: r.get(7)?,
        source_quote: r.get(8)?,
        importance: r.get(9)?,
        schedule: Schedule {
            tier: Tier::parse(&r.get::<_, String>(10)?),
            state: State::parse(&r.get::<_, String>(11)?),
            streak: r.get::<_, i64>(12)? as u32,
            due_at: r.get(13)?,
            interval_days: r.get(14)?,
            ease: r.get(15)?,
            lapses: r.get::<_, i64>(16)? as u32,
            reps: r.get::<_, i64>(17)? as u32,
        },
        suspended: r.get::<_, i64>(18)? != 0,
        judged: r.get::<_, i64>(19)? != 0,
    })
}

/// Lower case, letters and digits only: two rules that say the same thing.
pub fn norm(s: &str) -> String {
    bl_core::checks::words(s).join(" ")
}

/// A rule as Settings shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleShown {
    pub id: String,
    pub text: String,
    /// The book it is for; None for every book.
    pub book: Option<String>,
    pub hits: usize,
}

impl Store {
    /// Stores the concepts of one stretch and marks it studied, in one
    /// transaction: a stretch is generated once.
    pub fn store_unit(
        &mut self,
        book_id: &str,
        chapter_index: i64,
        unit_key: &str,
        concepts: &[NewConcept],
        prompt_version: i64,
        now: i64,
    ) -> Result<Vec<String>> {
        self.transaction(|c| {
            let mut ids = Vec::new();
            for n in concepts {
                let id = new_id();
                c.execute(
                    "INSERT INTO concepts (id, book_id, chapter_index, unit_key, anchor_id, claim, context, topic, source_quote, \
                     importance, due_at, ease, suspended, suspend_reason, judged, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 1, ?11, ?11)",
                    params![
                        id,
                        book_id,
                        chapter_index,
                        unit_key,
                        n.anchor_id,
                        n.claim,
                        n.context,
                        n.topic,
                        n.source_quote,
                        n.importance,
                        now,
                        START_EASE,
                        n.suspended.is_some() as i64,
                        n.suspended
                    ],
                )?;
                // True/false, and the question on the front of the
                // «Recuerda y gira» card (free writing was dropped 2026-12-10).
                for (kind, prompt) in [("tf", &n.false_statement), ("recall", &n.question)] {
                    if let Some(p) = prompt {
                        c.execute(
                            "INSERT INTO exercises (id, concept_id, kind, prompt, prompt_version, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![new_id(), id, kind, p, prompt_version, now],
                        )?;
                    }
                }
                if let Some(w) = &n.why {
                    c.execute(
                        "INSERT INTO concept_reasons (concept_id, reason, prompt_version, created_at) VALUES (?1, ?2, ?3, ?4)",
                        params![id, w, prompt_version, now],
                    )?;
                }
                ids.push(id);
            }
            c.execute(
                "INSERT OR REPLACE INTO units_studied (book_id, chapter_index, unit_key, concepts, generated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![book_id, chapter_index, unit_key, concepts.len() as i64, now],
            )?;
            Ok(ids)
        })
    }

    pub fn unit_studied(&self, book_id: &str, chapter_index: i64, unit_key: &str) -> Result<bool> {
        Ok(self
            .conn()
            .query_row(
                "SELECT 1 FROM units_studied WHERE book_id = ?1 AND chapter_index = ?2 AND unit_key = ?3",
                params![book_id, chapter_index, unit_key],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// The live concepts of these stretches, stretch by stretch and in
    /// reading order within each: the exercises of a reading session, due
    /// or not, new or not.
    pub fn unit_concepts(&self, book_id: &str, units: &[(i64, String)]) -> Result<Vec<Concept>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {CONCEPT_COLUMNS} FROM concepts
             WHERE book_id = ?1 AND chapter_index = ?2 AND unit_key = ?3 AND suspended = 0
             ORDER BY anchor_id, id"
        ))?;
        let mut out = Vec::new();
        for (chapter, key) in units {
            let rows = stmt.query_map(params![book_id, chapter, key], concept_row)?;
            out.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
        }
        Ok(out)
    }

    /// Up to `n` other ideas from the same chapter (the true statements of
    /// «find the lie»), the most important first.
    pub fn sibling_claims(&self, concept: &Concept, n: usize) -> Result<Vec<String>> {
        let mut stmt = self.conn().prepare(
            "SELECT claim FROM concepts WHERE book_id = ?1 AND chapter_index = ?2 AND id <> ?3 AND suspended = 0
             ORDER BY importance DESC, id LIMIT ?4",
        )?;
        let rows = stmt.query_map(
            params![concept.book_id, concept.chapter_index, concept.id, n as i64],
            |r| r.get(0),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Up to `n` other concepts of the same chapter, the most important
    /// first (the extra pieces of matching and sorting exercises).
    pub fn sibling_concepts(&self, concept: &Concept, n: usize) -> Result<Vec<Concept>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {CONCEPT_COLUMNS} FROM concepts WHERE book_id = ?1 AND chapter_index = ?2 AND id <> ?3 AND suspended = 0
             ORDER BY importance DESC, id LIMIT ?4"
        ))?;
        let rows = stmt.query_map(params![concept.book_id, concept.chapter_index, concept.id, n as i64], concept_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Why an idea holds, shown with it once answered; None when no reason
    /// was written for it.
    pub fn concept_reason(&self, concept_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT reason FROM concept_reasons WHERE concept_id = ?1", [concept_id], |r| r.get::<_, String>(0))
            .optional()?
            // An empty reason marks an idea whose passage gave none.
            .filter(|r| !r.trim().is_empty()))
    }

    pub fn set_concept_reason(&self, concept_id: &str, reason: &str, prompt_version: i64, now: i64) -> Result<()> {
        self.conn().execute(
            "INSERT INTO concept_reasons (concept_id, reason, prompt_version, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(concept_id) DO UPDATE SET reason = excluded.reason, prompt_version = excluded.prompt_version, created_at = excluded.created_at",
            params![concept_id, reason, prompt_version, now],
        )?;
        Ok(())
    }

    pub fn concept(&self, id: &str) -> Result<Option<Concept>> {
        Ok(self
            .conn()
            .query_row(&format!("SELECT {CONCEPT_COLUMNS} FROM concepts WHERE id = ?1"), [id], concept_row)
            .optional()?)
    }

    /// What is owed now: reviews first, oldest debt first, then at most
    /// `new_allowed` concepts never answered (the daily cap on new ones);
    /// at most `limit` in all.
    pub fn due_concepts(&self, now: i64, limit: usize, new_allowed: usize) -> Result<Vec<Concept>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {CONCEPT_COLUMNS} FROM concepts WHERE suspended = 0 AND due_at <= ?1 AND state != 'new' \
             ORDER BY due_at, importance DESC LIMIT ?2"
        ))?;
        let mut out: Vec<Concept> =
            stmt.query_map(params![now, limit as i64], concept_row)?.collect::<rusqlite::Result<_>>()?;
        let room = limit.saturating_sub(out.len()).min(new_allowed);
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {CONCEPT_COLUMNS} FROM concepts WHERE suspended = 0 AND due_at <= ?1 AND state = 'new' \
             ORDER BY importance DESC, due_at LIMIT ?2"
        ))?;
        out.extend(stmt.query_map(params![now, room as i64], concept_row)?.collect::<rusqlite::Result<Vec<_>>>()?);
        Ok(out)
    }

    /// Concepts answered for the first time at or after `since`.
    pub fn introduced_since(&self, since: i64) -> Result<usize> {
        Ok(self.conn().query_row(
            "SELECT count(*) FROM (SELECT min(answered_at) AS first FROM attempts GROUP BY concept_id) WHERE first >= ?1",
            [since],
            |r| r.get::<_, i64>(0),
        )? as usize)
    }

    /// How many are owed now with the daily cap applied, and how many of
    /// those are new.
    pub fn due_count(&self, now: i64, new_allowed: usize) -> Result<(i64, i64)> {
        let (reviews, new): (i64, i64) = self.conn().query_row(
            "SELECT coalesce(sum(state != 'new'), 0), coalesce(sum(state = 'new'), 0) FROM concepts \
             WHERE suspended = 0 AND due_at <= ?1",
            [now],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let new = new.min(new_allowed as i64);
        Ok((reviews + new, new))
    }

    /// The live exercise of a kind for a concept, if one passed.
    pub fn exercise(&self, concept_id: &str, kind: &str) -> Result<Option<Exercise>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT id, concept_id, kind, prompt FROM exercises \
                 WHERE concept_id = ?1 AND kind = ?2 AND rejected_at IS NULL ORDER BY created_at DESC LIMIT 1",
                params![concept_id, kind],
                |r| {
                    Ok(Exercise {
                        id: r.get(0)?,
                        concept_id: r.get(1)?,
                        kind: r.get(2)?,
                        prompt: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Stores an answer, the schedule it earned and what it paid, together.
    pub fn record_attempt(&mut self, a: &Attempt, next: &Schedule, reward: &Reward) -> Result<()> {
        self.transaction(|c| {
            let attempt_id = new_id();
            c.execute(
                "INSERT INTO rewards (attempt_id, xp, multiplier, combo, critical, earned_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![attempt_id, reward.xp, reward.multiplier, reward.combo as i64, reward.critical as i64, a.answered_at],
            )?;
            c.execute(
                "INSERT INTO attempts (id, concept_id, exercise_id, kind, shown_true, response, grade, model_grade, marking_json, elapsed_ms, answered_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    attempt_id,
                    a.concept_id,
                    a.exercise_id,
                    a.kind,
                    a.shown_true.map(i64::from),
                    a.response,
                    a.grade.as_str(),
                    a.model_grade.map(Grade::as_str),
                    a.marking_json,
                    a.elapsed_ms,
                    a.answered_at
                ],
            )?;
            c.execute(
                "UPDATE concepts SET tier = ?2, state = ?3, streak = ?4, due_at = ?5, interval_days = ?6, ease = ?7, \
                 lapses = ?8, reps = ?9, updated_at = ?10 WHERE id = ?1",
                params![
                    a.concept_id,
                    next.tier.as_str(),
                    next.state.as_str(),
                    next.streak as i64,
                    next.due_at,
                    next.interval_days,
                    next.ease,
                    next.lapses as i64,
                    next.reps as i64,
                    a.answered_at
                ],
            )?;
            Ok(())
        })
    }

    /// The reader turned an exercise down, with an optional reason.
    pub fn reject_exercise(&mut self, ex: &Exercise, reason: Option<&str>, rule_id: Option<&str>, now: i64) -> Result<()> {
        self.transaction(|c| {
            c.execute("UPDATE exercises SET rejected_at = ?2 WHERE id = ?1", params![ex.id, now])?;
            c.execute(
                "INSERT INTO rejections (id, exercise_id, concept_id, reason, rule_id, rejected_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![new_id(), ex.id, ex.concept_id, reason, rule_id, now],
            )?;
            Ok(())
        })
    }

    pub fn add_exercise(&self, concept_id: &str, kind: &str, prompt: &str, version: i64, now: i64) -> Result<()> {
        self.conn().execute(
            "INSERT INTO exercises (id, concept_id, kind, prompt, prompt_version, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![new_id(), concept_id, kind, prompt, version, now],
        )?;
        Ok(())
    }

    pub fn mark_judged(&self, id: &str, now: i64) -> Result<()> {
        self.conn().execute("UPDATE concepts SET judged = 1, updated_at = ?2 WHERE id = ?1", params![id, now])?;
        Ok(())
    }

    pub fn suspend_concept(&self, id: &str, reason: &str, now: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE concepts SET suspended = 1, suspend_reason = ?2, judged = 1, updated_at = ?3 WHERE id = ?1",
            params![id, reason, now],
        )?;
        Ok(())
    }

    pub fn record_failure(&self, book_id: &str, concept_id: Option<&str>, kind: &str, stage: &str, reason: &str, now: i64) -> Result<()> {
        self.conn().execute(
            "INSERT INTO gen_failures (id, concept_id, book_id, kind, stage, reason, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![new_id(), concept_id, book_id, kind, stage, reason, now],
        )?;
        Ok(())
    }

    /// A note left during the exercises: kept, and made a rule for the
    /// book's next exercises (for every book when there is none).
    pub fn add_study_note(
        &self,
        book_id: Option<&str>,
        concept_id: Option<&str>,
        exercise_kind: Option<&str>,
        text: &str,
        now: i64,
    ) -> Result<String> {
        let rule = self.add_rule(book_id, text, now)?;
        let id = new_id();
        self.conn().execute(
            "INSERT INTO study_notes (id, book_id, concept_id, exercise_kind, text, rule_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, book_id, concept_id, exercise_kind, text, rule, now],
        )?;
        Ok(id)
    }

    /// Every rule in force, for Settings: (id, text, book title or None for
    /// every book, times given).
    pub fn rules_in_force(&self) -> Result<Vec<RuleShown>> {
        let mut stmt = self.conn().prepare(
            "SELECT r.id, r.text, b.title, r.hits FROM rules r LEFT JOIN books b ON b.id = r.book_id
             WHERE r.active = 1 ORDER BY r.updated_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(RuleShown { id: r.get(0)?, text: r.get(1)?, book: r.get(2)?, hits: r.get::<_, i64>(3)? as usize })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A rule taken away: the next exercises no longer follow it.
    pub fn retire_rule(&self, id: &str, now: i64) -> Result<()> {
        self.conn().execute("UPDATE rules SET active = 0, updated_at = ?2 WHERE id = ?1", params![id, now])?;
        Ok(())
    }

    /// The rules every generation for this book is shown: global and its own.
    pub fn active_rules(&self, book_id: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn().prepare(
            "SELECT text FROM rules WHERE active = 1 AND (book_id IS NULL OR book_id = ?1) ORDER BY hits DESC, created_at",
        )?;
        let rows = stmt.query_map([book_id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A rule from a rejection: a repeat adds a hit instead of a row.
    pub fn add_rule(&self, book_id: Option<&str>, text: &str, now: i64) -> Result<String> {
        let n = norm(text);
        let existing: Option<String> = self
            .conn()
            .query_row(
                "SELECT id FROM rules WHERE norm = ?1 AND book_id IS ?2",
                params![n, book_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            self.conn().execute(
                "UPDATE rules SET hits = hits + 1, active = 1, updated_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            return Ok(id);
        }
        let id = new_id();
        self.conn().execute(
            "INSERT INTO rules (id, book_id, text, norm, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![id, book_id, text, n, now],
        )?;
        Ok(id)
    }

    /// All the XP ever earned.
    pub fn total_xp(&self) -> Result<i64> {
        Ok(self.conn().query_row("SELECT coalesce(sum(xp), 0) FROM rewards", [], |r| r.get(0))?)
    }

    /// Answers given since `since`, and how many were right.
    /// Per kind of exercise since `since`: (kind, answers, right ones).
    pub fn kind_records(&self, since: i64) -> Result<Vec<(String, usize, usize)>> {
        let mut st = self.conn().prepare(
            "SELECT kind, count(*), coalesce(sum(grade IN ('good', 'easy', 'hard')), 0) FROM attempts
             WHERE answered_at >= ?1 GROUP BY kind ORDER BY kind",
        )?;
        let rows = st.query_map([since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize, r.get::<_, i64>(2)? as usize)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn answered_since(&self, since: i64) -> Result<(i64, i64)> {
        Ok(self.conn().query_row(
            "SELECT count(*), coalesce(sum(grade IN ('good', 'easy')), 0) FROM attempts WHERE answered_at >= ?1",
            [since],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Book, upsert_book};

    fn store() -> Store {
        let s = Store::open_in_memory().unwrap();
        upsert_book(
            s.conn(),
            &Book {
                id: "b".into(),
                title: "T".into(),
                author: None,
                language: None,
                file_path: "/x".into(),
                cover_path: None,
                added_at: 0,
                last_opened_at: None,
                spine_count: 3,
            },
        )
        .unwrap();
        s
    }

    fn new_concept(claim: &str, suspended: Option<&str>) -> NewConcept {
        NewConcept {
            anchor_id: "b0001".into(),
            claim: claim.into(),
            context: None,
            topic: "t".into(),
            source_quote: "q".into(),
            importance: 2,
            false_statement: Some("falsa".into()),
            question: Some("¿pregunta?".into()),
            why: Some("porque sí".into()),
            suspended: suspended.map(String::from),
        }
    }

    #[test]
    fn a_stretch_is_stored_once_with_its_exercises_and_suspended_ones_never_come_due() {
        let mut s = store();
        assert!(!s.unit_studied("b", 1, "b0000").unwrap());
        s.store_unit("b", 1, "b0000", &[new_concept("A", None), new_concept("B", Some("an example"))], 1, 100)
            .unwrap();
        assert!(s.unit_studied("b", 1, "b0000").unwrap());
        let due = s.due_concepts(100, 10, 20).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].claim, "A");
        assert_eq!(s.due_count(100, 20).unwrap(), (1, 1));
        assert!(s.exercise(&due[0].id, "tf").unwrap().is_some());
        assert!(s.exercise(&due[0].id, "recall").unwrap().is_some(), "the card's question is stored");
        assert_eq!(s.concept_reason(&due[0].id).unwrap().as_deref(), Some("porque sí"));
        s.set_concept_reason(&due[0].id, "otra razón", 3, 200).unwrap();
        assert_eq!(s.concept_reason(&due[0].id).unwrap().as_deref(), Some("otra razón"));
    }

    #[test]
    fn a_sessions_concepts_are_its_stretches_live_ones_due_or_not() {
        let mut s = store();
        let at = |anchor: &str, claim: &str| NewConcept { anchor_id: anchor.into(), ..new_concept(claim, None) };
        s.store_unit("b", 1, "b0000", &[at("b0009", "Segunda"), at("b0002", "Primera")], 1, 0).unwrap();
        s.store_unit("b", 1, "b0020", &[new_concept("Otro tramo", None)], 1, 0).unwrap();
        s.store_unit("b", 2, "b0000", &[at("b0003", "Tercera"), new_concept("Oculta", Some("ejemplo"))], 1, 0)
            .unwrap();
        // Not due yet: a session asks it all the same.
        s.conn().execute("UPDATE concepts SET due_at = 9999999999999", []).unwrap();
        let claims = |units: &[(i64, String)]| -> Vec<String> {
            s.unit_concepts("b", units).unwrap().into_iter().map(|c| c.claim).collect()
        };
        assert_eq!(
            claims(&[(1, "b0000".into()), (2, "b0000".into())]),
            ["Primera", "Segunda", "Tercera"],
            "stretch by stretch, in reading order, without the other stretch or the suspended one"
        );
        assert!(claims(&[]).is_empty());
        assert!(s.unit_concepts("otro", &[(1, "b0000".into())]).unwrap().is_empty(), "another book's are not");
    }

    #[test]
    fn an_answer_moves_the_schedule_and_a_rejection_hides_the_exercise() {
        let mut s = store();
        let id = s.store_unit("b", 1, "", &[new_concept("A", None)], 1, 0).unwrap().remove(0);
        let c = s.concept(&id).unwrap().unwrap();
        let next = bl_core::srs::next_review(&c.schedule, Grade::Good, 10);
        let ex = s.exercise(&id, "tf").unwrap().unwrap();
        s.record_attempt(
            &Attempt {
                concept_id: id.clone(),
                exercise_id: Some(ex.id.clone()),
                kind: "tf".into(),
                shown_true: Some(false),
                response: None,
                grade: Grade::Good,
                model_grade: None,
                marking_json: None,
                elapsed_ms: Some(2000),
                answered_at: 10,
            },
            &next,
            &bl_core::reward::reward_for(1, Grade::Good, 0, 0.5),
        )
        .unwrap();
        assert_eq!(s.total_xp().unwrap(), 1);
        assert_eq!(s.concept(&id).unwrap().unwrap().schedule.tier, Tier::Recall);
        assert!(s.due_concepts(11, 10, 20).unwrap().is_empty());
        assert_eq!(s.introduced_since(10).unwrap(), 1);
        assert_eq!(s.introduced_since(11).unwrap(), 0);
        assert_eq!(s.answered_since(0).unwrap(), (1, 1));
        s.reject_exercise(&ex, Some("vaga"), None, 20).unwrap();
        assert!(s.exercise(&id, "tf").unwrap().is_none());
    }

    #[test]
    fn new_concepts_are_capped_and_reviews_come_first() {
        let mut s = store();
        let many: Vec<NewConcept> = (0..5).map(|i| new_concept(&format!("C{i}"), None)).collect();
        let ids = s.store_unit("b", 1, "", &many, 1, 0).unwrap();
        // One of them has been answered before: a review, due now.
        s.conn().execute("UPDATE concepts SET state = 'review', due_at = 50 WHERE id = ?1", [&ids[4]]).unwrap();
        let due = s.due_concepts(100, 10, 2).unwrap();
        assert_eq!(due.len(), 3, "the review and two new");
        assert_eq!(due[0].id, ids[4], "reviews first");
        assert_eq!(s.due_count(100, 2).unwrap(), (3, 2));
        assert_eq!(s.due_concepts(100, 10, 0).unwrap().len(), 1, "no room for new ones");
    }

    #[test]
    fn a_note_is_kept_becomes_a_rule_and_can_be_taken_away() {
        let s = store();
        s.add_study_note(Some("b"), Some("c1"), Some("tf"), "La frase falsa era obvia", 5).unwrap();
        s.add_study_note(None, None, None, "Más ejemplos concretos", 6).unwrap();
        let notes: i64 = s.conn().query_row("SELECT count(*) FROM study_notes", [], |r| r.get(0)).unwrap();
        assert_eq!(notes, 2);
        assert_eq!(s.active_rules("b").unwrap().len(), 2, "the book's rule and the one for every book");
        let shown = s.rules_in_force().unwrap();
        assert_eq!(shown[0].text, "Más ejemplos concretos");
        assert_eq!(shown[0].book, None);
        assert_eq!(shown[1].book.as_deref(), Some("T"));
        s.retire_rule(&shown[1].id, 7).unwrap();
        assert_eq!(s.active_rules("b").unwrap(), vec!["Más ejemplos concretos".to_string()]);
    }

    #[test]
    fn a_repeated_rule_adds_a_hit() {
        let s = store();
        let a = s.add_rule(None, "No menciones a personas.", 1).unwrap();
        let b = s.add_rule(None, "no menciones a personas", 2).unwrap();
        assert_eq!(a, b);
        assert_eq!(s.active_rules("b").unwrap(), vec!["No menciones a personas."]);
    }
}
