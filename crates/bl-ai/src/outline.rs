//! The generated index (v1's `main/outline/outline.ts` and the outline job):
//! the model reads the candidate points of a book and names the ones that
//! start a section. It never writes prose and never invents a place: it
//! answers with a spine index and an anchor it was shown, and anything that
//! names no candidate is dropped here.
//!
//! Batches of 40 candidates, in order; each batch is shown the last six
//! entries written so far, so numbering and depth carry across the seams.

use std::collections::HashSet;

use bl_epub::outline::Probe;
use serde_json::{Value, json};

use crate::{AiError, Claude, Structured};

pub const PROMPT_VERSION: i64 = 2;
pub const BATCH: usize = 40;
pub const TAIL: usize = 6;
pub const MAX_LABEL_CHARS: usize = 120;
pub const MAX_DEPTH: i64 = 2;
pub const MIN_ENTRIES: usize = 2;
pub const MIN_CHAPTER_WORDS: usize = 250;
pub const MIN_NUMBERED_TITLES: usize = 3;

/// One entry of a stored index.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlineRow {
    pub chapter_index: usize,
    pub anchor_id: String,
    pub label: String,
    pub depth: i64,
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["entries"],
        "properties": {
            "entries": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["spineIndex", "anchorId", "label", "depth", "kind"],
                    "properties": {
                        "spineIndex": { "type": "integer", "minimum": 0 },
                        "anchorId": { "type": "string", "minLength": 1, "maxLength": 64 },
                        "label": { "type": "string", "minLength": 1, "maxLength": MAX_LABEL_CHARS },
                        "depth": { "type": "integer", "enum": [0, 1, 2] },
                        "kind": { "type": "string", "enum": ["front", "body", "back"] }
                    }
                }
            }
        }
    })
}

/// The language a tag names, in English, for the prompt.
pub fn language_name(tag: &str) -> String {
    let lower = tag.trim().to_lowercase();
    let primary = lower.split(['-', '_']).next().unwrap_or("");
    match primary {
        "" => String::new(),
        "es" | "spa" => "Spanish".into(),
        "en" | "eng" => "English".into(),
        "fr" => "French".into(),
        "de" => "German".into(),
        "it" => "Italian".into(),
        "pt" => "Portuguese".into(),
        other => other.into(),
    }
}

fn probe_block(p: &Probe) -> String {
    let mut lines = vec![format!("<s{} a={} words={}>", p.spine_index, p.anchor_id, p.words)];
    let heading = p.heading.trim();
    if !heading.is_empty() {
        let level = if p.level > 0 { p.level.to_string() } else { "?".into() };
        lines.push(format!("H{level}: {heading}"));
    }
    let opening = p.opening.trim();
    if !opening.is_empty() {
        lines.push(format!("\"\"\"\n{opening}\n\"\"\""));
    }
    lines.join("\n")
}

/// v1's `buildOutlinePrompt`, word for word.
pub fn prompt(title: &str, language: &str, probes: &[Probe], preceding: &[OutlineRow]) -> String {
    let book = if title.is_empty() { String::new() } else { format!("Book: {title}\n\n") };
    let blocks: Vec<String> = probes.iter().map(probe_block).collect();
    let language = language_name(language);
    let in_language = if language.is_empty() {
        String::new()
    } else {
        format!("\n- Write every label in {language}, the language of the book. Never translate: the reader is learning this book in its own words.")
    };
    let any_headings = probes.iter().any(|p| !p.heading.is_empty() && p.words >= MIN_CHAPTER_WORDS);
    let breakpoints = if any_headings {
        "A block with no \"H\" line is a guess at where a section might start, offered because the file was long and carried no headings of its own. Name such a point only if the prose there really does begin something."
    } else {
        "None of these points carries an \"H\" line, because this book has no headings in its markup at all. The points are evenly spaced cuts the app made through the text, and deciding which of them a section actually begins at is the whole of this job. A book of this length usually has many - expect to name a good number of them, not one or two. Judge each point by its prose: a passage that opens a new subject, addresses the reader afresh, or changes what the book is talking about begins a section; a passage that continues a sentence or a thought from before does not, and is left unnamed."
    };
    let sofar = if preceding.is_empty() {
        String::new()
    } else {
        let lines: Vec<String> = preceding
            .iter()
            .map(|e| format!("{}{}", "  ".repeat(e.depth.max(0) as usize), e.label))
            .collect();
        format!(
            "The index so far ends like this, deepest entries indented. Carry on from here: keep the same kind of title at the same depth, and keep whatever numbering the book has been using.\n\n{}\n\n",
            lines.join("\n")
        )
    };
    format!(
        r#"{book}{probes}
{sofar}Each block above is one candidate point in this book, in the order it is read. The <sN a=ID words=W> line gives the file the point sits in, the anchor that jumps to it, and how many words of prose run from there to the next candidate; an "H" line, when there is one, is the heading found at that point - "H1" and "H2" give the depth the book itself marked up, and "H?" is a title the book set apart without saying how deep it is; the quoted lines are how the prose there begins.
{breakpoints}
Write the table of contents this book should have. One entry for each candidate that really starts a section, and nothing at all for the candidates that do not.
For each entry:
- "spineIndex": the number in that block's <sN> tag, copied exactly as it is written there.
- "anchorId": the id after "a=" in that same tag, copied exactly as it is written there.
- "label": what this section is called - the name its own title page would give it. Not a description of it, not a summary of it, and never the name of the file.
- "depth": how deeply this section is nested. 0 for a top-level section, 1 for a subsection of the entry above it, 2 for a subsection of that. Where the "H" lines carry numbers, they are the book's own answer and are usually right: H1s are depth 0 and the H2s under them are depth 1. Where they read "H?" the book did not say, and the titles themselves are the evidence - a numbered title, or one set in capitals where its neighbours are not, is a chapter; the titles that follow it until the next one like it are its subsections. Do not go deeper than the book does, and never open at a depth above 0.
- "kind": "front" for what stands before the book proper (preface, foreword, an introduction by another hand), "body" for the book itself, "back" for what follows it (afterword, appendix, notes, glossary, index).
Rules:
- Several candidates in one file is normal and expected. A single file can hold an entire book, so do not stop at one entry for a spine index; name every point in it that starts a section.
- Omit any candidate with no prose behind it. A cover, a copyright page, a dedication, a half title, a blank page: leave them out rather than inventing names for them.
- The headings are evidence, not the answer. A candidate whose only heading is "Chapter" or a bare number is still named by what it is about.
- Do not comment on the book or on this list. There is no reader on the other end of this response; it is an index the app stores.{in_language}"#,
        probes = blocks.join("\n\n"),
    )
}

/// Control characters become spaces, white space collapses; empty or too
/// long is no label at all.
fn clean_text(v: &Value, max: usize) -> Option<String> {
    let s: String = v
        .as_str()?
        .chars()
        .map(|c| if (c as u32) < 32 || c as u32 == 127 { ' ' } else { c })
        .collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty() && s.encode_utf16().count() <= max).then_some(s)
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// `chapter3.xhtml`, `ch03`, `part_2`: a file name, not a title.
pub fn looks_like_file_name(label: &str) -> bool {
    let lower = label.to_lowercase();
    if [".html", ".htm", ".xhtml", ".xhtm"].iter().any(|s| lower.ends_with(s)) {
        return true;
    }
    !label.is_empty()
        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && label.chars().last().is_some_and(|c| c.is_ascii_digit())
}

/// "Capítulo 3", "Chapter 12", "4. Title", "7) Title" → the number.
pub fn chapter_number(label: &str) -> Option<u32> {
    let text = label.trim();
    let lower = text.to_lowercase();
    for word in ["capítulos", "capitulos", "capítulo", "capitulo", "chapters", "chapter"] {
        if let Some(rest) = lower.strip_prefix(word) {
            if !rest.starts_with(char::is_whitespace) {
                return None;
            }
            let rest = rest.trim_start();
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let after = rest[digits.len()..].chars().next();
            if !digits.is_empty() && after.is_none_or(|c| !c.is_alphanumeric()) {
                return digits.parse().ok().filter(|n| *n >= 1);
            }
            return None;
        }
    }
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let rest = text[digits.len()..].trim_start();
    let punct: String = rest
        .chars()
        .take_while(|c| matches!(c, '.' | ')' | ':' | '–' | '—' | '-'))
        .collect();
    if punct.is_empty() {
        return None;
    }
    let after = rest[punct.len()..].trim_start().chars().next();
    if after.is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|n| (1..=99).contains(n))
}

/// The model's answer, checked against the candidates it was shown.
pub fn validate(raw: &Value, probes: &[Probe], start_depth: i64) -> Vec<OutlineRow> {
    let Some(list) = raw["entries"].as_array() else { return Vec::new() };
    let mut kept: Vec<(OutlineRow, usize)> = Vec::new();
    let mut used_point = HashSet::new();
    let mut used_label = HashSet::new();
    for item in list {
        let spine = match &item["spineIndex"] {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        };
        let (Some(spine), Some(anchor)) = (spine, item["anchorId"].as_str()) else { continue };
        let Some((at, probe)) = probes
            .iter()
            .enumerate()
            .find(|(_, p)| p.spine_index as u64 == spine && p.anchor_id == anchor)
        else {
            continue;
        };
        if used_point.contains(&(spine, anchor.to_string())) {
            continue;
        }
        let Some(label) = clean_text(&item["label"], MAX_LABEL_CHARS) else { continue };
        if looks_like_file_name(&label) || used_label.contains(&squash(&label)) {
            continue;
        }
        let kind = item["kind"].as_str().unwrap_or("body");
        if matches!(kind, "front" | "back") && probe.words < MIN_CHAPTER_WORDS {
            continue;
        }
        used_point.insert((spine, anchor.to_string()));
        used_label.insert(squash(&label));
        let depth = item["depth"].as_i64().filter(|d| (0..=MAX_DEPTH).contains(d)).unwrap_or(0);
        kept.push((
            OutlineRow {
                chapter_index: probe.spine_index,
                anchor_id: anchor.to_string(),
                label,
                depth,
            },
            at,
        ));
    }
    kept.sort_by_key(|(_, at)| *at);
    let mut rows: Vec<OutlineRow> = kept.into_iter().map(|(r, _)| r).collect();
    // Numbered titles are chapters; nothing nests deeper than one below the
    // entry before it.
    let numbered: Vec<bool> = rows.iter().map(|r| chapter_number(&r.label).is_some()).collect();
    let numbering = numbered.iter().filter(|n| **n).count() >= MIN_NUMBERED_TITLES;
    let mut ceiling = start_depth;
    for (row, is_numbered) in rows.iter_mut().zip(numbered) {
        row.depth = if numbering && is_numbered { 0 } else { row.depth.min(ceiling) };
        ceiling = row.depth + 1;
    }
    rows
}

const SYSTEM: &str = "You build the table of contents of a book from candidate points in it. You answer only with the JSON asked for.";

/// Writes the index for a whole book, batch by batch. `progress(done, total)`
/// is called after each batch.
pub fn generate(
    claude: &Claude,
    title: &str,
    language: &str,
    probes: &[Probe],
    mut progress: impl FnMut(usize, usize),
) -> Result<Vec<OutlineRow>, AiError> {
    let batches: Vec<&[Probe]> = probes.chunks(BATCH).collect();
    let mut rows: Vec<OutlineRow> = Vec::new();
    for (n, batch) in batches.iter().enumerate() {
        let preceding: Vec<OutlineRow> = rows.iter().rev().take(TAIL).rev().cloned().collect();
        let raw = claude.structured(&Structured {
            system: SYSTEM.into(),
            prompt: prompt(title, language, batch, &preceding),
            schema: schema(),
            effort: "low".into(),
            max_tokens: 16_000,
        })?;
        let start = preceding.last().map_or(0, |r| r.depth);
        rows.extend(validate(&raw, batch, start));
        progress(n + 1, batches.len());
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(spine: usize, anchor: &str, heading: &str, words: usize) -> Probe {
        Probe {
            spine_index: spine,
            anchor_id: anchor.into(),
            level: if heading.is_empty() { 0 } else { 1 },
            heading: heading.into(),
            opening: "Había una vez".into(),
            words,
        }
    }

    #[test]
    fn only_points_it_was_shown_are_kept_once_in_order() {
        let probes = vec![probe(0, "b0000", "Portada", 10), probe(1, "b0000", "Uno", 900), probe(1, "b0040", "Dos", 900)];
        let raw = json!({"entries": [
            {"spineIndex": 1, "anchorId": "b0040", "label": "Dos", "depth": 0, "kind": "body"},
            {"spineIndex": "1", "anchorId": "b0000", "label": "Uno", "depth": 0, "kind": "body"},
            {"spineIndex": 1, "anchorId": "b0000", "label": "Uno otra vez", "depth": 0, "kind": "body"},
            {"spineIndex": 7, "anchorId": "b0001", "label": "Inventado", "depth": 0, "kind": "body"},
            {"spineIndex": 0, "anchorId": "b0000", "label": "Portada", "depth": 0, "kind": "front"},
            {"spineIndex": 1, "anchorId": "b0040", "label": "chapter12.xhtml", "depth": 0, "kind": "body"}
        ]});
        let labels: Vec<String> = validate(&raw, &probes, 0).into_iter().map(|r| r.label).collect();
        assert_eq!(labels, vec!["Uno", "Dos"], "reordered; repeated point, invented point and short front matter dropped");
    }

    #[test]
    fn depth_never_jumps_and_numbered_titles_are_chapters() {
        let probes: Vec<Probe> = (0..5).map(|i| probe(0, &format!("b{i:04}"), "", 900)).collect();
        let raw = json!({"entries": [
            {"spineIndex": 0, "anchorId": "b0000", "label": "Parte", "depth": 2, "kind": "body"},
            {"spineIndex": 0, "anchorId": "b0001", "label": "1. Inicio", "depth": 1, "kind": "body"},
            {"spineIndex": 0, "anchorId": "b0002", "label": "Detalle", "depth": 2, "kind": "body"},
            {"spineIndex": 0, "anchorId": "b0003", "label": "2. Medio", "depth": 1, "kind": "body"},
            {"spineIndex": 0, "anchorId": "b0004", "label": "Capítulo 3 final", "depth": 1, "kind": "body"}
        ]});
        let depths: Vec<i64> = validate(&raw, &probes, 0).iter().map(|r| r.depth).collect();
        assert_eq!(depths, vec![0, 0, 1, 0, 0]);
    }

    #[test]
    fn chapter_numbers_and_file_names() {
        assert_eq!(chapter_number("Capítulo 4: El fin"), Some(4));
        assert_eq!(chapter_number("CHAPTER 12"), Some(12));
        assert_eq!(chapter_number("3. Los acuerdos"), Some(3));
        assert_eq!(chapter_number("1984"), None);
        assert_eq!(chapter_number("2.5 Detalle"), None);
        assert!(looks_like_file_name("ch03"));
        assert!(looks_like_file_name("Text/part.xhtml"));
        assert!(!looks_like_file_name("Capítulo 3"));
    }

    #[test]
    fn the_prompt_carries_the_points_the_tail_and_the_language() {
        let p = prompt(
            "Libro",
            "es-ES",
            &[probe(2, "b0007", "Uno", 300)],
            &[OutlineRow {
                chapter_index: 1,
                anchor_id: "b0000".into(),
                label: "Prefacio".into(),
                depth: 0,
            }],
        );
        assert!(p.starts_with("Book: Libro\n\n<s2 a=b0007 words=300>\nH1: Uno"));
        assert!(p.contains("The index so far ends like this"));
        assert!(p.contains("\nPrefacio\n"));
        assert!(p.contains("in Spanish, the language of the book"));
    }
}
