//! The sentences the voice reads, exactly as v1 cut and cleaned them.
//!
//! v1 caches every sentence it ever synthesised, 42,680 of them, keyed on the
//! *text* (`speech/ttsCache.ts`). This app reuses that cache, so the text has to come
//! out the same, character for character:
//!
//! 1. A block's text is cut into sentences with the Unicode sentence rules
//!    (v1 used `Intl.Segmenter`; this uses ICU4X, the same UAX #29 rules), after
//!    turning raw line breaks into spaces (`epub/sentences.ts`).
//! 2. A sentence shorter than 24 non-blank characters joins the one before it;
//!    a block that opens with one pulls the next back instead.
//! 3. Each sentence is cleaned (`tts/text.ts`, `speechText`): soft hyphens and
//!    zero-width marks removed, `…` and `...` become `. `, a dash becomes `, `,
//!    white space collapses, and the ends are trimmed.
//! 4. The cache key is `sha256("fish:{model}\0{voice}\0{text}")`.

use std::ops::Range;

use icu_segmenter::{SentenceSegmenter, options::SentenceBreakInvariantOptions};
use sha2::{Digest, Sha256};

/// v1's `MIN_UNIT_CHARS`.
pub const MIN_UNIT_CHARS: usize = 24;

/// JavaScript's `\s`: what v1's regular expressions treated as white space.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// JavaScript's `String.prototype.trim`, which trims exactly `\s`.
fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// `.trim().length` in UTF-16 code units, as v1 measured stubs.
fn solid_len(s: &str) -> usize {
    js_trim(s).encode_utf16().count()
}

/// The raw sentence ranges (bytes) of `text`, tiling it exactly.
fn raw_segments(text: &str) -> Vec<Range<usize>> {
    if text.is_empty() {
        return Vec::new();
    }
    // One character for one, so the boundaries land on the real text.
    let flattened: String = text
        .chars()
        .map(|c| if matches!(c, '\r' | '\n' | '\u{2028}' | '\u{2029}') { ' ' } else { c })
        .collect();
    let mut breaks: Vec<usize> = SentenceSegmenter::new(SentenceBreakInvariantOptions::default())
        .segment_str(&flattened)
        .collect();
    breaks.extend(pre_unicode_15_1_breaks(&flattened));
    breaks.sort_unstable();
    breaks.dedup();
    breaks.windows(2).map(|w| w[0]..w[1]).collect()
}

/// The extra breaks v1's segmenter made: before a `;` that follows `?` or `!`
/// (with closing quotes or brackets and spaces between).
///
/// Unicode 15.1 added `;` to the sentence-continuing characters, so a modern
/// segmenter (ICU4X, Node's ICU 77) keeps "«¡Soy un impostor!; ¡no me…" as one
/// sentence. v1's Chromium cut it before the `;`, and that is how its cache is
/// keyed: "; ¡no me corresponde estar aquí!», se dice a sí mismo." is a file
/// there. Measured against v1's cache, 2026-12-09.
fn pre_unicode_15_1_breaks(text: &str) -> Vec<usize> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    for (k, &(_, c)) in chars.iter().enumerate() {
        if !matches!(c, '?' | '!' | '？' | '！') {
            continue;
        }
        let mut j = k + 1;
        while j < chars.len() && matches!(chars[j].1, '"' | '\'' | '”' | '’' | '»' | ')' | ']' | '}') {
            j += 1;
        }
        while j < chars.len() && chars[j].1 == ' ' {
            j += 1;
        }
        if j < chars.len() && chars[j].1 == ';' {
            out.push(chars[j].0);
        }
    }
    out
}

/// v1's `segmentSentences`: sentences of a block's text, stubs merged.
#[allow(clippy::single_range_in_vec_init)] // one sentence: the whole text
pub fn sentences(text: &str) -> Vec<Range<usize>> {
    let raw = raw_segments(text);
    if raw.is_empty() {
        return if text.is_empty() { Vec::new() } else { vec![0..text.len()] };
    }
    let mut out: Vec<Range<usize>> = Vec::new();
    for seg in raw {
        if let Some(prev) = out.last_mut()
            && solid_len(&text[seg.clone()]) < MIN_UNIT_CHARS
        {
            prev.end = seg.end;
            continue;
        }
        out.push(seg);
    }
    while out.len() > 1 && solid_len(&text[out[0].clone()]) < MIN_UNIT_CHARS {
        out[1].start = out[0].start;
        out.remove(0);
    }
    out
}

/// v1's `speechText`: what the voice is actually given for a sentence.
pub fn speech_text(raw: &str) -> String {
    // .replace(/[­​-‍﻿]/g, '')
    let s: String = raw
        .chars()
        .filter(|c| !matches!(c, '\u{AD}' | '\u{200B}'..='\u{200D}' | '\u{FEFF}'))
        .collect();
    // .replace(/…|\.{3,}/g, '. ')
    let mut t = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '…' {
            t.push_str(". ");
            i += 1;
        } else if chars[i] == '.' {
            let run = chars[i..].iter().take_while(|&&c| c == '.').count();
            if run >= 3 {
                t.push_str(". ");
            } else {
                t.extend(&chars[i..i + run]);
            }
            i += run;
        } else {
            t.push(chars[i]);
            i += 1;
        }
    }
    // .replace(/\s*[—–]\s*/g, ', ')
    let chars: Vec<char> = t.chars().collect();
    let mut u = String::with_capacity(t.len());
    let mut i = 0;
    while i < chars.len() {
        // A run of spaces followed by a dash: the spaces belong to the dash.
        let spaces = chars[i..].iter().take_while(|&&c| is_js_space(c)).count();
        if i + spaces < chars.len() && matches!(chars[i + spaces], '—' | '–') {
            let mut j = i + spaces + 1;
            while j < chars.len() && is_js_space(chars[j]) {
                j += 1;
            }
            u.push_str(", ");
            i = j;
        } else if spaces > 0 {
            u.extend(&chars[i..i + spaces]);
            i += spaces;
        } else {
            u.push(chars[i]);
            i += 1;
        }
    }
    // .replace(/\s+/g, ' ').trim()
    let mut out = String::with_capacity(u.len());
    let mut in_space = false;
    for c in u.chars() {
        if is_js_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    js_trim(&out).to_string()
}

/// v1's `isSpeakable`: there is at least one letter or digit.
pub fn is_speakable(text: &str) -> bool {
    text.chars().any(|c| c.is_alphanumeric())
}

/// One sentence of a block, ready for the voice.
#[derive(Debug, Clone, PartialEq)]
pub struct Utterance {
    /// Bytes of the block text this sentence covers (for highlighting).
    pub range: Range<usize>,
    /// What the voice says (and what the cache is keyed on).
    pub text: String,
}

#[allow(clippy::single_range_in_vec_init)]
/// The utterances of one block, in order (v1's `speechTextsIn` for a block).
/// `preformatted` blocks are one unit, never cut on full stops.
pub fn utterances(block_text: &str, preformatted: bool) -> Vec<Utterance> {
    if block_text.is_empty() {
        return Vec::new();
    }
    let ranges = if preformatted {
        vec![0..block_text.len()]
    } else {
        sentences(block_text)
    };
    ranges
        .into_iter()
        .filter_map(|r| {
            let text = speech_text(&block_text[r.clone()]);
            is_speakable(&text).then_some(Utterance { range: r, text })
        })
        .collect()
}

/// v1's `cacheKey(voice, text, "fish:{model}")`.
pub fn fish_cache_key(model: &str, voice: &str, text: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!("fish:{model}\0{voice}\0{text}").as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_tile_the_text_and_merge_stubs() {
        let text = "Cap. 4. Esta es una frase bastante larga para contar. Sí. Y esta otra también es bastante larga.";
        let s = sentences(text);
        // Every byte belongs to exactly one sentence.
        assert_eq!(s.first().unwrap().start, 0);
        assert_eq!(s.last().unwrap().end, text.len());
        assert!(s.windows(2).all(|w| w[0].end == w[1].start));
        // "Cap. 4." opens the block and is pulled into the next; "Sí." joins its neighbour.
        assert_eq!(s.len(), 2, "{:?}", s.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>());
    }

    #[test]
    fn line_breaks_do_not_end_sentences() {
        // Both halves are longer than a stub, so only the flattening keeps
        // them together (UAX #29 ends a sentence at a line break).
        let text = "Una frase bastante larga que el libro original\npartió en dos líneas distintas al convertirla.";
        assert_eq!(sentences(text).len(), 1);
    }

    /// Expected values produced by v1's own `speechText`, run in Node.
    #[test]
    fn speech_text_cleans_like_v1() {
        let cases = [
            ("  Hola\u{AD}mundo…  y — luego...  fin \n", "Holamundo. y, luego. fin"),
            ("a\u{A0}b", "a b"),
            ("uno–dos", "uno, dos"),
            ("ab..", "ab.."),
            ("—Hola —dijo él—, ¿vienes?", ", Hola, dijo él, , ¿vienes?"),
            ("Fin.\u{2003}\u{2003}Sí", "Fin. Sí"),
        ];
        for (input, v1) in cases {
            assert_eq!(speech_text(input), v1, "{input:?}");
        }
    }

    /// v1's `Intl.Segmenter` cut this into "Cap. | 4. | Esta… | Sí. | Y…" (Node).
    #[test]
    fn raw_segments_match_intl_segmenter() {
        let t = "Cap. 4. Esta es una frase bastante larga para contar. Sí. Y esta otra también es bastante larga.";
        let got: Vec<&str> = raw_segments(t).into_iter().map(|r| &t[r]).collect();
        assert_eq!(
            got,
            vec![
                "Cap. ",
                "4. ",
                "Esta es una frase bastante larga para contar. ",
                "Sí. ",
                "Y esta otra también es bastante larga."
            ]
        );
    }

    #[test]
    fn unspeakable_sentences_are_dropped() {
        assert!(utterances("* * *", false).is_empty());
        assert_eq!(utterances("Hola, ¿qué tal estás hoy, amigo mío?", false).len(), 1);
    }

    /// v1's cache holds "; ¡no me corresponde…" as a sentence of its own.
    #[test]
    fn a_semicolon_after_a_question_or_exclamation_starts_a_sentence_as_in_v1() {
        let t = "Primera frase bastante larga para no ser un trozo suelto. «¡Soy un impostor!; ¡no me corresponde estar aquí!», se dice.";
        let got: Vec<&str> = sentences(t).into_iter().map(|r| &t[r]).collect();
        assert_eq!(
            got,
            vec![
                "Primera frase bastante larga para no ser un trozo suelto. «¡Soy un impostor!",
                "; ¡no me corresponde estar aquí!», se dice."
            ]
        );
        // After a full stop, a semicolon continues (UAX #29 SB8 in every version).
        assert_eq!(sentences("Vinieron todos, etc.; y luego se fueron sin decir nada más.").len(), 1);
    }

    #[test]
    fn cache_key_is_v1s() {
        // hashlib.sha256(b"fish:m\x00v\x00t").hexdigest()
        assert_eq!(
            fish_cache_key("m", "v", "t"),
            "8ab03e427f7fb1a292aac32c240b02a9219519db40fb26f143629055c58e18b4"
        );
    }
}
