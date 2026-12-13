//! The summary at the end of a reading session (2026-12-11): what the voice
//! read in this sitting, in a few plain points, shown before the session's
//! exercises. One call; nothing is stored.

use bl_core::checks;
use serde_json::{Value, json};

use crate::study::{PLAIN, SYSTEM, clean, in_language};
use crate::{AiError, Claude, Structured};

/// The most text sent: about an hour and a half of listening.
pub const MAX_CHARS: usize = 150_000;
const LIMIT_POINT: usize = 300;

/// How many points the text earns: one per ~1,500 words, three to six.
pub fn points_for(words: usize) -> usize {
    (2 + words / 1_500).clamp(3, 6)
}

pub fn schema(max: usize) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["points"],
        "properties": {
            "points": {
                "type": "array",
                "minItems": 1,
                "maxItems": max,
                "items": { "type": "string", "maxLength": LIMIT_POINT }
            }
        }
    })
}

pub fn prompt(text: &str, language: &str, max: usize) -> String {
    format!(
        r#"{text}

Above is what a reader has just listened to from a book, in one sitting. Before they practise it, write the summary they read in under a minute: at most {max} points, the main ideas in the order the text gives them.

{plain}

- Each point states one idea directly: what the text claims or advises, never that it "talks about" or "explains" something.
- No point mentions the book, the author, the chapter or this text.
- Leave out examples, stories and people's names unless the idea is about them.

Write in {language}. There is no reader on the other end of this response; it is a list the app shows."#,
        plain = PLAIN,
        language = in_language(language),
    )
}

/// The points that pass, at most `max`: cleaned, and none that points at
/// the book.
pub fn validate(raw: &Value, max: usize) -> Vec<String> {
    let Some(list) = raw["points"].as_array() else { return Vec::new() };
    list.iter()
        .filter_map(|p| clean(p, LIMIT_POINT))
        .filter(|p| checks::book_reference(p).is_none())
        .take(max)
        .collect()
}

/// `text` cut to [`MAX_CHARS`], on a character boundary.
pub fn capped(text: &str) -> &str {
    match text.char_indices().nth(MAX_CHARS) {
        Some((i, _)) => &text[..i],
        None => text,
    }
}

/// Summarizes `text` (what was heard) in `language`. No text, no call.
pub fn write(claude: &Claude, text: &str, language: &str) -> Result<Vec<String>, AiError> {
    let text = capped(text.trim());
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let max = points_for(text.split_whitespace().count());
    let raw = claude.structured(&Structured {
        system: SYSTEM.into(),
        prompt: prompt(text, language, max),
        schema: schema(max),
        effort: "low".into(),
        max_tokens: 4_000,
    })?;
    Ok(validate(&raw, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longer_listening_earns_more_points_within_three_and_six() {
        assert_eq!(points_for(0), 3);
        assert_eq!(points_for(1_499), 3);
        assert_eq!(points_for(3_000), 4);
        assert_eq!(points_for(6_000), 6);
        assert_eq!(points_for(100_000), 6);
    }

    #[test]
    fn only_clean_points_that_never_point_at_the_book_are_kept_up_to_the_cap() {
        let raw = json!({ "points": [
            "  Mostrarte débil a propósito  desarma al otro. ",
            "",
            "El autor sostiene que la lástima se vuelve amor.",
            "x".repeat(LIMIT_POINT + 1),
            "Confesar un defecto te hace parecer sincero.",
            "La timidez halaga al otro."
        ]});
        assert_eq!(
            validate(&raw, 2),
            ["Mostrarte débil a propósito desarma al otro.", "Confesar un defecto te hace parecer sincero."]
        );
        assert!(validate(&json!({}), 3).is_empty());
    }

    #[test]
    fn the_prompt_carries_the_text_the_cap_and_the_language() {
        let p = prompt("Texto escuchado.", "es", 4);
        assert!(p.starts_with("Texto escuchado."));
        assert!(p.contains("at most 4 points"));
        assert!(p.contains("Spanish"));
        assert_eq!(schema(4)["properties"]["points"]["maxItems"], 4);
    }

    #[test]
    fn the_text_is_cut_on_a_character_boundary() {
        let long = "ñ".repeat(MAX_CHARS + 10);
        assert_eq!(capped(&long).chars().count(), MAX_CHARS);
        assert_eq!(capped("corto"), "corto");
    }

    #[test]
    fn nothing_heard_makes_no_call() {
        // No key and no `claude` on PATH would fail; an empty text never gets there.
        let claude = Claude::new("m".into(), None);
        assert_eq!(write(&claude, "   ", "es").unwrap(), Vec::<String>::new());
    }
}
