//! What the book says just before an idea's sentence: the hint `p` shows in
//! study. It puts the reader back where they were without giving the idea
//! away (the idea's own sentence would be the answer).

use bl_epub::Block;

/// Enough to remember the place; more is reading the chapter again.
const MAX_WORDS: usize = 70;
const ENOUGH_WORDS: usize = 25;

/// The text before `quote` (which starts in block `anchor`): first what
/// precedes it in its own paragraph, then whole paragraphs back until there
/// is enough. Long text is cut from its start. None when the idea opens the
/// chapter.
pub fn before(blocks: &[Block], anchor: &str, quote: &str) -> Option<String> {
    let at = blocks.iter().position(|b| b.anchor_id == anchor)?;
    let mut parts: Vec<String> = Vec::new();
    // The quote's first words, to find where it starts within its paragraph.
    let opening: String = quote.trim().trim_start_matches(['«', '"', '“']).split_whitespace().take(4).collect::<Vec<_>>().join(" ");
    let own = &blocks[at].text;
    if !opening.is_empty()
        && let Some(i) = own.find(&opening)
    {
        let head = own[..i].trim();
        if !head.is_empty() {
            parts.push(head.to_string());
        }
    }
    let mut words: usize = parts.iter().map(|p| p.split_whitespace().count()).sum();
    for b in blocks[..at].iter().rev() {
        if words >= ENOUGH_WORDS {
            break;
        }
        let t = b.text.trim();
        if t.is_empty() {
            continue;
        }
        words += t.split_whitespace().count();
        parts.insert(0, t.to_string());
    }
    if parts.is_empty() {
        return None;
    }
    let all: Vec<&str> = parts.iter().flat_map(|p| p.split_whitespace()).collect();
    let text = if all.len() > MAX_WORDS { format!("…{}", all[all.len() - MAX_WORDS..].join(" ")) } else { parts.join(" ") };
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(id: &str, text: &str) -> Block {
        Block { anchor_id: id.into(), path: String::new(), text: text.into() }
    }

    #[test]
    fn the_text_before_the_idea_and_never_the_idea() {
        let blocks = vec![
            block("b0001", "Capítulo doce."),
            block("b0002", "Schwab dirigía una fábrica que no rendía. Probó con órdenes y no sirvió."),
            block("b0003", "Entonces escribió un número en el suelo. La oportunidad de destacarse es lo que atrae."),
        ];
        let t = before(&blocks, "b0003", "La oportunidad de destacarse es lo que atrae.").unwrap();
        assert!(t.ends_with("Entonces escribió un número en el suelo."), "{t}");
        assert!(t.contains("Schwab dirigía"));
        assert!(!t.contains("oportunidad"), "the idea's sentence is the answer: {t}");
    }

    #[test]
    fn nothing_before_the_first_paragraph_and_long_text_is_cut() {
        let blocks = vec![block("b0001", "La idea abre el capítulo.")];
        assert_eq!(before(&blocks, "b0001", "La idea abre el capítulo."), None);
        let long = "palabra ".repeat(200);
        let blocks = vec![block("b0001", &long), block("b0002", "La idea.")];
        let t = before(&blocks, "b0002", "La idea.").unwrap();
        assert!(t.starts_with('…'));
        assert_eq!(t.split_whitespace().count(), MAX_WORDS);
    }
}
