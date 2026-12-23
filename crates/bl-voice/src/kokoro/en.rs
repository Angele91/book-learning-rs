//! English text to Kokoro's phonemes (misaki's American set, as Kokoro was
//! trained on), from the CMU Pronouncing Dictionary: its ARPAbet mapped to
//! misaki's symbols, the stress mark right before the stressed vowel. Words
//! it does not have are read by simple letter rules.

use std::collections::HashMap;

use super::numbers::en_number;

/// The CMU dictionary: word → ARPAbet (the first pronunciation).
pub struct Dictionary {
    words: HashMap<String, Vec<String>>,
}

impl Dictionary {
    /// From `cmudict.dict`'s text: `word PH1 PH2 …`, variants as `word(2)`,
    /// comments after `#`.
    pub fn parse(text: &str) -> Dictionary {
        let mut words = HashMap::new();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let mut parts = line.split_whitespace();
            let Some(word) = parts.next() else { continue };
            if word.contains('(') {
                continue;
            }
            words.entry(word.to_string()).or_insert_with(|| parts.map(str::to_string).collect());
        }
        Dictionary { words }
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// The whole text, word by word, with the punctuation Kokoro reads as a
    /// pause.
    pub fn phonemize(&self, text: &str) -> String {
        let mut out = String::new();
        // Words first (numbers spelt out), so a word can look at the next.
        let mut items: Vec<Result<String, char>> = Vec::new();
        for token in tokens(text) {
            match token {
                Token::Word(w) => {
                    let spoken = if w.chars().all(|c| c.is_ascii_digit()) { en_number(&w) } else { w };
                    items.extend(spoken.split(' ').map(|w| Ok(w.to_string())));
                }
                Token::Pause(p) => items.push(Err(p)),
            }
        }
        for (i, item) in items.iter().enumerate() {
            match item {
                Ok(w) => {
                    let next = match items.get(i + 1) {
                        Some(Ok(n)) => Some(self.word(n)),
                        _ => None,
                    };
                    let before_vowel = next.is_some_and(|n| starts_with_vowel(&n));
                    if !out.is_empty() && !out.ends_with(' ') {
                        out.push(' ');
                    }
                    match weak_form(w, before_vowel) {
                        Some(f) => out.push_str(f),
                        None => out.push_str(&self.word(w)),
                    }
                }
                Err(p) => {
                    out.push(*p);
                    out.push(' ');
                }
            }
        }
        out.trim().to_string()
    }

    fn word(&self, w: &str) -> String {
        if let Some(arpa) = self.words.get(w) {
            return arpabet(arpa, UNSTRESSED.contains(&w));
        }
        // Possessive or plural of a word it knows.
        for (suffix, sound) in [("'s", "z"), ("s", "z")] {
            if let Some(stem) = w.strip_suffix(suffix)
                && let Some(arpa) = self.words.get(stem)
            {
                return arpabet(arpa, false) + sound;
            }
        }
        by_letters(w)
    }
}

/// How the short, common words are said in running speech (misaki's own
/// forms, which Kokoro learnt): some change before a vowel.
fn weak_form(w: &str, before_vowel: bool) -> Option<&'static str> {
    Some(match w {
        "the" if before_vowel => "ði",
        "the" => "ðə",
        "a" => "ɐ",
        "an" => "ɐn",
        "to" if before_vowel => "tʊ",
        "to" => "tə",
        "and" => "ænd",
        "was" => "wʌz",
        "am" => "ɐm",
        "on" => "ɔn",
        "of" => "ʌv",
        "your" => "jʊɹ",
        "do" => "dˈu",
        "did" => "dˈɪd",
        "does" => "dˈʌz",
        "what" => "wʌt",
        "this" => "ðɪs",
        "these" => "ðiz",
        "when" => "wɛn",
        "which" => "wɪʧ",
        "there" => "ðɛɹ",
        "sir" => "sɜɹ",
        "how" => "hW",
        "though" => "ðO",
        "than" => "ðən",
        "must" => "mˈʌst",
        "may" => "mˈA",
        "towards" => "tˈɔɹdz",
        "toward" => "tˈɔɹd",
        _ => return None,
    })
}

/// The phonemes start with a vowel (past any stress mark).
fn starts_with_vowel(ph: &str) -> bool {
    ph.trim_start_matches(['ˈ', 'ˌ']).starts_with(['ɑ', 'æ', 'ə', 'ʌ', 'ɔ', 'W', 'I', 'ɛ', 'ɜ', 'A', 'ɪ', 'i', 'O', 'Y', 'ʊ', 'u', 'ɐ'])
}

/// Said without stress in running speech.
const UNSTRESSED: &[&str] = &[
    "a", "an", "the", "of", "to", "and", "or", "but", "as", "at", "by", "for", "from", "in", "on", "with", "is", "was",
    "be", "been", "are", "were", "am", "have", "has", "had", "do", "does", "did", "can", "could", "would", "should",
    "will", "shall", "must", "may", "might", "he", "she", "it", "we", "they", "you", "i", "me", "him", "her", "us",
    "them", "my", "his", "its", "our", "their", "your", "than", "that", "if", "so", "not", "some", "go", "make", "made", "near",
    "where",
];

enum Token {
    Word(String),
    Pause(char),
}

fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut word = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let inner_apostrophe = matches!(c, '\'' | '’')
            && !word.is_empty()
            && chars.get(i + 1).is_some_and(|n| n.is_alphabetic());
        if c.is_alphanumeric() || inner_apostrophe {
            word.push(if inner_apostrophe { '\'' } else { c.to_ascii_lowercase() });
            continue;
        }
        if !word.is_empty() {
            out.push(Token::Word(std::mem::take(&mut word)));
        }
        if matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '—' | '…' | '(' | ')' | '"' | '“' | '”') {
            out.push(Token::Pause(c));
        }
    }
    if !word.is_empty() {
        out.push(Token::Word(word));
    }
    out
}

/// ARPAbet to misaki, the stress mark before the stressed vowel.
fn arpabet(phones: &[String], unstressed: bool) -> String {
    let vowels = phones.iter().filter(|p| p.ends_with(['0', '1', '2'])).count();
    let is_vowel = |p: Option<&String>| p.is_some_and(|p| p.ends_with(['0', '1', '2']));
    let mut out = String::new();
    for (i, p) in phones.iter().enumerate() {
        let (prev, next, after) = (i.checked_sub(1).and_then(|k| phones.get(k)), phones.get(i + 1), phones.get(i + 2));
        // American English: t between a vowel (or r) and an unstressed vowel
        // is a flap (little, better).
        if p == "T"
            && (is_vowel(prev) || prev.is_some_and(|p| p == "R"))
            && next.is_some_and(|n| n.ends_with('0'))
        {
            out.push('T');
            continue;
        }
        // An unstressed schwa after a consonant, before an l or n that ends
        // the syllable, is the syllabic one (little, family, children).
        if p == "AH0"
            && !is_vowel(prev)
            && prev.is_some()
            && (next.is_some_and(|n| n == "L")
                || (next.is_some_and(|n| n == "N")
                    && !prev.is_some_and(|p| matches!(p.as_str(), "SH" | "ZH" | "T" | "D" | "JH" | "CH"))))
            && !after.is_some_and(|a| a.starts_with("ER") || a.starts_with("AH"))
        {
            out.push('ᵊ');
            continue;
        }
        // Before r, i and u are the short ones (here, your).
        if next.is_some_and(|n| n == "R") && (p.starts_with("IY") || p.starts_with("UW")) {
            let mark = match p.chars().last() {
                Some('1') if !unstressed => "ˈ",
                Some('2') if !unstressed && vowels > 1 => "ˌ",
                Some(_) if !unstressed && vowels == 1 => "ˈ",
                _ => "",
            };
            out.push_str(mark);
            out.push(if p.starts_with("IY") { 'ɪ' } else { 'ʊ' });
            continue;
        }
        // The unstressed prefixes be-, re-, de- have a schwa (before,
        // relations).
        if p == "IH0" && i == 1 && prev.is_some_and(|p| matches!(p.as_str(), "B" | "R" | "D")) && vowels > 1 {
            out.push('ə');
            continue;
        }
        let (base, stress) = match p.strip_suffix(['0', '1', '2']) {
            Some(b) => (b, p.chars().last()),
            None => (p.as_str(), None),
        };
        let mark = match stress {
            _ if unstressed => "",
            Some('1') => "ˈ",
            Some('2') if vowels > 1 => "ˌ",
            // A word of one syllable is stressed whatever the dictionary says.
            Some(_) if vowels == 1 => "ˈ",
            _ => "",
        };
        out.push_str(mark);
        out.push_str(match (base, stress) {
            ("AA", _) => "ɑ",
            ("AE", _) => "æ",
            ("AH", Some('0')) => "ə",
            ("AH", _) => "ʌ",
            ("AO", _) => "ɔ",
            ("AW", _) => "W",
            ("AY", _) => "I",
            ("EH", _) => "ɛ",
            ("ER", Some('0')) => "əɹ",
            ("ER", _) => "ɜɹ",
            ("EY", _) => "A",
            ("IH", _) => "ɪ",
            ("IY", _) => "i",
            ("OW", _) => "O",
            ("OY", _) => "Y",
            ("UH", _) => "ʊ",
            ("UW", _) => "u",
            ("B", _) => "b",
            ("CH", _) => "ʧ",
            ("D", _) => "d",
            ("DH", _) => "ð",
            ("F", _) => "f",
            ("G", _) => "ɡ",
            ("HH", _) => "h",
            ("JH", _) => "ʤ",
            ("K", _) => "k",
            ("L", _) => "l",
            ("M", _) => "m",
            ("N", _) => "n",
            ("NG", _) => "ŋ",
            ("P", _) => "p",
            ("R", _) => "ɹ",
            ("S", _) => "s",
            ("SH", _) => "ʃ",
            ("T", _) => "t",
            ("TH", _) => "θ",
            ("V", _) => "v",
            ("W", _) => "w",
            ("Y", _) => "j",
            ("Z", _) => "z",
            ("ZH", _) => "ʒ",
            _ => "",
        });
    }
    out
}

/// A word the dictionary lacks (a name, mostly): letter groups to sounds,
/// stress on the first vowel.
fn by_letters(w: &str) -> String {
    const GROUPS: &[(&str, &str)] = &[
        ("tion", "ʃən"),
        ("sion", "ʒən"),
        ("ough", "O"),
        ("igh", "I"),
        ("tch", "ʧ"),
        ("sch", "sk"),
        ("ch", "ʧ"),
        ("sh", "ʃ"),
        ("th", "θ"),
        ("ph", "f"),
        ("wh", "w"),
        ("ck", "k"),
        ("ng", "ŋ"),
        ("qu", "kw"),
        ("ee", "i"),
        ("ea", "i"),
        ("oo", "u"),
        ("ou", "W"),
        ("ow", "O"),
        ("oi", "Y"),
        ("oy", "Y"),
        ("ai", "A"),
        ("ay", "A"),
        ("au", "ɔ"),
        ("aw", "ɔ"),
        ("ie", "i"),
        ("er", "əɹ"),
        ("ar", "ɑɹ"),
        ("or", "ɔɹ"),
        ("a", "æ"),
        ("e", "ɛ"),
        ("i", "ɪ"),
        ("o", "ɑ"),
        ("u", "ʌ"),
        ("y", "i"),
        ("b", "b"),
        ("c", "k"),
        ("d", "d"),
        ("f", "f"),
        ("g", "ɡ"),
        ("h", "h"),
        ("j", "ʤ"),
        ("k", "k"),
        ("l", "l"),
        ("m", "m"),
        ("n", "n"),
        ("p", "p"),
        ("r", "ɹ"),
        ("s", "s"),
        ("t", "t"),
        ("v", "v"),
        ("w", "w"),
        ("x", "ks"),
        ("z", "z"),
    ];
    let vowel_sound = |s: &str| s.starts_with(['æ', 'ɛ', 'ɪ', 'ɑ', 'ʌ', 'i', 'u', 'O', 'I', 'A', 'W', 'Y', 'ɔ', 'ə']);
    let mut out = String::new();
    let mut stressed = false;
    let mut rest = w.trim_end_matches('e');
    if rest.is_empty() {
        rest = w;
    }
    while !rest.is_empty() {
        let (letters, sound) = GROUPS
            .iter()
            .find(|(g, _)| rest.starts_with(g))
            .copied()
            .unwrap_or((&rest[..rest.chars().next().map_or(1, char::len_utf8)], ""));
        if !stressed && vowel_sound(sound) {
            out.push('ˈ');
            stressed = true;
        }
        // A doubled consonant is one sound.
        if !(out.ends_with(sound) && !sound.is_empty() && !vowel_sound(sound)) {
            out.push_str(sound);
        }
        rest = &rest[letters.len()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict() -> Dictionary {
        Dictionary::parse(
            "the DH AH0\nquick K W IH1 K\nbrown B R AW1 N\nfox F AA1 K S\njumps JH AH1 M P S\nover OW1 V ER0\n\
             lazy L EY1 Z IY0\ndog D AO1 G\nnineteen N AY1 N T IY1 N\nninety N AY1 N T IY0\n\
             dog(2) D AA1 G # a variant\n",
        )
    }

    #[test]
    fn dictionary_words_become_misaki_phonemes() {
        let d = dict();
        assert_eq!(d.len(), 10);
        assert_eq!(d.phonemize("The quick brown fox jumps over the lazy dog."), "ðə kwˈɪk bɹˈWn fˈɑks ʤˈʌmps ˈOvəɹ ðə lˈAzi dˈɔɡ.");
        assert_eq!(d.phonemize("the over"), "ði ˈOvəɹ", "the before a vowel");
        assert_eq!(d.phonemize("1990"), "nˈIntˈin nˈInti");
        assert_eq!(d.phonemize("dogs"), "dˈɔɡz");
    }

    #[test]
    fn unknown_words_are_read_by_letters() {
        assert_eq!(by_letters("bingley"), "bˈɪŋlɛi");
        assert_eq!(by_letters("darcy"), "dˈɑɹki");
    }
}
