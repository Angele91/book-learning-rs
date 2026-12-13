//! The first filter of `exercises.md` §1.4: cheap, deterministic checks
//! that no generated text reaches the reader without passing.
//!
//! Text is compared as words: lower case, accents removed, letters only. That
//! is what lets "capítulo" and "CAPITULO" be one word without a regex engine.

use std::collections::HashSet;

/// Lower case, accents stripped, split on anything that is not a letter.
pub fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if c.is_alphabetic() {
            for l in c.to_lowercase() {
                cur.push(fold(l));
            }
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn fold(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        other => other,
    }
}

const SAYS: &[&str] = &[
    "sostiene", "dice", "afirma", "explica", "propone", "recomienda", "plantea", "describe", "menciona",
    "sugiere", "cuenta", "advierte", "considera", "cree", "defiende", "senala", "indica", "insiste",
    "concluye", "argumenta", "compara", "relata", "narra", "expone", "destaca", "subraya", "aconseja",
    "presenta", "ofrece", "muestra", "ensena", "define", "resume", "detalla", "diria", "haria",
    "recomendaria", "aconsejaria", "sugeriria", "propondria", "explicaria",
];
const SOURCE_NOUN: &[&str] = &[
    "texto", "libro", "lectura", "pasaje", "fragmento", "seccion", "apartado", "obra", "capitulo", "autor",
    "autora", "autores",
];
const PASSAGE: &[&str] = &["texto", "pasaje", "fragmento", "lectura", "seccion"];
const EN_SAYS: &[&str] = &[
    "argues", "says", "claims", "suggests", "explains", "describes", "believes", "notes", "writes",
    "recommends", "states", "shows",
];

fn any(w: Option<&String>, set: &[&str]) -> bool {
    w.is_some_and(|w| set.contains(&w.as_str()))
}

/// Where a text points at the book instead of stating the idea (v1's
/// `shared/book-reference.ts`, measured on 2,316 exercises), or `None`.
pub fn book_reference(text: &str) -> Option<&'static str> {
    let w = words(text);
    let at = |i: usize| w.get(i);
    for i in 0..w.len() {
        let here = w[i].as_str();
        if matches!(here, "capitulo" | "capitulos" | "chapter" | "chapters") {
            return Some("chapter");
        }
        if here == "segun" && any(at(i + 1), &["el", "la", "los", "las", "este", "esta"]) && any(at(i + 2), SOURCE_NOUN) {
            return Some("according");
        }
        let article = matches!(here, "el" | "la");
        let demonstrative = matches!(here, "el" | "la" | "este" | "esta");
        if article && any(at(i + 1), &["autor", "autora"]) && any(at(i + 2), SAYS) {
            return Some("author");
        }
        if SAYS.contains(&here) && any(at(i + 1), &["el", "la"]) && any(at(i + 2), &["autor", "autora"]) {
            return Some("author");
        }
        let source = |j: usize| any(at(j), PASSAGE) || at(j).is_some_and(|w| w == "libro");
        if demonstrative && source(i + 1) && any(at(i + 2), SAYS) {
            return Some("passage");
        }
        if SAYS.contains(&here) && any(at(i + 1), &["el", "la", "este", "esta"]) && source(i + 2) {
            return Some("passage");
        }
        if matches!(here, "este" | "esta") && (any(at(i + 1), PASSAGE) || at(i + 1).is_some_and(|w| w == "apartado")) {
            return Some("this");
        }
        if here == "se"
            && at(i + 2).is_some_and(|w| w == "en")
            && any(at(i + 3), &["el", "la", "este", "esta"])
            && (source(i + 4) || at(i + 4).is_some_and(|w| w == "capitulo"))
        {
            return Some("in the");
        }
        if here == "according"
            && at(i + 1).is_some_and(|w| w == "to")
            && at(i + 2).is_some_and(|w| w == "the")
            && any(at(i + 3), &["author", "text", "book", "passage", "reading", "chapter"])
        {
            return Some("english");
        }
        if here == "the" && any(at(i + 1), &["author", "text", "passage", "book"]) && any(at(i + 2), EN_SAYS) {
            return Some("english");
        }
        if here == "this" && any(at(i + 1), &["book", "chapter", "passage", "text", "section", "reading"]) {
            return Some("english");
        }
    }
    None
}

/// A capitalised word that is not the first of a sentence and does not appear
/// in `allowed` (the claim): a person, a place, a study. `None` if there is none.
pub fn proper_name(text: &str, allowed: &str) -> Option<String> {
    let allowed: HashSet<String> = words(allowed).into_iter().collect();
    let mut sentence_start = true;
    let mut cur = String::new();
    let flush = |cur: &mut String, start: bool| -> Option<String> {
        let word = std::mem::take(cur);
        let first = word.chars().next()?;
        let capital = first.is_uppercase() && word.chars().skip(1).any(char::is_lowercase);
        let folded = words(&word).join("");
        (capital && !start && !allowed.contains(&folded)).then_some(word)
    };
    for c in text.chars() {
        if c.is_alphabetic() {
            cur.push(c);
            continue;
        }
        if !cur.is_empty() {
            if let Some(name) = flush(&mut cur, sentence_start) {
                return Some(name);
            }
            sentence_start = false;
        }
        if matches!(c, '.' | '?' | '!' | '¿' | '¡' | ':' | '«' | '"' | '“') {
            sentence_start = true;
        }
    }
    if !cur.is_empty() { flush(&mut cur, sentence_start) } else { None }
}

/// The names a source text uses: words it capitalises away from a sentence
/// start and never writes in lower case. A generated sentence that opens with
/// one of them («Schwab evitó…») hides the name where `proper_name` cannot
/// see it. Each line starts a sentence (headings carry no full stop).
pub fn names_in(source: &str) -> HashSet<String> {
    let mut lower = HashSet::new();
    for w in source.split(|c: char| !c.is_alphabetic()) {
        if w.chars().next().is_some_and(char::is_lowercase) {
            lower.insert(words(w).join(""));
        }
    }
    let mut names = HashSet::new();
    for line in source.lines() {
        let mut rest = line;
        while let Some(name) = proper_name(rest, "") {
            let folded = words(&name).join("");
            if !lower.contains(&folded) {
                names.insert(folded);
            }
            let at = rest.find(&name).map_or(rest.len(), |i| i + name.len());
            rest = &rest[at..];
        }
    }
    names
}

/// The first word of `text` that is one of `names`.
pub fn uses_name(text: &str, names: &HashSet<String>) -> Option<String> {
    words(text).into_iter().find(|w| names.contains(w))
}

const NEGATIVE: &[&str] = &["no", "nunca", "inadecuado", "inadecuada", "incorrecto", "incorrecta", "not", "never"];

/// A question asked the wrong way round: «¿cuándo *no*…?», «¿qué es
/// *inadecuado*…?». The reader's «está al revés».
pub fn negative_question(question: &str) -> bool {
    // «no-REM», «non-verbal»: a hyphenated term, not a negation.
    let mut joined = String::new();
    let mut chars = question.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '-' && chars.peek().is_some_and(|n| n.is_alphabetic()) {
            continue;
        }
        joined.push(c);
    }
    words(&joined).iter().any(|w| NEGATIVE.contains(&w.as_str()))
}

const STOP: &[&str] = &[
    "el", "la", "los", "las", "un", "una", "unos", "unas", "de", "del", "al", "en", "y", "o", "u", "que", "se", "su",
    "sus", "es", "son", "por", "para", "con", "lo", "le", "les", "mas", "pero", "como", "cuando", "muy", "este",
    "esta", "estos", "estas", "ese", "esa", "eso", "hay", "ser", "sea", "estar", "sin", "sobre", "entre", "otro",
    "otra", "otros", "otras", "the", "an", "of", "to", "in", "and", "or", "that", "is", "are", "be", "for", "with",
    "its", "as", "this", "these", "those", "by", "on", "at", "from", "it", "was", "were",
];
const NEGATION: &[&str] = &[
    "no", "nunca", "ningun", "ninguna", "ninguno", "nada", "jamas", "tampoco", "ni", "siempre", "todo", "todos",
    "toda", "todas", "solo", "not", "never", "none", "nothing", "always", "only", "all",
];

fn content_words(s: &str) -> HashSet<String> {
    words(s)
        .into_iter()
        .filter(|w| w.chars().count() > 2 && !STOP.contains(&w.as_str()) && !NEGATION.contains(&w.as_str()))
        .collect()
}

/// The share of the shorter sentence's content words the longer one also has.
pub fn overlap(a: &str, b: &str) -> f64 {
    let (a, b) = (content_words(a), content_words(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / a.len().min(b.len()) as f64
}

/// A topic that gives its idea away: long enough to say something and made
/// of the idea's own words. A short topic («Premiar y castigar») names the
/// subject even when its words are the idea's, and is a fair hint.
pub fn gives_away(topic: &str, claim: &str) -> bool {
    content_words(topic).len() >= 4 && overlap(topic, claim) > 0.8
}

/// A false statement that is the true one with a word changed: answered by
/// remembering the sentence, not the idea.
pub fn mirrored(truth: &str, falsehood: &str) -> bool {
    if overlap(truth, falsehood) > 0.8 {
        return true;
    }
    // Only a negation added or removed.
    let strip = |s: &str| -> Vec<String> {
        words(s).into_iter().filter(|w| !NEGATION.contains(&w.as_str())).collect()
    };
    strip(truth) == strip(falsehood)
}

pub const QUESTION_CHARS: usize = 160;
pub const STATEMENT_CHARS: usize = 200;

/// Why a generated exercise fails the first filter, or `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    BookReference(&'static str),
    ProperName(String),
    Negative,
    NotAQuestion,
    TooLong,
    Mirrored,
}

impl Failure {
    pub fn describe(&self) -> String {
        match self {
            Failure::BookReference(k) => format!("refers to the book ({k})"),
            Failure::ProperName(n) => format!("names {n}"),
            Failure::Negative => "asks the question negatively".into(),
            Failure::NotAQuestion => "is not a question".into(),
            Failure::TooLong => "is too long".into(),
            Failure::Mirrored => "the false statement is the true one with a word changed".into(),
        }
    }
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// The idea itself: no book reference, no name, a sentence.
pub fn check_claim(claim: &str) -> Option<Failure> {
    if let Some(k) = book_reference(claim) {
        return Some(Failure::BookReference(k));
    }
    if let Some(n) = proper_name(claim, "") {
        return Some(Failure::ProperName(n));
    }
    (chars(claim) > STATEMENT_CHARS).then_some(Failure::TooLong)
}

/// The written question asked about `claim`.
pub fn check_question(question: &str, claim: &str) -> Option<Failure> {
    if let Some(k) = book_reference(question) {
        return Some(Failure::BookReference(k));
    }
    if let Some(n) = proper_name(question, claim) {
        return Some(Failure::ProperName(n));
    }
    if negative_question(question) {
        return Some(Failure::Negative);
    }
    if !question.trim_end().ends_with('?') {
        return Some(Failure::NotAQuestion);
    }
    (chars(question) > QUESTION_CHARS).then_some(Failure::TooLong)
}

/// The false statement shown against `claim` in true/false.
pub fn check_false_statement(falsehood: &str, claim: &str) -> Option<Failure> {
    if let Some(k) = book_reference(falsehood) {
        return Some(Failure::BookReference(k));
    }
    if let Some(n) = proper_name(falsehood, claim) {
        return Some(Failure::ProperName(n));
    }
    if chars(falsehood) > STATEMENT_CHARS {
        return Some(Failure::TooLong);
    }
    mirrored(claim, falsehood).then_some(Failure::Mirrored)
}

/// Whether a book example may be kept as the concept's `context`: short, and
/// naming nobody.
pub fn usable_context(context: &str) -> bool {
    let t = context.trim();
    !t.is_empty() && chars(t) <= STATEMENT_CHARS && proper_name(t, "").is_none() && book_reference(t).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_topic_that_says_the_idea_gives_it_away() {
        let claim = "Premiar lo bueno enseña más que castigar lo malo.";
        assert!(!gives_away("Premiar y castigar", claim));
        assert!(gives_away("Premiar lo bueno enseña más que castigar", claim));
        assert!(!gives_away("Premio frente a castigo", claim));
    }

    #[test]
    fn book_references_in_both_languages() {
        for s in [
            "¿Qué recomienda el capítulo cuando alguien te critica?",
            "Según el texto, la crítica no funciona.",
            "El autor sostiene que criticar es inútil.",
            "¿Qué describe este pasaje?",
            "¿Qué diría el autor de esto?",
            "Lo que se explica en este libro sobre el sueño",
            "What does the chapter say?",
            "According to the author, sleep matters.",
        ] {
            assert!(book_reference(s).is_some(), "{s}");
        }
        for s in [
            "¿Qué conviene hacer cuando alguien te critica?",
            "Un libro abierto invita a leer.",
            "Dormir poco reduce la memoria.",
        ] {
            assert_eq!(book_reference(s), None, "{s}");
        }
    }

    #[test]
    fn names_are_capitals_away_from_a_sentence_start() {
        assert_eq!(proper_name("¿Por qué Shawn Green cambió su rutina?", "").as_deref(), Some("Shawn"));
        assert_eq!(proper_name("Dormir bien ayuda. Recordar cuesta.", ""), None);
        assert_eq!(proper_name("¿Qué es la Autoestima?", "La Autoestima es confianza"), None, "in the claim");
        assert_eq!(proper_name("Usa la regla «Primero escucha».", ""), None, "after an opening quote");
    }

    #[test]
    fn a_name_opening_a_sentence_is_caught_through_the_source() {
        let names = names_in(
            "Charles Schwab vio a unos obreros. Habló con Schwab después.\nEl sueño y la Salud\nEl Sueño cura; el sueño importa.",
        );
        assert!(names.contains("schwab"));
        assert!(!names.contains("charles"), "only ever at a sentence start");
        assert!(!names.contains("sueno") && !names.contains("el"), "written in lower case elsewhere");
        assert!(names.contains("salud"), "capitalised mid-line and never lower case");
        assert_eq!(uses_name("Schwab evitó reñir a los obreros.", &names).as_deref(), Some("schwab"));
        assert_eq!(uses_name("Reñir a los obreros no sirve.", &names), None);
    }

    #[test]
    fn questions_must_ask_plainly() {
        let claim = "Criticar a alguien lo pone a la defensiva.";
        assert_eq!(check_question("¿Qué provoca criticar a alguien?", claim), None);
        assert_eq!(check_question("¿Cuándo no conviene criticar?", claim), Some(Failure::Negative));
        assert_eq!(check_question("¿Qué hace el sueño no-REM con la presión?", claim), None);
        assert_eq!(check_question("Explica qué provoca la crítica.", claim), Some(Failure::NotAQuestion));
        assert_eq!(
            check_question(&format!("¿{}?", "palabra ".repeat(30)), claim),
            Some(Failure::TooLong)
        );
    }

    #[test]
    fn a_false_statement_must_be_another_idea() {
        let claim = "Criticar a alguien lo pone a la defensiva.";
        assert_eq!(check_false_statement("Criticar a alguien no lo pone a la defensiva.", claim), Some(Failure::Mirrored));
        assert_eq!(check_false_statement("Señalar errores en público motiva a cambiar.", claim), None);
    }

    #[test]
    fn context_is_kept_only_when_it_names_nobody() {
        assert!(usable_context("Un capataz que pilla a un obrero fumando y le habla con calma."));
        assert!(!usable_context("Charles Schwab vio a unos obreros fumando."));
        assert!(!usable_context(&"a".repeat(201)));
    }
}
