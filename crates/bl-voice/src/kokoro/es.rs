//! Spanish text to Kokoro's phonemes (espeak's IPA, as Kokoro was trained
//! on): written by rule, since Spanish is read as it is written.
//!
//! - Latin American: «c»/«z» are [s] (seseo), «ll» and «y» are [ʝ] (yeísmo).
//! - b/d/g are stops after a pause or a nasal (and d after l), and
//!   approximants [β ð ɣ] elsewhere, across word boundaries as in speech.
//! - The stress mark goes right before the stressed vowel, as espeak puts
//!   it: the written accent, or else the next to last syllable when the word
//!   ends in a vowel, n or s, and the last one otherwise. Unstressed words
//!   (articles, most prepositions, clitics) carry none.
//! - Numbers are read as words.

use super::numbers::es_number;

/// Abbreviations read out (the dot after them is not a pause).
const ABBREVIATIONS: &[(&str, &str)] = &[
    ("sr", "señor"),
    ("sra", "señora"),
    ("srta", "señorita"),
    ("dr", "doctor"),
    ("dra", "doctora"),
    ("etc", "etcétera"),
    ("pág", "página"),
    ("núm", "número"),
];

/// Words said without stress.
const UNSTRESSED: &[&str] = &[
    "el", "la", "los", "las", "lo", "de", "del", "a", "al", "en", "con", "por", "para",
    "sin", "sobre", "entre", "hasta", "desde", "hacia", "y", "e", "o", "u", "ni", "que", "se", "me", "te", "le", "les",
    "nos", "os", "mi", "mis", "tu", "tus", "su", "sus", "si", "cuando", "donde", "como", "pero", "mas", "porque",
    "aunque",
];

/// The whole text, word by word, keeping the punctuation Kokoro reads as a
/// pause.
pub fn phonemize(text: &str) -> String {
    let mut out = String::new();
    // What came before the next word: a pause (start, punctuation) or the
    // last sound of the word before.
    let mut before = Before::Pause;
    let tokens = tokens(text);
    let mut skip_dot = false;
    for token in tokens {
        match token {
            Token::Pause(p) if skip_dot && p == "." => {
                skip_dot = false;
                continue;
            }
            Token::Word(w) => {
                skip_dot = false;
                let words: Vec<String> = if w.chars().all(|c| c.is_ascii_digit()) {
                    es_number(&w).split(' ').map(str::to_string).collect()
                } else if let Some((_, full)) = ABBREVIATIONS.iter().find(|(a, _)| *a == w) {
                    skip_dot = true;
                    vec![full.to_string()]
                } else {
                    vec![w]
                };
                for w in words {
                    if !out.is_empty() && !out.ends_with(' ') {
                        out.push(' ');
                    }
                    let (ph, last) = word(&w, before);
                    out.push_str(&ph);
                    before = last;
                }
            }
            Token::Pause(p) => {
                out.push_str(&p);
                out.push(' ');
                before = Before::Pause;
            }
        }
    }
    out.trim().replace("  ", " ")
}

enum Token {
    Word(String),
    Pause(String),
}

fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut Vec<Token>| {
        if !word.is_empty() {
            out.push(Token::Word(std::mem::take(word)));
        }
    };
    for c in text.chars() {
        if c.is_alphanumeric() {
            // Digits and letters glued together («3a») are two words.
            if !word.is_empty() && word.chars().last().is_some_and(|l| l.is_ascii_digit()) != c.is_ascii_digit() {
                flush(&mut word, &mut out);
            }
            word.extend(c.to_lowercase());
        } else {
            flush(&mut word, &mut out);
            match c {
                '.' | ',' | ';' | ':' | '!' | '?' | '¡' | '¿' | '—' | '…' | '(' | ')' | '"' | '“' | '”' => {
                    // Kokoro's own pause marks; ¡ ¿ it has no token for.
                    let p = match c {
                        '¡' | '¿' => continue,
                        '«' | '»' => '"',
                        c => c,
                    };
                    out.push(Token::Pause(p.to_string()));
                }
                '«' | '»' => out.push(Token::Pause("\"".into())),
                _ => {}
            }
        }
    }
    flush(&mut word, &mut out);
    out
}

/// What precedes a sound, for b/d/g.
#[derive(Clone, Copy, PartialEq)]
enum Before {
    Pause,
    Nasal,
    L,
    Other,
}

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'á' | 'é' | 'í' | 'ó' | 'ú' | 'ü')
}

fn base(c: char) -> char {
    match c {
        'á' => 'a',
        'é' => 'e',
        'í' => 'i',
        'ó' => 'o',
        'ú' | 'ü' => 'u',
        c => c,
    }
}

fn accented(c: char) -> bool {
    matches!(c, 'á' | 'é' | 'í' | 'ó' | 'ú')
}

/// A sound of the word, before syllables and stress.
#[derive(Clone, Debug, PartialEq)]
struct Sound {
    ipa: String,
    /// The letter it came from was a vowel (a nucleus or a glide).
    vowel: bool,
    /// A vowel with a written accent.
    accent: bool,
    /// A vowel that becomes a glide (j, w) next to another.
    glide: bool,
}

fn consonant(ipa: &str) -> Sound {
    Sound { ipa: ipa.into(), vowel: false, accent: false, glide: false }
}

/// Letters to sounds: (ipa, kind) with b/d/g still undecided (B, D, G).
fn sounds(w: &str) -> Vec<Sound> {
    let cs: Vec<char> = w.chars().collect();
    let at = |i: usize| cs.get(i).copied().unwrap_or(' ');
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        let next = at(i + 1);
        let front = matches!(base(next), 'e' | 'i');
        let mut skip = 1;
        let s = match c {
            c if is_vowel(c) => {
                Sound { ipa: base(c).to_string(), vowel: true, accent: accented(c), glide: false }
            }
            'b' | 'v' | 'w' => consonant("B"),
            'c' if next == 'h' => {
                skip = 2;
                consonant("ʧ")
            }
            'c' if front => consonant("s"),
            'c' => consonant("k"),
            'd' => consonant("D"),
            'f' => consonant("f"),
            'g' if next == 'u' && matches!(at(i + 2), 'e' | 'i' | 'é' | 'í') => {
                skip = 2;
                consonant("G")
            }
            'g' if next == 'ü' => {
                // güe, güi: the u is said, as a glide.
                consonant("G")
            }
            'g' if front => consonant("x"),
            'g' => consonant("G"),
            'h' => {
                i += 1;
                continue;
            }
            'j' => consonant("x"),
            'k' => consonant("k"),
            'l' if next == 'l' => {
                skip = 2;
                consonant("ʝ")
            }
            'l' => consonant("l"),
            'm' => consonant("m"),
            'n' => consonant("n"),
            'ñ' => consonant("ɲ"),
            // «ps» starting a word: the p is not said (psicología).
            'p' if i == 0 && next == 's' => {
                i += 1;
                continue;
            }
            'p' => consonant("p"),
            'q' => {
                if next == 'u' {
                    skip = 2;
                }
                consonant("k")
            }
            'r' if next == 'r' => {
                skip = 2;
                consonant("r")
            }
            'r' => {
                let prev = if i == 0 { ' ' } else { cs[i - 1] };
                consonant(if i == 0 || matches!(prev, 'n' | 'l' | 's') { "r" } else { "ɾ" })
            }
            's' => consonant("s"),
            't' => consonant("t"),
            'x' if i == 0 => consonant("s"),
            'x' => consonant("ks"),
            // «y» closing a word after a vowel is a glide (hoy, muy); alone,
            // the vowel i.
            'y' if i + 1 == cs.len() && i > 0 && is_vowel(cs[i - 1]) => consonant("j"),
            'y' if i + 1 == cs.len() => Sound { ipa: "i".into(), vowel: true, accent: false, glide: false },
            'y' if !is_vowel(next) => Sound { ipa: "i".into(), vowel: true, accent: false, glide: false },
            'y' => consonant("ʝ"),
            'z' => consonant("s"),
            // Anything else (a letter of another alphabet) is left out.
            _ => {
                i += 1;
                continue;
            }
        };
        // A letter written twice says one sound (except rr, cc: taken above).
        if !s.vowel && out.last().is_some_and(|l: &Sound| !l.vowel && l.ipa == s.ipa) && s.ipa != "ks" {
            i += skip;
            continue;
        }
        out.push(s);
        i += skip;
    }
    // Weak vowels (i, u unaccented) next to a strong one are glides; of two
    // weak ones together (ui, iu), the first.
    let n = out.len();
    let weak = |s: &Sound| s.vowel && !strong_sound(s);
    for k in 0..n {
        if weak(&out[k]) && ((k > 0 && strong_sound(&out[k - 1])) || (k + 1 < n && strong_sound(&out[k + 1]))) {
            out[k].glide = true;
        }
    }
    for k in 0..n.saturating_sub(1) {
        if weak(&out[k]) && !out[k].glide && weak(&out[k + 1]) && !out[k + 1].glide {
            out[k].glide = true;
        }
    }
    for s in &mut out {
        if s.glide {
            s.ipa = if s.ipa == "i" { "j".into() } else { "w".into() };
        }
    }
    out
}

fn strong_sound(s: &Sound) -> bool {
    s.vowel && (s.accent || matches!(s.ipa.as_str(), "a" | "e" | "o"))
}

/// The nuclei (indices of vowels that are not glides), one per syllable.
fn nuclei(s: &[Sound]) -> Vec<usize> {
    let mut out = Vec::new();
    for (i, x) in s.iter().enumerate() {
        if x.vowel && !x.glide {
            // Two strong vowels are two syllables; a glide never starts one.
            out.push(i);
        }
    }
    out
}

/// Which nucleus carries the stress, if the word is stressed.
fn stressed(w: &str, s: &[Sound], nuclei: &[usize]) -> Option<usize> {
    if nuclei.is_empty() || UNSTRESSED.contains(&w) {
        return None;
    }
    if let Some(k) = nuclei.iter().position(|&i| s[i].accent) {
        return Some(k);
    }
    // Written accent on a glide-looking vowel (país, día) made it a nucleus
    // above; otherwise the rule of the last letter.
    let last = w.chars().last().unwrap_or(' ');
    let n = nuclei.len();
    if n == 1 {
        return Some(0);
    }
    if is_vowel(last) || last == 'n' || last == 's' { Some(n - 2) } else { Some(n - 1) }
}

/// One word: its phonemes, and what it ends in for the next word. An
/// adverb in -mente keeps the adjective's stress too.
fn word(w: &str, before: Before) -> (String, Before) {
    if let Some(stem) = w.strip_suffix("mente")
        && stem.chars().count() > 2
    {
        let (head, _) = one_word(stem, before);
        let (tail, last) = one_word("mente", Before::Nasal);
        return (head + &tail, last);
    }
    one_word(w, before)
}

fn one_word(w: &str, before: Before) -> (String, Before) {
    let s = sounds(w);
    let nuc = nuclei(&s);
    let stress = stressed(w, &s, &nuc).map(|k| nuc[k]);
    let mut out = String::new();
    let mut prev = before;
    for (i, x) in s.iter().enumerate() {
        // Before a consonant other than r or l, or closing the word, b d g
        // stay stops (obtener, significativa, verdad).
        let next = s.get(i + 1);
        let held = match next {
            None => true,
            Some(n) => !n.vowel && !matches!(n.ipa.as_str(), "ɾ" | "r" | "l" | "j" | "w"),
        };
        let ipa = match x.ipa.as_str() {
            "B" => if held || matches!(prev, Before::Pause | Before::Nasal) { "b" } else { "β" },
            "D" => if held || matches!(prev, Before::Pause | Before::Nasal | Before::L) { "d" } else { "ð" },
            "G" => if held || matches!(prev, Before::Pause | Before::Nasal) { "ɡ" } else { "ɣ" },
            // n takes the lips of b, p, f after it (enviar, enfrentar).
            "n" if next.is_some_and(|n| matches!(n.ipa.as_str(), "B" | "p" | "f")) => "m",
            other => other,
        };
        if Some(i) == stress {
            out.push('ˈ');
        }
        out.push_str(ipa);
        prev = match ipa {
            "n" | "m" | "ɲ" => Before::Nasal,
            "l" => Before::L,
            _ => Before::Other,
        };
    }
    (out, prev)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_read_by_rule() {
        let cases = [
            ("hola", "ˈola"),
            ("cómo", "kˈomo"),
            ("estás", "estˈas"),
            ("seductor", "seðuktˈoɾ"),
            ("llegó", "ʝeɣˈo"),
            ("parís", "paɾˈis"),
            ("noventa", "noβˈenta"),
            ("guerra", "ɡˈera"),
            ("pingüino", "pinɡwˈino"),
            ("cientos", "sjˈentos"),
            ("ciudad", "sjuðˈad"),
            ("inmediato", "inmeðjˈato"),
            ("país", "paˈis"),
            ("hoy", "ˈoj"),
            ("muy", "mˈuj"),
            ("obtener", "obtenˈeɾ"),
            ("verdad", "beɾðˈad"),
            ("envío", "embˈio"),
            ("probablemente", "pɾoβˈaβlemˈente"),
            ("psicología", "sikoloxˈia"),
            ("queso", "kˈeso"),
            ("jamón", "xamˈon"),
            ("gente", "xˈente"),
            ("niño", "nˈiɲo"),
            ("chico", "ʧˈiko"),
            ("rosa", "rˈosa"),
            ("caro", "kˈaɾo"),
            ("carro", "kˈaro"),
            ("honra", "ˈonra"),
        ];
        for (w, want) in cases {
            assert_eq!(word(w, Before::Pause).0, want, "{w}");
        }
    }

    #[test]
    fn unstressed_words_and_sounds_across_words() {
        assert_eq!(phonemize("Hola, ¿cómo estás?"), "ˈola, kˈomo estˈas?");
        assert_eq!(phonemize("el dedo de Diego"), "el dˈeðo ðe ðjˈeɣo");
        assert_eq!(phonemize("un gato"), "ˈun ɡˈato");
        assert_eq!(phonemize("un perro"), "ˈun pˈero");
        assert_eq!(phonemize("El Sr. Pérez"), "el seɲˈoɾ pˈeɾes");
        assert_eq!(phonemize("en 1890"), "en mˈil oʧosjˈentos noβˈenta");
    }
}
