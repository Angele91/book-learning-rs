//! Marking a written answer against the idea (v1's `study/open-marking.ts`),
//! never against an example: the claim is the only thing it is held to.
//! The model proposes a grade; the reader can move it.

use bl_core::srs::Grade;
use serde_json::{Value, json};

use crate::{AiError, Claude, Structured};

const POINT_CHARS: usize = 300;
pub const MAX_RESPONSE_CHARS: usize = 4_000;
const CAPS: (usize, usize, usize) = (6, 6, 4);

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Marking {
    pub covered: Vec<String>,
    pub missing: Vec<String>,
    pub wrong: Vec<String>,
}

impl Marking {
    pub fn to_json(&self) -> String {
        json!({"covered": self.covered, "missing": self.missing, "wrong": self.wrong}).to_string()
    }
}

pub fn schema() -> Value {
    let points = |max: usize| {
        json!({"type": "array", "maxItems": max, "items": {"type": "string", "minLength": 1, "maxLength": POINT_CHARS}})
    };
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["covered", "missing", "wrong", "grade"],
        "properties": {
            "covered": points(CAPS.0),
            "missing": points(CAPS.1),
            "wrong": points(CAPS.2),
            "grade": {"type": "string", "enum": ["again", "hard", "good", "easy"]}
        }
    })
}

pub fn prompt(claim: &str, question: &str, response: &str, reader_language: &str) -> String {
    let language = crate::outline::language_name(reader_language);
    let language = if language.is_empty() { "Spanish".to_string() } else { language };
    format!(
        r#"The idea being learned:
"""
{claim}
"""

The reader was asked:
"""
{question}
"""

The full answer is that idea, in any words.

They wrote:
"""
{response}
"""

Mark it. Return four things.

- "covered": the points of the idea their answer does contain. Paraphrase counts; only the content matters.
- "missing": the points of the idea it does not.
- "wrong": anything they assert that the idea does not support.
- "grade": one of "again", "hard", "good", "easy". "again" if the idea is not there at all, "hard" if it is there but thin or muddled, "good" if they have it, "easy" if they have it and could clearly use it.

Rules:
- Do not praise, encourage, reassure, or comment on the effort. There is no reader on the other end of this response; it is a list the app renders.
- Spelling, grammar and note-form fragments are not errors. Mark content only.
- A vaguer phrasing is still the idea. Mark it down for being vague; do not mark it wrong.
- They answer from memory, weeks later, with the book closed. A name, a number, an example, an anecdote or a coined term that only the book holds is never "missing" and never lowers the grade: only an idea can be missing.
- An answer in the book's own words is not better than one in the reader's.
- Write "covered", "missing" and "wrong" in {language}, in the reader's own terms. Empty lists are valid."#
    )
}

fn list(v: &Value, cap: usize) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|s| !s.is_empty() && s.chars().count() <= POINT_CHARS)
                .take(cap)
                .collect()
        })
        .unwrap_or_default()
}

/// The marking and the grade; a missing grade is read from the lists.
pub fn validate(raw: &Value) -> (Marking, Grade) {
    let marking = Marking {
        covered: list(&raw["covered"], CAPS.0),
        missing: list(&raw["missing"], CAPS.1),
        wrong: list(&raw["wrong"], CAPS.2),
    };
    let grade = raw["grade"].as_str().and_then(Grade::parse).unwrap_or(
        if !marking.covered.is_empty() && marking.missing.is_empty() { Grade::Good } else { Grade::Hard },
    );
    (marking, grade)
}

pub fn mark(claude: &Claude, claim: &str, question: &str, response: &str) -> Result<(Marking, Grade), AiError> {
    let response: String = response.chars().take(MAX_RESPONSE_CHARS).collect();
    let raw = claude.structured(&Structured {
        system: "You mark a reader's answer against the idea they are learning. You answer only with the JSON asked for.".into(),
        prompt: prompt(claim, question, &response, "es"),
        schema: schema(),
        effort: "low".into(),
        max_tokens: 2_000,
    })?;
    Ok(validate(&raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marking_is_capped_cleaned_and_graded() {
        let raw = json!({"covered": ["a", "  b  c ", "", "x".repeat(301)], "missing": [], "wrong": ["w"], "grade": "good"});
        let (m, g) = validate(&raw);
        assert_eq!(m.covered, vec!["a", "b c"]);
        assert_eq!(m.wrong, vec!["w"]);
        assert_eq!(g, Grade::Good);
        let (_, g) = validate(&json!({"covered": ["a"], "missing": ["b"], "wrong": []}));
        assert_eq!(g, Grade::Hard, "no grade: something missing reads as hard");
    }

    #[test]
    fn the_prompt_marks_against_the_claim() {
        let p = prompt("Dormir consolida la memoria.", "¿Qué hace el sueño con lo aprendido?", "lo fija", "es");
        assert!(p.starts_with("The idea being learned:\n\"\"\"\nDormir consolida la memoria."));
        assert!(p.contains("in Spanish"));
    }
}
