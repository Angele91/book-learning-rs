//! Match: three topics of a chapter and its three ideas, shuffled; the
//! reader joins each topic with its idea.

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "match_pairs",
    name: "Empareja",
    about: "En el estudio, tres temas del capítulo y sus tres ideas desordenadas: une cada tema con la suya.",
    default_on: true,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Pairs {
    pub topics: Vec<String>,
    pub claims: Vec<String>,
    /// For each topic, where its idea sits in `claims`.
    pub answer: Vec<usize>,
}

impl Pairs {
    pub fn all_right(&self, joined: &[Option<usize>]) -> bool {
        joined.len() == self.answer.len() && joined.iter().zip(&self.answer).all(|(j, a)| *j == Some(*a))
    }
}

/// `own` first, then two of `others` whose topics differ from it and from
/// each other. None when the chapter has no two such ideas.
pub fn build(own: (&str, &str), others: &[(String, String)], seed: usize) -> Option<Pairs> {
    let norm = |s: &str| s.trim().to_lowercase();
    let mut topics = vec![own.0.trim().to_string()];
    let mut claims = vec![own.1.trim().to_string()];
    for (t, c) in others {
        if topics.len() == 3 {
            break;
        }
        if t.trim().is_empty() || topics.iter().any(|x| norm(x) == norm(t)) {
            continue;
        }
        topics.push(t.trim().to_string());
        claims.push(c.trim().to_string());
    }
    if topics.len() < 3 {
        return None;
    }
    let order = super::shuffled(3, seed);
    let shown: Vec<String> = order.iter().map(|&i| claims[i].clone()).collect();
    let answer = (0..3).map(|i| order.iter().position(|&o| o == i).unwrap()).collect();
    Some(Pairs { topics, claims: shown, answer })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_distinct_topics_are_shuffled_against_their_ideas() {
        let others = vec![
            ("Memoria".to_string(), "Repasar con espacio.".to_string()),
            ("memoria ".to_string(), "Repetida.".to_string()),
            ("Mezcla".to_string(), "Intercalar temas.".to_string()),
        ];
        for seed in 0..6 {
            let p = build(("Prueba", "Recordar fija."), &others, seed).unwrap();
            assert_eq!(p.topics, ["Prueba", "Memoria", "Mezcla"]);
            assert_eq!(p.claims[p.answer[0]], "Recordar fija.");
            assert_eq!(p.claims[p.answer[2]], "Intercalar temas.");
            assert_ne!(p.answer, vec![0, 1, 2], "never in the same order");
            let joined: Vec<_> = p.answer.iter().map(|&a| Some(a)).collect();
            assert!(p.all_right(&joined));
            assert!(!p.all_right(&[Some(p.answer[1]), Some(p.answer[0]), Some(p.answer[2])]));
        }
        assert!(build(("Prueba", "x"), &others[..2], 0).is_none(), "two topics are the same one");
    }
}
