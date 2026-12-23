//! The model on a chapter: its blocks cut into chunks the model can take,
//! and every span it returns mapped back to its block's text.

use std::path::Path;

use bl_epub::anchors::Block;
use bl_store::entities::Mention;
use gliner::model::pipeline::span::SpanMode;
use gliner::model::{GLiNER, input::text::TextInput, params::Parameters};
use orp::params::RuntimeParameters;

use crate::{Error, Label, Result, model};

/// GLiNER reads at most ~384 tokens a sequence; 180 words stays under it.
const CHUNK_WORDS: usize = 180;
const BATCH: usize = 8;
/// Spans under this are dropped by the model itself. Below every label's
/// threshold, so the panel can still list what was found and hidden.
pub const FLOOR: f32 = 0.5;

pub struct Detector {
    model: GLiNER<SpanMode>,
}

impl Detector {
    /// Loads the model from `dir` (see [`model::files_ready`]), on `threads`
    /// CPU threads.
    pub fn load(dir: &Path, threads: usize) -> Result<Self> {
        let path = |f: &str| dir.join(f).to_string_lossy().into_owned();
        let model = GLiNER::<SpanMode>::new(
            Parameters::default().with_threshold(FLOOR),
            RuntimeParameters::default().with_threads(threads),
            &path(model::TOKENIZER),
            &path(model::ONNX),
        )
        .map_err(|e| Error::Model(e.to_string()))?;
        Ok(Detector { model })
    }

    /// Every mention in a chapter's blocks, for `labels`.
    pub fn chapter(&self, chapter_index: i64, blocks: &[Block], labels: &[Label]) -> Result<Vec<Mention>> {
        let prompts: Vec<&str> = labels.iter().map(|l| l.prompt.as_ref()).collect();
        let pieces: Vec<(usize, usize, &str)> = blocks
            .iter()
            .enumerate()
            .flat_map(|(b, block)| chunks(&block.text, CHUNK_WORDS).into_iter().map(move |(at, t)| (b, at, t)))
            .collect();
        let mut out = Vec::new();
        for batch in pieces.chunks(BATCH) {
            let texts: Vec<&str> = batch.iter().map(|p| p.2).collect();
            let input = TextInput::from_str(&texts, &prompts).map_err(|e| Error::Model(e.to_string()))?;
            let output = self.model.inference(input).map_err(|e| Error::Model(e.to_string()))?;
            for spans in &output.spans {
                for s in spans {
                    let (block, at, text) = batch[s.sequence()];
                    let (a, b) = s.offsets();
                    // Offsets are bytes of the chunk (checked in the spike);
                    // a span that does not land is not stored.
                    if text.get(a..b) != Some(s.text()) {
                        continue;
                    }
                    let Some(label) = labels.iter().find(|l| l.prompt == s.class()) else { continue };
                    out.push(Mention {
                        chapter_index,
                        block_id: blocks[block].anchor_id.clone(),
                        start: (at + a) as i64,
                        end: (at + b) as i64,
                        text: s.text().to_string(),
                        label: label.key.to_string(),
                        probability: f64::from(s.probability()),
                    });
                }
            }
        }
        Ok(out)
    }
}

/// `text` cut at sentence ends into trimmed chunks of at most `max_words`
/// words, each with its byte offset in `text`. A sentence longer than that
/// is cut between words.
pub fn chunks(text: &str, max_words: usize) -> Vec<(usize, &str)> {
    fn push<'t>(out: &mut Vec<(usize, &'t str)>, text: &'t str, a: usize, b: usize) {
        let s = &text[a..b];
        let lead = s.len() - s.trim_start().len();
        let t = s.trim();
        if !t.is_empty() {
            out.push((a + lead, t));
        }
    }
    let mut out = Vec::new();
    let (mut start, mut pos, mut words) = (0, 0, 0);
    for piece in pieces(text, max_words) {
        let w = piece.split_whitespace().count();
        if words > 0 && words + w > max_words {
            push(&mut out, text, start, pos);
            start = pos;
            words = 0;
        }
        words += w;
        pos += piece.len();
    }
    push(&mut out, text, start, pos);
    out
}

/// Sentences, each cut between words when it alone passes `max_words`.
/// Together they are exactly `text`.
fn pieces(text: &str, max_words: usize) -> Vec<&str> {
    let mut out = Vec::new();
    for sentence in text.split_inclusive(['.', '?', '!']) {
        let mut rest = sentence;
        loop {
            let cut = rest
                .split_word_bound_after(max_words)
                .filter(|&c| c < rest.len());
            match cut {
                Some(c) => {
                    out.push(&rest[..c]);
                    rest = &rest[c..];
                }
                None => {
                    out.push(rest);
                    break;
                }
            }
        }
    }
    out
}

trait WordBound {
    /// The byte where word `n + 1` starts, if there is one.
    fn split_word_bound_after(&self, n: usize) -> Option<usize>;
}

impl WordBound for str {
    fn split_word_bound_after(&self, n: usize) -> Option<usize> {
        let mut words = 0;
        let mut in_word = false;
        for (i, c) in self.char_indices() {
            if c.is_whitespace() {
                in_word = false;
            } else if !in_word {
                if words == n {
                    return Some(i);
                }
                in_word = true;
                words += 1;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rebuilt(text: &str, max: usize) -> Vec<String> {
        chunks(text, max)
            .into_iter()
            .map(|(at, t)| {
                assert_eq!(&text[at..at + t.len()], t, "offset must point at the chunk");
                t.to_string()
            })
            .collect()
    }

    #[test]
    fn sentences_are_packed_up_to_the_word_limit() {
        let text = " Uno dos. Tres cuatro. Cinco seis siete. ";
        assert_eq!(rebuilt(text, 4), vec!["Uno dos. Tres cuatro.", "Cinco seis siete."]);
    }

    #[test]
    fn a_long_sentence_is_cut_between_words() {
        let text = "Él ñandú árbol corazón canción";
        assert_eq!(rebuilt(text, 2), vec!["Él ñandú", "árbol corazón", "canción"]);
    }

    #[test]
    fn short_text_is_one_chunk_and_blank_text_none() {
        assert_eq!(rebuilt("Lenin habló.", 180), vec!["Lenin habló."]);
        assert!(chunks("   ", 180).is_empty());
    }
}
