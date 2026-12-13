//! Build the sentence: the idea cut into a few pieces, shuffled, and put
//! back in order. Nothing to write.

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "word_tiles",
    name: "Construye la frase",
    about: "En el estudio, la idea partida en fichas desordenadas: ponlas en orden con los números.",
    default_on: true,
};

/// At most this many pieces: one key each, 1-6.
pub const MAX_TILES: usize = 6;

#[derive(Debug, Clone, PartialEq)]
pub struct Tiles {
    /// The pieces, in the order shown.
    pub tiles: Vec<String>,
    pub sentence: String,
}

impl Tiles {
    /// What the pieces placed so far read as.
    pub fn reads(&self, placed: &[usize]) -> String {
        placed.iter().map(|&i| self.tiles[i].as_str()).collect::<Vec<_>>().join(" ")
    }

    /// Right when the pieces read as the idea (two equal pieces may swap).
    pub fn right(&self, placed: &[usize]) -> bool {
        placed.len() == self.tiles.len() && self.reads(placed) == self.sentence
    }
}

/// Pieces of two to four words. None for an idea too short to cut or too
/// long to hold.
pub fn build(claim: &str, seed: usize) -> Option<Tiles> {
    let words: Vec<&str> = claim.split_whitespace().collect();
    if words.len() < 5 || words.len() > 22 {
        return None;
    }
    let n = words.len().div_ceil(3).clamp(3, MAX_TILES);
    let (base, extra) = (words.len() / n, words.len() % n);
    let mut pieces = Vec::new();
    let mut at = 0;
    for k in 0..n {
        let len = base + usize::from(k < extra);
        pieces.push(words[at..at + len].join(" "));
        at += len;
    }
    let tiles = super::shuffled(n, seed).into_iter().map(|i| pieces[i].clone()).collect();
    Some(Tiles { tiles, sentence: words.join(" ") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_idea_is_cut_shuffled_and_put_back() {
        let t = build("Recordar con esfuerzo fija mejor que releer el capítulo entero.", 1).unwrap();
        assert!((3..=MAX_TILES).contains(&t.tiles.len()));
        assert_ne!(t.reads(&(0..t.tiles.len()).collect::<Vec<_>>()), t.sentence, "shown out of order");
        let mut order: Vec<usize> = (0..t.tiles.len()).collect();
        order.sort_by_key(|&i| t.sentence.find(&t.tiles[i]).unwrap());
        assert!(t.right(&order));
        assert!(!t.right(&order[..order.len() - 1]));
        assert!(build("Muy corta.", 0).is_none());
    }
}
