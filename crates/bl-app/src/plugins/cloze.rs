//! Fill the gap: the book's own sentence behind an idea with its key word
//! taken out, and three words to choose from.

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "cloze",
    name: "Completa el hueco",
    about: "En el estudio, la frase del libro de donde sale la idea, con una palabra quitada y tres para elegir.",
    default_on: true,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Cloze {
    pub before: String,
    pub after: String,
    pub options: Vec<String>,
    pub answer: usize,
}

/// Longer sentences are hard to hold while choosing.
const MAX_WORDS: usize = 45;

fn bare(w: &str) -> &str {
    w.trim_matches(|c: char| !c.is_alphanumeric())
}

fn worth_hiding(w: &str) -> bool {
    let b = bare(w);
    b.chars().count() >= 6 && b.chars().all(char::is_alphabetic) && !b.chars().next().is_some_and(char::is_uppercase)
}

/// The gap goes on the longest word of `quote`; the two other options are
/// words of `others` (the chapter's other sentences) closest to it in
/// length. None when the sentence or the chapter has too little to use.
pub fn build(quote: &str, others: &[String], seed: usize) -> Option<Cloze> {
    let words: Vec<&str> = quote.split_whitespace().collect();
    if words.len() < 5 || words.len() > MAX_WORDS {
        return None;
    }
    let longest = words.iter().filter(|w| worth_hiding(w)).map(|w| bare(w).chars().count()).max()?;
    let candidates: Vec<usize> =
        (0..words.len()).filter(|&i| worth_hiding(words[i]) && bare(words[i]).chars().count() == longest).collect();
    let at = candidates[seed % candidates.len()];
    let word = bare(words[at]).to_string();
    let lower = word.to_lowercase();
    let in_quote: Vec<String> = words.iter().map(|w| bare(w).to_lowercase()).collect();
    let mut pool: Vec<String> = others
        .iter()
        .flat_map(|o| o.split_whitespace())
        .filter(|w| worth_hiding(w))
        .map(|w| bare(w).to_lowercase())
        .filter(|w| *w != lower && !in_quote.contains(w))
        .collect();
    pool.sort();
    pool.dedup();
    // Believable first: the same ending (a plural for a plural, a verb
    // form for a verb form), then the closest length.
    let ending = |w: &str| w.chars().rev().take(2).collect::<String>();
    let own_end = ending(&lower);
    pool.sort_by_key(|w| (ending(w) != own_end, (w.chars().count() as i64 - longest as i64).abs()));
    if pool.len() < 2 {
        return None;
    }
    // The hidden word keeps its own case; the others follow it.
    let mut options = vec![word, pool[0].clone(), pool[1].clone()];
    let answer = seed % 3;
    options.swap(0, answer);
    let raw = words[at];
    let start = raw.char_indices().find(|(_, c)| c.is_alphanumeric()).map_or(0, |(i, _)| i);
    let end = raw.char_indices().rev().find(|(_, c)| c.is_alphanumeric()).map_or(raw.len(), |(i, c)| i + c.len_utf8());
    let (lead, tail) = (&raw[..start], &raw[end..]);
    let before = format!("{}{}{lead}", words[..at].join(" "), if at > 0 { " " } else { "" });
    let after = format!("{tail}{}{}", if at + 1 < words.len() { " " } else { "" }, words[at + 1..].join(" "));
    Some(Cloze { before, after, options, answer })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_word_goes_and_two_chapter_words_join_it() {
        let others = vec!["La memoria necesita repaso espaciado.".to_string(), "Subrayar no basta nunca.".to_string()];
        let c = build("Recordar con esfuerzo fija mejor que releerlo, dice.", &others, 0).unwrap();
        assert_eq!(c.options[c.answer], "esfuerzo");
        assert_eq!(c.before, "Recordar con ");
        assert_eq!(c.after, " fija mejor que releerlo, dice.");
        assert_eq!(c.options.len(), 3);
        assert!(c.options.iter().all(|o| o != "recordar"), "no option is a word of the sentence itself");
        assert!(c.options.contains(&"subrayar".to_string()) || c.options.iter().filter(|o| o.ends_with("zo")).count() >= 1);
    }

    #[test]
    fn options_share_the_ending_when_the_chapter_has_some() {
        let others = vec!["Las amistades duran y las verdades pesan; dediquémonos a ello.".to_string()];
        let c = build("Quien no se interesa tiene mayores dificultades en la vida.", &others, 0).unwrap();
        assert_eq!(c.options[c.answer], "dificultades");
        assert!(c.options.iter().all(|o| o.ends_with("es")), "{:?}", c.options);
    }

    #[test]
    fn punctuation_stays_outside_the_gap() {
        let others = vec!["palabras distintas bastantes".to_string()];
        let c = build("Al final llega la (repetición), siempre.", &others, 0).unwrap();
        assert_eq!(c.options[c.answer], "repetición");
        assert_eq!(c.before, "Al final llega la (");
        assert_eq!(c.after, "), siempre.");
    }

    #[test]
    fn too_little_to_choose_from_means_no_gap() {
        assert!(build("Recordar con esfuerzo fija mejor.", &[], 0).is_none());
        assert!(build("Muy corto.", &["palabras distintas bastantes".into()], 0).is_none());
    }
}
