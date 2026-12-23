//! Looking a word up: the sources and the order they are tried in, and where
//! the words of a text are.

use std::ops::Range;

/// Where a definition can come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Haiku,
    Wiktionary,
    System,
}

/// Every source, in the order they are tried unless the reader changes it.
pub const DEFAULT_ORDER: [Source; 3] = [Source::Haiku, Source::Wiktionary, Source::System];

impl Source {
    /// The name it is stored by.
    pub fn key(self) -> &'static str {
        match self {
            Source::Haiku => "haiku",
            Source::Wiktionary => "wiktionary",
            Source::System => "system",
        }
    }

    pub fn from_key(key: &str) -> Option<Source> {
        DEFAULT_ORDER.into_iter().find(|s| s.key() == key)
    }
}

/// A word to look up, where it was read.
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    /// As written in the book.
    pub word: String,
    pub sentence: String,
    pub title: String,
    /// The language to answer in (a code: `es`).
    pub language: String,
    /// The book's language, as its metadata says (`en-GB`); empty when it
    /// does not.
    pub book_language: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Definition {
    /// The dictionary form.
    pub lemma: String,
    /// Empty when the source does not say.
    pub part_of_speech: String,
    pub definition: String,
    /// What it means in this sentence, from a source that reads it.
    pub in_context: Option<String>,
}

/// The first definition any source of `order` has, and which one had it.
pub fn first_definition(order: &[Source], mut look: impl FnMut(Source) -> Option<Definition>) -> Option<(Source, Definition)> {
    order.iter().find_map(|&s| look(s).map(|d| (s, d)))
}

/// The words of `text`, as byte ranges: runs of letters and digits, keeping
/// the apostrophes and hyphens inside them.
pub fn words(text: &str) -> Vec<Range<usize>> {
    let letter = |c: char| c.is_alphanumeric() || matches!(c, '\u{300}'..='\u{36f}' | '\u{ad}');
    let mut out = Vec::new();
    let mut start = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let inside = matches!(c, '\'' | '’' | '-') && start.is_some() && chars.peek().is_some_and(|&(_, n)| letter(n));
        if letter(c) || inside {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            out.push(s..i);
        }
    }
    out.extend(start.map(|s| s..text.len()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(source: Source) -> Definition {
        Definition { lemma: source.key().into(), part_of_speech: String::new(), definition: "d".into(), in_context: None }
    }

    #[test]
    fn the_first_source_with_a_definition_wins() {
        let mut asked = Vec::new();
        let got = first_definition(&DEFAULT_ORDER, |s| {
            asked.push(s);
            Some(said(s))
        });
        assert_eq!(got.map(|g| g.0), Some(Source::Haiku));
        assert_eq!(asked, [Source::Haiku], "the others are not asked");
    }

    #[test]
    fn a_source_with_nothing_is_passed_over() {
        let got = first_definition(&DEFAULT_ORDER, |s| (s == Source::System).then(|| said(s)));
        assert_eq!(got, Some((Source::System, said(Source::System))));
        assert_eq!(first_definition(&DEFAULT_ORDER, |_| None), None);
    }

    #[test]
    fn a_custom_order_is_followed() {
        let order = [Source::System, Source::Haiku, Source::Wiktionary];
        assert_eq!(first_definition(&order, |s| Some(said(s))).map(|g| g.0), Some(Source::System));
        assert_eq!(Source::from_key("wiktionary"), Some(Source::Wiktionary));
        assert_eq!(Source::from_key("other"), None);
    }

    #[test]
    fn words_keep_their_inner_marks() {
        let text = "—¿Fuése al bien-amado d’Artagnan?, dijo.";
        let got: Vec<&str> = words(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(got, ["Fuése", "al", "bien-amado", "d’Artagnan", "dijo"]);
    }
}
