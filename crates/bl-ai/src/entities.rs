//! Entities, written by Haiku: the techniques a chapter teaches (a local
//! model cannot find them: they are phrases with a verb, not names), and a
//! short description of each entity as the book presents it.
//!
//! A technique counts only through its quotes, and a quote only if it is in
//! one paragraph of the chapter character for character: each one found is a
//! mention anchored to its paragraph.

use serde_json::{Value, json};

use crate::study::{PLAIN, SYSTEM, clean, in_language};
use crate::{AiError, Claude, Structured};

/// The model for both calls: cheap, and enough for naming and describing.
pub const MODEL: &str = "claude-haiku-5-5";
pub const MAX_TECHNIQUES: usize = 8;
const MAX_QUOTES: usize = 4;
const LIMIT_NAME: usize = 60;
const LIMIT_QUOTE: usize = 300;
const LIMIT_DESCRIPTION: usize = 280;
/// The most chapter text sent in one call.
pub const MAX_CHARS: usize = 120_000;

/// A technique and where the chapter shows it: (paragraph, byte range in
/// the paragraph's text).
#[derive(Debug, Clone, PartialEq)]
pub struct Technique {
    pub name: String,
    pub quotes: Vec<(String, std::ops::Range<usize>)>,
}

pub fn technique_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["techniques"],
        "properties": {
            "techniques": {
                "type": "array",
                "maxItems": MAX_TECHNIQUES,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["name", "quotes"],
                    "properties": {
                        "name": { "type": "string", "maxLength": LIMIT_NAME },
                        "quotes": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": MAX_QUOTES,
                            "items": { "type": "string", "maxLength": LIMIT_QUOTE }
                        }
                    }
                }
            }
        }
    })
}

pub fn technique_prompt(text: &str, language: &str) -> String {
    format!(
        r#"{text}

Above is one chapter of a book. List the techniques it teaches: concrete things a person can do, that the chapter recommends or describes as a method (for example «crear un aura de misterio», «escuchar más de lo que hablas»). Leave out ideas that are not actions, people, places and examples that are only stories.

For each technique:
- name: a short name, at most 6 words, starting with a verb, in {language}.
- quotes: one to {max_quotes} passages where the chapter states or shows it. Copy each passage exactly as it is written in the chapter, character for character, from one paragraph only, at most 30 words. Never shorten, join or fix a passage.

If the chapter teaches no technique, answer with an empty list. At most {max} techniques, the clearest first. There is no reader on the other end of this response; it is a list the app stores."#,
        language = in_language(language),
        max_quotes = MAX_QUOTES,
        max = MAX_TECHNIQUES,
    )
}

/// The techniques whose quotes are found: each quote must be in one of
/// `paragraphs` (anchor, text) as written; a technique with none is dropped.
pub fn validate_techniques(raw: &Value, paragraphs: &[(String, String)]) -> Vec<Technique> {
    let Some(list) = raw["techniques"].as_array() else { return Vec::new() };
    let mut out: Vec<Technique> = Vec::new();
    for t in list.iter().take(MAX_TECHNIQUES) {
        let Some(name) = clean(&t["name"], LIMIT_NAME) else { continue };
        if out.iter().any(|o| o.name.to_lowercase() == name.to_lowercase()) {
            continue;
        }
        let mut quotes = Vec::new();
        for q in t["quotes"].as_array().into_iter().flatten().take(MAX_QUOTES) {
            let Some(q) = q.as_str().map(str::trim).filter(|q| !q.is_empty() && q.chars().count() <= LIMIT_QUOTE) else {
                continue;
            };
            if let Some((anchor, start)) = paragraphs.iter().find_map(|(a, text)| text.find(q).map(|s| (a, s))) {
                let found = (anchor.clone(), start..start + q.len());
                if !quotes.contains(&found) {
                    quotes.push(found);
                }
            }
        }
        if !quotes.is_empty() {
            out.push(Technique { name, quotes });
        }
    }
    out
}

/// `text` cut to [`MAX_CHARS`], on a character boundary.
fn capped(text: &str) -> &str {
    match text.char_indices().nth(MAX_CHARS) {
        Some((i, _)) => &text[..i],
        None => text,
    }
}

/// The chapter's techniques, from its paragraphs (anchor, text).
pub fn write_techniques(claude: &Claude, paragraphs: &[(String, String)], language: &str) -> Result<Vec<Technique>, AiError> {
    let text: String = paragraphs.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n\n");
    let text = capped(text.trim());
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let raw = claude.structured(&Structured {
        system: SYSTEM.into(),
        prompt: technique_prompt(text, language),
        schema: technique_schema(),
        effort: "low".into(),
        max_tokens: 4_000,
    })?;
    Ok(validate_techniques(&raw, paragraphs))
}

/// One entity to describe: its key (echoed back), name, type as the reader
/// sees it, and the paragraphs that first mention it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToDescribe {
    pub key: String,
    pub name: String,
    pub kind: String,
    pub context: Vec<String>,
}

pub fn description_schema(keys: &[String]) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["descriptions"],
        "properties": {
            "descriptions": {
                "type": "array",
                "maxItems": keys.len(),
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["key", "description"],
                    "properties": {
                        "key": { "type": "string", "enum": keys },
                        "description": { "type": "string", "maxLength": LIMIT_DESCRIPTION }
                    }
                }
            }
        }
    })
}

pub fn description_prompt(items: &[ToDescribe], language: &str) -> String {
    let blocks: Vec<String> = items
        .iter()
        .map(|i| {
            let context: Vec<String> = i.context.iter().map(|c| format!("  > {c}")).collect();
            format!("[{}] {} ({})\n{}", i.key, i.name, i.kind, context.join("\n"))
        })
        .collect();
    format!(
        r#"{list}

Above are things a book names, each with its key, its type and the passages where the book first mentions it. For each one, write one sentence that tells a reader of this book who or what it is, as the book presents it: what role it plays here, not a general encyclopedia entry. If the passages do not say enough, say only what they show.

{plain}

- Start with what it is, never with its name («Cortesana francesa que…», not «Ninon de Lenclos fue…»).
- No sentence mentions the book, the author, the chapter or these passages.

Answer with the same keys. Write in {language}. There is no reader on the other end of this response; it is a list the app stores."#,
        list = blocks.join("\n\n"),
        plain = PLAIN,
        language = in_language(language),
    )
}

/// (key, description) for the keys asked for, once each.
pub fn validate_descriptions(raw: &Value, keys: &[String]) -> Vec<(String, String)> {
    let Some(list) = raw["descriptions"].as_array() else { return Vec::new() };
    let mut out: Vec<(String, String)> = Vec::new();
    for d in list {
        let (Some(key), Some(text)) = (d["key"].as_str(), clean(&d["description"], LIMIT_DESCRIPTION)) else { continue };
        if keys.iter().any(|k| k == key) && !out.iter().any(|(k, _)| k == key) {
            out.push((key.to_string(), text));
        }
    }
    out
}

/// Descriptions for `items`, in `language`. No items, no call.
pub fn write_descriptions(claude: &Claude, items: &[ToDescribe], language: &str) -> Result<Vec<(String, String)>, AiError> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let keys: Vec<String> = items.iter().map(|i| i.key.clone()).collect();
    let raw = claude.structured(&Structured {
        system: SYSTEM.into(),
        prompt: description_prompt(items, language),
        schema: description_schema(&keys),
        effort: "low".into(),
        max_tokens: 6_000,
    })?;
    Ok(validate_descriptions(&raw, &keys))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paragraphs() -> Vec<(String, String)> {
        vec![
            ("b0001".into(), "Nunca te muestres del todo. Crea un aura de misterio a tu alrededor.".into()),
            ("b0002".into(), "Escucha más de lo que hablas: la gente adora hablar de sí misma.".into()),
        ]
    }

    #[test]
    fn only_quotes_found_word_for_word_count_and_a_technique_needs_one() {
        let raw = json!({ "techniques": [
            { "name": "Crear misterio", "quotes": ["Crea un aura de misterio a tu alrededor.", "Crea un aura misteriosa"] },
            { "name": "Escuchar", "quotes": ["Escucha más de lo que hablas"] },
            { "name": "Inventado", "quotes": ["Esto no está en el capítulo."] },
            { "name": "crear misterio", "quotes": ["Nunca te muestres del todo."] }
        ]});
        let t = validate_techniques(&raw, &paragraphs());
        assert_eq!(t.len(), 2, "{t:?}");
        assert_eq!(t[0].name, "Crear misterio");
        let p = &paragraphs()[0].1;
        assert_eq!(t[0].quotes, vec![("b0001".to_string(), p.find("Crea").unwrap()..p.len())]);
        assert_eq!(t[1].quotes[0].0, "b0002");
        assert!(validate_techniques(&json!({}), &paragraphs()).is_empty());
    }

    #[test]
    fn descriptions_keep_known_keys_once() {
        let keys = vec!["person:ninon".to_string(), "place:paris".to_string()];
        let raw = json!({ "descriptions": [
            { "key": "person:ninon", "description": " Cortesana  francesa que sedujo con ingenio. " },
            { "key": "person:ninon", "description": "Otra." },
            { "key": "person:otra", "description": "No pedida." },
            { "key": "place:paris", "description": "" }
        ]});
        assert_eq!(
            validate_descriptions(&raw, &keys),
            vec![("person:ninon".to_string(), "Cortesana francesa que sedujo con ingenio.".to_string())]
        );
    }

    #[test]
    fn the_prompts_carry_the_language_and_the_keys() {
        let p = description_prompt(
            &[ToDescribe { key: "person:ninon".into(), name: "Ninon".into(), kind: "Persona".into(), context: vec!["Ninon sedujo.".into()] }],
            "es",
        );
        assert!(p.contains("[person:ninon] Ninon (Persona)"));
        assert!(p.contains("Spanish"));
        assert!(technique_prompt("texto", "es").contains("Spanish"));
    }
}
