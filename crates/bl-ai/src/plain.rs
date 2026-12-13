//! Rewriting ideas already stored in plain language (2026-12-10): the
//! level the reader picked for new material ([`crate::study`]'s `PLAIN`),
//! applied to what was written before it. Same meaning, plainer words; the
//! book's quote is never touched. What fails the code's checks keeps its
//! old text.

use bl_core::checks;
use serde_json::{Value, json};

use crate::study::{CLOSED_BOOK, LIMIT_CLAIM, LIMIT_TOPIC, PLAIN, SYSTEM, clean, in_language, opening};
use crate::{AiError, Claude, Structured};

/// An idea's texts, as stored and as rewritten.
#[derive(Debug, Clone, PartialEq)]
pub struct Texts {
    pub claim: String,
    pub topic: String,
    pub context: Option<String>,
    pub false_statement: Option<String>,
    pub question: Option<String>,
}

pub fn schema() -> Value {
    let s = |max: usize| json!({ "type": "string", "maxLength": max });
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
                    "required": ["n", "claim", "topic", "context", "falseStatement", "question"],
                    "properties": {
                        "n": { "type": "integer", "minimum": 1 },
                        "claim": s(LIMIT_CLAIM),
                        "topic": s(LIMIT_TOPIC),
                        "context": s(LIMIT_CLAIM),
                        "falseStatement": s(checks::STATEMENT_CHARS),
                        "question": s(checks::QUESTION_CHARS)
                    }
                }
            }
        }
    })
}

pub fn prompt(items: &[Texts], language: &str) -> String {
    let blocks: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mut b = format!("{}.\nIdea: {}\nAbout: {}", i + 1, t.claim, t.topic);
            if let Some(c) = &t.context {
                b.push_str(&format!("\nExample: {c}"));
            }
            if let Some(f) = &t.false_statement {
                b.push_str(&format!("\nFalse statement: {f}"));
            }
            if let Some(q) = &t.question {
                b.push_str(&format!("\nQuestion: {q}"));
            }
            b
        })
        .collect();
    format!(
        r#"{items}

Each numbered item above is an idea a reader is learning from a book, with what is shown with it. The reader finds them hard to follow: rewrite every one in plain language, keeping exactly what it says.

{plain}

Keep the meaning exactly: the same idea, the same scope, the same certainty. Add nothing - no new example, no advice the item does not give - and drop nothing that matters.

{closed}

For each item:
- "n": its number.
- "claim": the idea, as one sentence stated positively and true on its own.
- "topic": two to five everyday words naming what the idea is about, without giving it away.
- "context": the item's example in one short plain sentence without names, or "" if it has none.
- "falseStatement": the item's false statement in plain words, still clearly false and a mistake someone could believe, about the same length as the claim; "" if it has none.
- "question": a short question whose answer is the claim, on the front of a card the reader turns over: the item's question in plain words, or a new one if it has none. It asks about the idea, never about the book, and cannot be answered with yes or no.

Write in {language}. There is no reader on the other end of this response; it is a list the app stores."#,
        items = blocks.join("\n\n"),
        plain = PLAIN,
        closed = CLOSED_BOOK,
        language = in_language(language),
    )
}

/// Applies one answer: per item, the rewritten texts that passed, or None
/// when its claim did not (the item keeps its old text). A rewritten false
/// statement or question that fails alone is left out; the old one stays.
pub fn apply(raw: &Value, items: &[Texts]) -> Vec<Option<Texts>> {
    let mut out = vec![None; items.len()];
    let Some(list) = raw["items"].as_array() else { return out };
    for o in list {
        let Some(n) = o["n"].as_u64().map(|n| n as usize).filter(|n| (1..=items.len()).contains(n)) else { continue };
        let old = &items[n - 1];
        let Some(claim) = clean(&o["claim"], LIMIT_CLAIM) else { continue };
        // A name the old idea had may stay; a new one may not.
        if checks::book_reference(&claim).is_some() || checks::proper_name(&claim, &old.claim).is_some() {
            continue;
        }
        // A topic that fails: the old one if it still holds, else the
        // idea's first words.
        let fair = |t: &String| !checks::gives_away(t, &claim) && checks::book_reference(t).is_none() && checks::proper_name(t, "").is_none();
        let topic = clean(&o["topic"], LIMIT_TOPIC)
            .filter(fair)
            .or_else(|| Some(old.topic.clone()).filter(fair))
            .unwrap_or_else(|| opening(&claim));
        let context = old
            .context
            .as_ref()
            .and_then(|_| clean(&o["context"], LIMIT_CLAIM))
            .filter(|c| checks::usable_context(c))
            .or_else(|| old.context.clone());
        let false_statement = old.false_statement.as_ref().and_then(|_| {
            clean(&o["falseStatement"], checks::STATEMENT_CHARS).filter(|f| checks::check_false_statement(f, &claim).is_none())
        });
        let question = clean(&o["question"], checks::QUESTION_CHARS).filter(|q| checks::check_question(q, &claim).is_none());
        out[n - 1] = Some(Texts { claim, topic, context, false_statement, question });
    }
    out
}

pub fn rewrite(claude: &Claude, items: &[Texts], language: &str) -> Result<Vec<Option<Texts>>, AiError> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let raw = claude.structured(&Structured {
        system: SYSTEM.into(),
        prompt: prompt(items, language),
        schema: schema(),
        effort: "medium".into(),
        max_tokens: 16_000,
    })?;
    Ok(apply(&raw, items))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn old(claim: &str, f: Option<&str>) -> Texts {
        Texts {
            claim: claim.into(),
            topic: "el interés".into(),
            context: None,
            false_statement: f.map(String::from),
            question: None,
        }
    }

    #[test]
    fn what_fails_keeps_its_old_text_and_nothing_new_is_invented() {
        let items = [
            old("A cada persona le interesa fundamentalmente lo que ella misma desea.", Some("La gente se interesa sobre todo por lo que desean los demás.")),
            old("El interés sincero gana amigos.", None),
            old("Criticar provoca resentimiento.", None),
        ];
        let raw = json!({"items": [
            {"n": 1, "claim": "A cada persona le importa sobre todo lo que ella quiere.", "topic": "Lo que le importa a cada uno",
             "context": "Un ejemplo inventado.", "falseStatement": "A la gente le importa sobre todo lo que quieren los demás.",
             "question": "¿Qué le importa de verdad a cada persona?"},
            {"n": 2, "claim": "Según el capítulo, interesarte por otros te da amigos.", "topic": "x", "context": "",
             "falseStatement": "", "question": "¿Qué da amigos?"},
            {"n": 3, "claim": "Criticar a alguien le hace guardar rencor.", "topic": "Criticar a alguien le hace guardar rencor siempre",
             "context": "", "falseStatement": "Criticar no produce rencor alguno.", "question": "¿Criticar sirve?"},
        ]});
        let got = apply(&raw, &items);
        let one = got[0].as_ref().unwrap();
        assert_eq!(one.claim, "A cada persona le importa sobre todo lo que ella quiere.");
        assert_eq!(one.context, None, "no example where there was none");
        assert!(one.false_statement.is_some());
        assert_eq!(one.question.as_deref(), Some("¿Qué le importa de verdad a cada persona?"));
        assert_eq!(got[1], None, "a book reference keeps the old idea");
        let three = got[2].as_ref().unwrap();
        assert_eq!(three.topic, "el interés", "a topic that gives it away: the old one stays");
        assert_eq!(three.false_statement, None, "none was stored, none is made up");
        assert_eq!(three.question.as_deref(), Some("¿Criticar sirve?"));
    }

    #[test]
    fn the_prompt_carries_every_field_and_the_plain_rules() {
        let mut t = old("Idea.", Some("Falsa."));
        t.context = Some("Ejemplo.".into());
        t.question = Some("¿Pregunta?".into());
        let p = prompt(&[t], "es");
        for k in ["Idea: Idea.", "Example: Ejemplo.", "False statement: Falsa.", "Question: ¿Pregunta?", "Plain language", "in Spanish"] {
            assert!(p.contains(k), "{k}");
        }
    }
}
