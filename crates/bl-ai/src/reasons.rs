//! Writing the reason for ideas stored before ideas came with one
//! (2026-12-10): why each idea holds, taken only from the book's passage it
//! came from, in plain language. An idea whose passage gives no reason gets
//! none.

use serde_json::{Value, json};

use crate::study::{CLOSED_BOOK, LIMIT_CLAIM, PLAIN, SYSTEM, clean, in_language, usable_reason};
use crate::{AiError, Claude, Structured};

/// An idea and the passage of the book around it.
#[derive(Debug, Clone)]
pub struct Item {
    pub claim: String,
    pub passage: String,
}

pub fn schema() -> Value {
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
                    "required": ["n", "why"],
                    "properties": {
                        "n": { "type": "integer", "minimum": 1 },
                        "why": { "type": "string", "maxLength": LIMIT_CLAIM }
                    }
                }
            }
        }
    })
}

pub fn prompt(items: &[Item], language: &str) -> String {
    let blocks: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, it)| format!("{}.\nIdea: {}\nPassage: {}", i + 1, it.claim, it.passage))
        .collect();
    format!(
        r#"{items}

Each numbered item above is an idea a reader is learning from a book, with the passage of the book it comes from. After answering a question about the idea, the reader sees it with the reason it holds. Write that reason.

- "why": why the idea holds, as the passage argues it - the cause, the mechanism or the evidence it gives - in one sentence. Take it only from the passage and add nothing of your own; "" if the passage gives no reason. It never repeats the idea, and it names no person, place or study.
- "n": the item's number.

{plain}

{closed}

Write in {language}. There is no reader on the other end of this response; it is a list the app stores."#,
        items = blocks.join("\n\n"),
        plain = PLAIN,
        closed = CLOSED_BOOK,
        language = in_language(language),
    )
}

/// The same, when the paragraph around an idea gave no reason: the whole
/// chapter once, and the ideas to find a reason for anywhere in it.
pub fn chapter_prompt(chapter: &str, claims: &[String], language: &str) -> String {
    let ideas: Vec<String> = claims.iter().enumerate().map(|(i, c)| format!("{}. {c}", i + 1)).collect();
    format!(
        r#"<chapter>
{chapter}
</chapter>

The text above is a chapter of a book. These ideas come from it, but the paragraph each one comes from does not say why it holds - it is a summary, a heading or a plain statement:

{ideas}

After answering a question about an idea, the reader sees it with the reason it holds. Look for that reason anywhere in the chapter: the cause, the mechanism, the argument or the evidence the chapter gives for the idea.

- "why": that reason in one sentence. Take it only from the chapter and add nothing of your own; "" if the chapter gives none. It never repeats the idea, and it names no person, place or study.
- "n": the idea's number.

{plain}

{closed}

Write in {language}. There is no reader on the other end of this response; it is a list the app stores."#,
        ideas = ideas.join("\n"),
        plain = PLAIN,
        closed = CLOSED_BOOK,
        language = in_language(language),
    )
}

pub fn write_from_chapter(claude: &Claude, chapter: &str, claims: &[String], language: &str) -> Result<Vec<Option<String>>, AiError> {
    if claims.is_empty() {
        return Ok(Vec::new());
    }
    let raw = claude.structured(&Structured {
        system: SYSTEM.into(),
        prompt: chapter_prompt(chapter, claims, language),
        schema: schema(),
        effort: "medium".into(),
        max_tokens: 12_000,
    })?;
    let items: Vec<Item> = claims.iter().map(|c| Item { claim: c.clone(), passage: String::new() }).collect();
    Ok(apply(&raw, &items))
}

/// Per item: Some(reason), Some("") when the passage gives none or the
/// reason failed the checks (so it is not asked again), None when the answer
/// skipped it.
pub fn apply(raw: &Value, items: &[Item]) -> Vec<Option<String>> {
    let mut out = vec![None; items.len()];
    for o in raw["items"].as_array().into_iter().flatten() {
        let Some(n) = o["n"].as_u64().map(|n| n as usize).filter(|n| (1..=items.len()).contains(n)) else { continue };
        let why = clean(&o["why"], LIMIT_CLAIM).filter(|w| usable_reason(w, &items[n - 1].claim));
        out[n - 1] = Some(why.unwrap_or_default());
    }
    out
}

pub fn write(claude: &Claude, items: &[Item], language: &str) -> Result<Vec<Option<String>>, AiError> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let raw = claude.structured(&Structured {
        system: SYSTEM.into(),
        prompt: prompt(items, language),
        schema: schema(),
        effort: "medium".into(),
        max_tokens: 12_000,
    })?;
    Ok(apply(&raw, items))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chapter_comes_once_and_every_idea_is_numbered() {
        let p = chapter_prompt("Texto del capítulo.", &["Idea uno.".into(), "Idea dos.".into()], "es");
        assert!(p.starts_with("<chapter>\nTexto del capítulo."));
        assert!(p.contains("1. Idea uno.\n2. Idea dos."));
        assert!(p.contains("Plain language") && p.contains("in Spanish"));
    }

    #[test]
    fn a_reason_that_repeats_or_names_is_stored_empty_and_a_skipped_one_is_none() {
        let it = |c: &str| Item { claim: c.into(), passage: "texto".into() };
        let items = [it("Criticar pone a la defensiva."), it("El sueño ordena recuerdos."), it("Premiar enseña."), it("Otra.")];
        let raw = json!({"items": [
            {"n": 1, "why": "Quien se siente atacado protege su orgullo antes que escuchar."},
            {"n": 2, "why": "El sueño ordena los recuerdos."},
            {"n": 3, "why": "Como mostró Skinner con palomas, el premio fija la conducta."},
        ]});
        let got = apply(&raw, &items);
        assert_eq!(got[0].as_deref(), Some("Quien se siente atacado protege su orgullo antes que escuchar."));
        assert_eq!(got[1].as_deref(), Some(""), "repeats the idea");
        assert_eq!(got[2].as_deref(), Some(""), "names someone");
        assert_eq!(got[3], None);
    }
}
