//! Writing a stretch's concepts and their true/false exercise, and judging
//! them before anything is stored.
//!
//! One stretch costs at most four calls: write, judge, and - only when
//! something failed - one repair and its judge. What fails twice is dropped:
//! a concept without a good false statement waits for one, and a concept the
//! judge calls an example in disguise is stored suspended. Free writing was
//! dropped (2026-12-10); the question is written again (2026-12-10) as the
//! front of the «Recuerda y gira» card. Everything is written in plain
//! language ([`PLAIN`]), the level the reader picked from samples.

use std::collections::HashSet;

use bl_core::checks::{self, Failure};
use serde_json::{Value, json};

use crate::{AiError, Claude, Structured};

/// Bumped when the prompt changes what a concept is asked for.
pub const PROMPT_VERSION: i64 = 4;
pub const MAX_CONCEPTS: usize = 15;
const WORDS_PER_CONCEPT: usize = 400;
pub const MIN_UNIT_WORDS: usize = 250;
pub(crate) const LIMIT_CLAIM: usize = 200;
pub(crate) const LIMIT_TOPIC: usize = 120;
const LIMIT_QUOTE: usize = 1_000;

/// The text of one stretch, block by block.
#[derive(Debug, Clone)]
pub struct UnitText {
    pub book_title: String,
    pub language: String,
    pub section_title: String,
    pub blocks: Vec<(String, String)>,
}

impl UnitText {
    pub fn words(&self) -> usize {
        self.blocks.iter().map(|(_, t)| t.split_whitespace().count()).sum()
    }

    fn joined(&self) -> String {
        self.blocks.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n")
    }
}

/// A concept that survived, with whichever exercises survived with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Written {
    pub anchor_id: String,
    pub claim: String,
    pub context: Option<String>,
    pub topic: String,
    pub source_quote: String,
    pub importance: i64,
    pub question: Option<String>,
    pub false_statement: Option<String>,
    /// Why the idea holds, as the text argues it; shown with the idea.
    pub why: Option<String>,
    /// The judge's reason for setting the concept aside.
    pub suspended: Option<String>,
}

/// Something a filter refused, for `gen_failures`.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    /// The claim of the concept it belonged to.
    pub claim: String,
    /// "concept", "recall" or "tf".
    pub kind: &'static str,
    /// "code" or "judge".
    pub stage: &'static str,
    pub reason: String,
}

pub fn budget(words: usize) -> usize {
    (words as f64 / WORDS_PER_CONCEPT as f64).round().clamp(1.0, MAX_CONCEPTS as f64) as usize
}

pub(crate) const CLOSED_BOOK: &str = "Whoever answers what you write does so weeks from now, from memory, with the book closed. So every field is about the idea itself and never about where it was read: no field may mention, cite or point at the book, the chapter, the author, the text, this passage or this reading - in any language, and not even as a way of giving context. Never write, for example, \"según el capítulo\", \"el capítulo recomienda\", \"el autor sostiene\", \"según el texto\", \"este texto\", \"what does the chapter say\" or \"according to the author\". State the idea instead: \"¿Qué conviene hacer cuando alguien te critica?\", not \"¿Qué recomienda el capítulo cuando alguien te critica?\".";

/// How plain everything written for the reader is: «Simple», the level the
/// reader chose over the book's own wording and an even plainer one.
pub(crate) const PLAIN: &str = "Plain language: a tired reader must understand everything you write on the first read, in a few seconds.
- Keep the book's ideas, not its wording: never translate, and say each idea in plain words.
- Everyday words. Where the book uses a technical, formal or old-fashioned word, use the common one; keep a technical term only when the idea is about that term.
- One sentence of at most 20 words, without chains of commas or clauses.
- Say who does what, in the active voice, with concrete verbs rather than abstract nouns: \"Si te interesas de verdad por los demás, haces amigos\", not \"El interés genuino por el prójimo favorece la formación de amistades\".";

fn rules_block(rules: &[String]) -> String {
    if rules.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = rules.iter().map(|r| format!("- {r}")).collect();
    format!(
        "\n\nThe reader left these rules, turning down earlier questions or noting on them while answering. Follow every one:\n{}",
        lines.join("\n")
    )
}

pub(crate) fn in_language(language: &str) -> String {
    let name = crate::outline::language_name(language);
    if name.is_empty() {
        "the language of the text".into()
    } else {
        format!("{name}, the language of the text")
    }
}

pub fn concept_schema() -> Value {
    let s = |max: usize| json!({ "type": "string", "minLength": 1, "maxLength": max });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["concepts"],
        "properties": {
            "concepts": {
                "type": "array",
                "maxItems": MAX_CONCEPTS,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["claim", "context", "why", "topic", "sourceQuote", "anchorId", "importance", "falseStatement", "question"],
                    "properties": {
                        "claim": s(LIMIT_CLAIM),
                        "context": { "type": "string", "maxLength": LIMIT_CLAIM },
                        "why": { "type": "string", "maxLength": LIMIT_CLAIM },
                        "topic": s(LIMIT_TOPIC),
                        "sourceQuote": s(LIMIT_QUOTE),
                        "anchorId": s(64),
                        "importance": { "type": "integer", "enum": [1, 2, 3] },
                        "falseStatement": s(checks::STATEMENT_CHARS),
                        "question": s(checks::QUESTION_CHARS)
                    }
                }
            }
        }
    })
}

/// The text first, the instructions after it.
pub fn concept_prompt(unit: &UnitText, budget: usize, rules: &[String]) -> String {
    let book = if unit.book_title.is_empty() { String::new() } else { format!("Book: {}\n", unit.book_title) };
    let blocks: Vec<String> = unit
        .blocks
        .iter()
        .map(|(a, t)| format!("<{a}>{t}</{a}>"))
        .collect();
    format!(
        r#"{book}Section: {section}

Every block is wrapped in its own anchor tag. Use those ids, exactly as written, to say where each item comes from.

{text}

The text above is context for you, the writer, and nothing more. Take every idea from it and add nothing it does not contain - but never name it or point at it, because nobody who answers what you write will have it in front of them.

Write at most {budget} concepts: the ideas in this text worth remembering in a month. One concept per idea. If two passages say the same thing, that is one concept.

{closed}

{plain}

For each concept:
- "claim": the idea to know, as one sentence of at most {claim_chars} characters, stated positively and as true in its own right, in general terms that hold away from any example. No names of people, places, studies or works. This sentence is the answer to everything the reader is asked about this concept.
- "context": the example or situation the text used to show the idea, in one short sentence without names, or "" if there is none. It is shown only after the reader answers.
- "why": why the idea holds, as the text argues it - the cause, the mechanism or the evidence it gives - in one plain sentence without names, or "" if the text gives no reason. It is shown with the idea after the reader answers, so it adds the reason and never repeats the claim.
- "topic": two to five everyday words naming what the idea is about, without giving the claim away. It is the hint a reader gets when stuck.
- "sourceQuote": copied verbatim from the block the idea comes from.
- "anchorId": the id of that block, exactly as written above.
- "importance": 3 if the rest of the text does not work without it, 2 if it carries an argument, 1 if it is detail.
- "falseStatement": a statement that is false, shown alone to a reader who must say true or false. It is the opposite idea stated positively - a mistake someone could really believe about this subject - and never the claim with "no" added or one word changed. The same plain style and about the same length as the claim, so neither one stands out. At most {statement_chars} characters.
- "question": a short question whose answer is the claim, on the front of a card the reader turns over. It asks about the idea, never about the book, and cannot be answered with yes or no. At most {question_chars} characters.

Rules:
- An example is not an idea. A story, a case, a named person, a study, a dialogue or a figure is in the text to illustrate something, and the concept is the something. A passage that illustrates nothing statable on its own yields no concept at all.
- Fewer than {budget} is correct when the text makes fewer claims. A scene, a transition or a list of names can produce none.
- Do not comment on the text. There is no reader on the other end of this response; it is a list the app stores.
- Write every field except "sourceQuote" and "anchorId" in {language}.{rules}"#,
        section = unit.section_title,
        text = blocks.join("\n"),
        closed = CLOSED_BOOK,
        plain = PLAIN,
        claim_chars = LIMIT_CLAIM,
        statement_chars = checks::STATEMENT_CHARS,
        question_chars = checks::QUESTION_CHARS,
        language = in_language(&unit.language),
        rules = rules_block(rules),
    )
}

pub(crate) fn clean(v: &Value, max: usize) -> Option<String> {
    let s: String = v
        .as_str()?
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty() && s.chars().count() <= max).then_some(s)
}

fn squash(s: &str) -> String {
    checks::words(s).join("")
}

/// The first filter over the writer's answer. Concepts that cannot be
/// placed in the text, or whose claim fails, are dropped whole; a failing
/// question or false statement costs only that exercise.
pub fn validate_concepts(raw: &Value, unit: &UnitText, budget: usize, refused: &mut Vec<Refusal>) -> Vec<Written> {
    let Some(list) = raw["concepts"].as_array() else { return Vec::new() };
    let known: HashSet<&str> = unit.blocks.iter().map(|(a, _)| a.as_str()).collect();
    let source = squash(&unit.joined());
    let names = checks::names_in(&unit.joined());
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for o in list {
        if out.len() >= budget {
            break;
        }
        let (Some(claim), Some(topic), Some(quote), Some(anchor)) = (
            clean(&o["claim"], LIMIT_CLAIM),
            clean(&o["topic"], LIMIT_TOPIC),
            clean(&o["sourceQuote"], LIMIT_QUOTE),
            clean(&o["anchorId"], 64),
        ) else {
            continue;
        };
        if !known.contains(anchor.as_str()) || !source.contains(&squash(&quote)) {
            continue;
        }
        if let Some(f) = checks::check_claim(&claim)
            .or_else(|| checks::uses_name(&claim, &names).map(Failure::ProperName))
        {
            refused.push(Refusal { claim: claim.clone(), kind: "concept", stage: "code", reason: f.describe() });
            continue;
        }
        if !seen.insert(squash(&claim)) {
            continue;
        }
        let importance = o["importance"].as_i64().filter(|i| (1..=3).contains(i)).unwrap_or(2);
        let context = clean(&o["context"], LIMIT_CLAIM).filter(|c| checks::usable_context(c));
        let why = clean(&o["why"], LIMIT_CLAIM).filter(|w| usable_reason(w, &claim));
        // A topic that gives the claim away is no hint; the start of the claim is.
        let topic = if checks::gives_away(&topic, &claim) || checks::book_reference(&topic).is_some() {
            opening(&claim)
        } else {
            topic
        };
        let mut w = Written {
            anchor_id: anchor,
            claim,
            context,
            topic,
            source_quote: quote,
            importance,
            question: None,
            false_statement: None,
            why,
            suspended: None,
        };
        keep_exercises(&mut w, o["falseStatement"].as_str(), o["question"].as_str(), &names, refused);
        out.push(w);
    }
    out
}

/// A reason worth showing with its idea: names nobody, does not point at
/// the book, and says something the idea does not already say.
pub(crate) fn usable_reason(reason: &str, claim: &str) -> bool {
    checks::usable_context(reason) && checks::overlap(reason, claim) <= 0.8
}

/// The first words of a claim, whole, as a hint: never cut mid-word.
pub(crate) fn opening(claim: &str) -> String {
    const WORDS: usize = 5;
    let words: Vec<&str> = claim.split_whitespace().collect();
    if words.len() <= WORDS {
        return claim.trim_end_matches(['.', ',', ';', ':']).to_string();
    }
    let head = words[..WORDS].join(" ");
    format!("{}…", head.trim_end_matches(['.', ',', ';', ':']))
}

fn keep_exercises(
    w: &mut Written,
    falsehood: Option<&str>,
    question: Option<&str>,
    names: &HashSet<String>,
    refused: &mut Vec<Refusal>,
) {
    let mut check = |kind: &'static str, text: Option<&str>, f: &dyn Fn(&str) -> Option<Failure>| -> Option<String> {
        let t = clean(&json!(text?), 400)?;
        match f(&t).or_else(|| checks::uses_name(&t, names).map(Failure::ProperName)) {
            None => Some(t),
            Some(fail) => {
                refused.push(Refusal { claim: w.claim.clone(), kind, stage: "code", reason: fail.describe() });
                None
            }
        }
    };
    let claim = w.claim.clone();
    if w.false_statement.is_none() {
        w.false_statement = check("tf", falsehood, &|s| checks::check_false_statement(s, &claim));
    }
    if w.question.is_none() {
        w.question = check("recall", question, &|s| checks::check_question(s, &claim));
    }
}

pub fn judge_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["verdicts"],
        "properties": {
            "verdicts": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["n", "claimIsGeneral", "falseOk", "reason"],
                    "properties": {
                        "n": { "type": "integer", "minimum": 1 },
                        "claimIsGeneral": { "type": "boolean" },
                        "falseOk": { "type": "boolean" },
                        "reason": { "type": "string", "maxLength": 300 }
                    }
                }
            }
        }
    })
}

/// The second filter: two yes/no questions per concept, all at once.
pub fn judge_prompt(items: &[Written]) -> String {
    let blocks: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, w)| {
            format!(
                "{n}.\nIdea: {claim}\nFalse statement: {f}",
                n = i + 1,
                claim = w.claim,
                f = w.false_statement.as_deref().unwrap_or("(none)"),
            )
        })
        .collect();
    format!(
        r#"{items}

Each numbered item above is an idea a reader is learning from a book, with the exercise that will test it: a false statement the reader must recognise as false, shown on its own or in place of the idea. The reader answers weeks later, from memory, with the book closed.

For every item answer:
- "claimIsGeneral": is the idea a general idea that holds on its own - not an example, a story, a person's case or a number from the book dressed up as an idea?
- "falseOk": is the statement clearly false to someone who holds the idea, understandable without the book, and a different idea rather than the true one with a word changed? false if it is "(none)".
- "reason": when anything is false, one short sentence saying what is wrong, written as an instruction to whoever rewrites it. "" when both are true.

Judge strictly: a reader who gets a vague or misaimed statement turns it down, and that costs more than a concept that waits for a better one. There is no reader on the other end of this response; it is a list the app stores."#,
        items = blocks.join("\n\n"),
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Verdict {
    general: bool,
    falsehood: bool,
}

/// Applies the judge's verdicts. Returns, per item, what failed and why;
/// an item the judge skipped counts as failed.
fn apply_verdicts(raw: &Value, items: &mut [Written], refused: &mut Vec<Refusal>) -> Vec<Option<String>> {
    let mut verdicts = vec![None; items.len()];
    if let Some(list) = raw["verdicts"].as_array() {
        for v in list {
            let Some(n) = v["n"].as_u64().map(|n| n as usize) else { continue };
            if n == 0 || n > items.len() {
                continue;
            }
            verdicts[n - 1] = Some((
                Verdict {
                    general: v["claimIsGeneral"].as_bool().unwrap_or(false),
                    falsehood: v["falseOk"].as_bool().unwrap_or(false),
                },
                v["reason"].as_str().unwrap_or("").trim().to_string(),
            ));
        }
    }
    let mut needs_repair = Vec::new();
    for (w, v) in items.iter_mut().zip(verdicts) {
        let (v, reason) = v.unwrap_or((Verdict { general: true, falsehood: false }, "not judged".into()));
        let reason = if reason.is_empty() { "the judge said no".to_string() } else { reason };
        if !v.general {
            refused.push(Refusal { claim: w.claim.clone(), kind: "concept", stage: "judge", reason: reason.clone() });
            w.suspended = Some(reason);
            needs_repair.push(None);
            continue;
        }
        let mut failed = false;
        if w.false_statement.is_some() && !v.falsehood {
            refused.push(Refusal { claim: w.claim.clone(), kind: "tf", stage: "judge", reason: reason.clone() });
            w.false_statement = None;
            failed = true;
        }
        let missing = w.false_statement.is_none();
        needs_repair.push((failed || missing).then_some(reason));
    }
    needs_repair
}

pub fn exercise_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["items"],
        "properties": {
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["n", "falseStatement"],
                    "properties": {
                        "n": { "type": "integer", "minimum": 1 },
                        "falseStatement": { "type": "string", "maxLength": checks::STATEMENT_CHARS }
                    }
                }
            }
        }
    })
}

/// Writes the true/false exercise for ideas that have none, or whose last
/// one failed (`problem` says why).
pub fn exercise_prompt(items: &[(String, String, Option<String>)], language: &str, rules: &[String]) -> String {
    let blocks: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, (claim, topic, problem))| {
            let problem = problem
                .as_deref()
                .map(|p| format!("\nThe last attempt was refused: {p}"))
                .unwrap_or_default();
            format!("{n}.\nIdea: {claim}\nAbout: {topic}{problem}", n = i + 1)
        })
        .collect();
    format!(
        r#"{items}

Each numbered item above is an idea a reader is learning. Write its true/false exercise.

{closed}

{plain}

- "falseStatement": a statement that is false, shown alone to a reader who must say true or false. It is the opposite idea stated positively - a mistake someone could really believe about this subject - and never the idea with "no" added or one word changed. About the same length as the idea, so neither one stands out. At most {statement_chars} characters.
- "n": the item's number.

When an item says why its last attempt was refused, fix exactly that. No names of people, places or studies. Write in {language}. There is no reader on the other end of this response; it is a list the app stores.{rules}"#,
        items = blocks.join("\n\n"),
        closed = CLOSED_BOOK,
        plain = PLAIN,
        statement_chars = checks::STATEMENT_CHARS,
        language = in_language(language),
        rules = rules_block(rules),
    )
}

/// Fills in exercises from a writer's answer, through the first filter.
fn apply_exercises(raw: &Value, items: &mut [&mut Written], refused: &mut Vec<Refusal>) {
    let Some(list) = raw["items"].as_array() else { return };
    for o in list {
        let Some(n) = o["n"].as_u64().map(|n| n as usize) else { continue };
        if n == 0 || n > items.len() {
            continue;
        }
        keep_exercises(items[n - 1], o["falseStatement"].as_str(), None, &HashSet::new(), refused);
    }
}

pub(crate) const SYSTEM: &str = "You write study material for one reader from the books they read, and you check it. You answer only with the JSON asked for.";

fn call(claude: &Claude, prompt: String, schema: Value, max_tokens: u32) -> Result<Value, AiError> {
    claude.structured(&Structured {
        system: SYSTEM.into(),
        prompt,
        schema,
        effort: "medium".into(),
        max_tokens,
    })
}

/// Judges `items`, then repairs once what failed and judges the repairs.
fn judge_and_repair(claude: &Claude, items: &mut [Written], language: &str, rules: &[String], refused: &mut Vec<Refusal>) -> Result<(), AiError> {
    if items.is_empty() {
        return Ok(());
    }
    let verdicts = call(claude, judge_prompt(items), judge_schema(), 8_000)?;
    let repairs = apply_verdicts(&verdicts, items, refused);
    let to_fix: Vec<usize> = repairs.iter().enumerate().filter(|(_, r)| r.is_some()).map(|(i, _)| i).collect();
    if to_fix.is_empty() {
        return Ok(());
    }
    let asks: Vec<(String, String, Option<String>)> = to_fix
        .iter()
        .map(|&i| (items[i].claim.clone(), items[i].topic.clone(), repairs[i].clone()))
        .collect();
    let raw = call(claude, exercise_prompt(&asks, language, rules), exercise_schema(), 8_000)?;
    // Only what the repair just wrote goes to the second judge.
    let before: Vec<Option<String>> = to_fix.iter().map(|&i| items[i].false_statement.clone()).collect();
    {
        let mut refs: Vec<&mut Written> = Vec::new();
        for (i, w) in items.iter_mut().enumerate() {
            if to_fix.contains(&i) {
                refs.push(w);
            }
        }
        apply_exercises(&raw, &mut refs, refused);
    }
    let mut fresh: Vec<Written> = to_fix
        .iter()
        .zip(&before)
        .map(|(&i, f)| {
            let mut w = items[i].clone();
            if w.false_statement == *f {
                w.false_statement = None;
            }
            w
        })
        .collect();
    if fresh.iter().all(|w| w.false_statement.is_none()) {
        return Ok(());
    }
    let verdicts = call(claude, judge_prompt(&fresh), judge_schema(), 8_000)?;
    let _ = apply_verdicts(&verdicts, &mut fresh, refused);
    for (&i, (w, f)) in to_fix.iter().zip(fresh.into_iter().zip(before)) {
        // A concept the judge already passed once is not suspended by the repair's judge.
        items[i].false_statement = w.false_statement.or(f);
    }
    Ok(())
}

/// Writes and judges the concepts of one stretch.
pub fn write_unit(claude: &Claude, unit: &UnitText, rules: &[String]) -> Result<(Vec<Written>, Vec<Refusal>), AiError> {
    let mut refused = Vec::new();
    let words = unit.words();
    if words < MIN_UNIT_WORDS {
        return Ok((Vec::new(), refused));
    }
    let budget = budget(words);
    let raw = call(claude, concept_prompt(unit, budget, rules), concept_schema(), 16_000)?;
    let mut items = validate_concepts(&raw, unit, budget, &mut refused);
    judge_and_repair(claude, &mut items, &unit.language, rules, &mut refused)?;
    Ok((items, refused))
}

/// An idea that came due with no exercises (v1's, or one whose exercises were
/// turned down): writes them, and judges the idea itself if it never was.
#[derive(Debug, Clone)]
pub struct DueIdea {
    pub claim: String,
    pub topic: String,
    pub problem: Option<String>,
}

pub fn write_exercises(claude: &Claude, ideas: &[DueIdea], language: &str, rules: &[String]) -> Result<(Vec<Written>, Vec<Refusal>), AiError> {
    let mut refused = Vec::new();
    if ideas.is_empty() {
        return Ok((Vec::new(), refused));
    }
    let mut items: Vec<Written> = ideas
        .iter()
        .map(|d| Written {
            anchor_id: String::new(),
            claim: d.claim.clone(),
            context: None,
            topic: d.topic.clone(),
            source_quote: String::new(),
            importance: 2,
            question: None,
            false_statement: None,
            why: None,
            suspended: None,
        })
        .collect();
    let asks: Vec<(String, String, Option<String>)> =
        ideas.iter().map(|d| (d.claim.clone(), d.topic.clone(), d.problem.clone())).collect();
    let raw = call(claude, exercise_prompt(&asks, language, rules), exercise_schema(), 8_000)?;
    {
        let mut refs: Vec<&mut Written> = items.iter_mut().collect();
        apply_exercises(&raw, &mut refs, &mut refused);
    }
    judge_and_repair(claude, &mut items, language, rules, &mut refused)?;
    Ok((items, refused))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit() -> UnitText {
        UnitText {
            book_title: "Libro".into(),
            language: "es".into(),
            section_title: "Uno".into(),
            blocks: vec![
                ("b0001".into(), "Criticar a alguien lo pone a la defensiva y le hace justificarse.".into()),
                ("b0002".into(), "Charles Schwab vio a unos obreros fumando bajo un cartel.".into()),
            ],
        }
    }

    fn concept(claim: &str, anchor: &str, quote: &str, q: &str, f: &str) -> Value {
        json!({"claim": claim, "context": "", "topic": "la crítica", "sourceQuote": quote, "anchorId": anchor,
               "importance": 3, "question": q, "falseStatement": f})
    }

    #[test]
    fn the_first_filter_keeps_placeable_ideas_and_drops_bad_exercises_alone() {
        let raw = json!({"concepts": [
            concept("Criticar a alguien lo pone a la defensiva.", "b0001", "Criticar a alguien lo pone a la defensiva",
                    "¿Qué provoca criticar a alguien?", "Señalar errores en público motiva a cambiar."),
            concept("Criticar a alguien lo pone a la defensiva.", "b0001", "Criticar a alguien", "¿Otra?", "Otra cosa distinta."),
            concept("Inventado.", "b0009", "Criticar", "¿x?", "y"),
            concept("La paciencia ayuda.", "b0001", "esto no está en el texto", "¿x?", "y"),
            concept("Schwab evitó reñir a los obreros.", "b0002", "Charles Schwab vio", "¿x?", "y"),
            concept("Hablar con calma reduce la defensa.", "b0001", "le hace justificarse",
                    "¿Cuándo no conviene criticar?", "Hablar con calma no reduce la defensa.")
        ]});
        let mut refused = Vec::new();
        let kept = validate_concepts(&raw, &unit(), 10, &mut refused);
        let claims: Vec<&str> = kept.iter().map(|w| w.claim.as_str()).collect();
        assert_eq!(claims, vec!["Criticar a alguien lo pone a la defensiva.", "Hablar con calma reduce la defensa."]);
        assert!(kept[0].false_statement.is_some());
        assert_eq!(kept[0].question.as_deref(), Some("¿Qué provoca criticar a alguien?"), "the card's front is kept");
        assert_eq!(kept[1].false_statement, None);
        let kinds: Vec<(&str, &str)> = refused.iter().map(|r| (r.kind, r.stage)).collect();
        assert_eq!(
            kinds,
            vec![("concept", "code"), ("tf", "code"), ("recall", "code")],
            "Schwab named at a sentence start; mirrored; a negative question"
        );
        assert_eq!(kept[1].question, None);
    }

    #[test]
    fn the_judge_suspends_examples_and_strips_what_it_turns_down() {
        let mut items = vec![
            Written {
                anchor_id: "b1".into(),
                claim: "A".into(),
                context: None,
                topic: "t".into(),
                source_quote: "q".into(),
                importance: 2,
                question: Some("¿A?".into()),
                false_statement: Some("no A".into()),
                why: None,
                suspended: None,
            };
            3
        ];
        let raw = json!({"verdicts": [
            {"n": 1, "claimIsGeneral": true, "questionOk": true, "falseOk": true, "reason": ""},
            {"n": 2, "claimIsGeneral": false, "questionOk": true, "falseOk": true, "reason": "es un ejemplo"},
            {"n": 3, "claimIsGeneral": true, "questionOk": true, "falseOk": false, "reason": "vaga"}
        ]});
        let mut refused = Vec::new();
        let repairs = apply_verdicts(&raw, &mut items, &mut refused);
        assert_eq!(repairs, vec![None, None, Some("vaga".into())]);
        assert_eq!(items[1].suspended.as_deref(), Some("es un ejemplo"));
        assert!(items[2].false_statement.is_none(), "the statement it turned down is gone");
        assert_eq!(refused.len(), 2);
    }

    #[test]
    fn budgets_follow_length() {
        assert_eq!(budget(300), 1);
        assert_eq!(budget(1_200), 3);
        assert_eq!(budget(100_000), MAX_CONCEPTS);
    }

    #[test]
    fn the_prompt_tags_blocks_and_carries_rules() {
        let p = concept_prompt(&unit(), 3, &["No menciones a personas.".into()]);
        assert!(p.contains("<b0001>Criticar a alguien"));
        assert!(p.contains("Write at most 3 concepts"));
        assert!(p.contains("- No menciones a personas."));
        assert!(p.contains("in Spanish, the language of the text"));
        assert!(p.contains("Plain language") && !p.contains("in its own words"), "plain words, not the book's");
        assert!(p.contains("\"question\"") && p.contains("\"why\""));
        assert!(exercise_prompt(&[("A".into(), "t".into(), None)], "es", &[]).contains("Plain language"));
    }

    #[test]
    fn a_reason_must_add_to_the_idea_and_name_nobody() {
        let claim = "Criticar a alguien lo pone a la defensiva.";
        assert!(usable_reason("Quien se siente atacado protege su orgullo antes que escuchar.", claim));
        assert!(!usable_reason("Criticar a alguien lo pone siempre a la defensiva.", claim), "repeats the idea");
        assert!(!usable_reason("Como vio Carnegie en sus clases, nadie escucha al que ataca.", claim), "a name");
    }

    #[test]
    fn a_topic_that_gives_the_idea_away_becomes_its_first_whole_words() {
        assert_eq!(opening("Una necesidad primaria de amor debe cubrirse primero."), "Una necesidad primaria de amor…");
        assert_eq!(opening("Dormir poco cansa."), "Dormir poco cansa");
    }
}
