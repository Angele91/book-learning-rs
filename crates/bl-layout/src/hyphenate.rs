//! Hyphenation without touching the text.
//!
//! Inserting soft hyphens would shift every byte offset after them, and the
//! offsets are what anchors, highlights and the voice rely on. Instead, the
//! hyphenation points become extra line-break opportunities through parley's
//! break override, and the painter draws a hyphen after any line that ends at
//! one. The hyphen hangs into the margin, as v1's `hanging-punctuation` did.

use std::sync::atomic::{AtomicUsize, Ordering};

use hyphenation::{Hyphenator as _, Language, Load, Standard};

/// Words shorter than this are never split.
const MIN_WORD_CHARS: usize = 8;
/// Letters that must stay on each side of a hyphen (the patterns allow 2;
/// 3 keeps fragments like "es-" and "-to" off the ends of lines).
const MIN_SIDE_CHARS: usize = 3;

pub struct Hyphenator {
    dictionary: Standard,
}

impl Hyphenator {
    pub fn for_language(lang: &str) -> Option<Self> {
        let lang = lang.to_ascii_lowercase();
        let language = if lang.starts_with("es") {
            Language::Spanish
        } else if lang.starts_with("en") {
            Language::EnglishUS
        } else {
            return None;
        };
        Standard::from_embedded(language)
            .ok()
            .map(|dictionary| Hyphenator { dictionary })
    }

    /// Byte positions in `text` where a word may break with a hyphen, sorted.
    pub fn points(&self, text: &str) -> Vec<usize> {
        let mut out = Vec::new();
        let mut start = None;
        let flush = |from: usize, to: usize, out: &mut Vec<usize>| {
            let word = &text[from..to];
            if word.chars().count() >= MIN_WORD_CHARS {
                let hy = self.dictionary.hyphenate(word);
                let total = word.chars().count();
                out.extend(hy.breaks.iter().filter_map(|&b| {
                    let left = word[..b].chars().count();
                    (left >= MIN_SIDE_CHARS && total - left >= MIN_SIDE_CHARS).then_some(from + b)
                }));
            }
        };
        for (i, c) in text.char_indices() {
            match (c.is_alphabetic(), start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    flush(s, i, &mut out);
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = start {
            flush(s, text.len(), &mut out);
        }
        out
    }
}

/// A break override that allows a break exactly at `points` (and leaves every
/// other pair to parley's defaults). Parley calls it once per adjacent pair of
/// characters, in order, skipping pairs around mandatory breaks; the cursor
/// follows along by matching the pair it is shown.
pub struct Override {
    chars: Vec<(usize, char)>,
    points: Vec<usize>,
    cursor: AtomicUsize,
}

impl Override {
    pub fn new(text: &str, points: Vec<usize>) -> Self {
        Override {
            chars: text.char_indices().collect(),
            points,
            cursor: AtomicUsize::new(0),
        }
    }

    pub fn decide(&self, before: char, after: char) -> Option<bool> {
        let mut i = self.cursor.load(Ordering::Relaxed);
        while i + 1 < self.chars.len()
            && !(self.chars[i].1 == before && self.chars[i + 1].1 == after)
        {
            i += 1;
        }
        if i + 1 >= self.chars.len() {
            return None;
        }
        self.cursor.store(i + 1, Ordering::Relaxed);
        let at = self.chars[i + 1].0;
        (self.points.binary_search(&at).is_ok()).then_some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spanish_words_split_at_syllables() {
        let h = Hyphenator::for_language("es").unwrap();
        let text = "la imaginación se fatigaba";
        let points = h.points(text);
        let pieces: Vec<&str> = {
            let mut v = Vec::new();
            let mut last = 0;
            for p in points.iter().copied().chain([text.len()]) {
                v.push(&text[last..p]);
                last = p;
            }
            v
        };
        // At least three letters on each side, words of eight letters or more.
        assert!(pieces.join("|").contains("ima|gi|na|ción"), "{pieces:?}");
        assert!(pieces.join("|").contains("fati|gaba"), "{pieces:?}");
        // Short words are left alone.
        assert!(points.iter().all(|&p| p > 3));
    }

    #[test]
    fn override_follows_the_text_and_allows_only_the_points() {
        let text = "ab cdef";
        let o = Override::new(text, vec![5]); // between "cd" and "ef"
        assert_eq!(o.decide('a', 'b'), None);
        assert_eq!(o.decide('b', ' '), None);
        assert_eq!(o.decide(' ', 'c'), None);
        assert_eq!(o.decide('c', 'd'), None);
        assert_eq!(o.decide('d', 'e'), Some(true));
        assert_eq!(o.decide('e', 'f'), None);
    }

    #[test]
    fn other_languages_do_not_hyphenate() {
        assert!(Hyphenator::for_language("fr").is_none());
    }
}
