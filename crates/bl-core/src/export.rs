//! A book's highlights and notes as Markdown.

use std::fmt::Write;

/// One highlight as it is written out.
pub struct Quote {
    pub chapter_name: String,
    pub text: String,
    pub note: Option<String>,
    /// From 1, in its chapter.
    pub page: usize,
}

/// The document for `quotes`, which come in reading order; consecutive ones
/// of the same chapter share its heading.
pub fn markdown(title: &str, author: Option<&str>, quotes: &[Quote]) -> String {
    let mut out = format!("# {title}\n");
    if let Some(author) = author {
        let _ = write!(out, "{author} · ");
    }
    let _ = writeln!(out, "{} subrayado{}", quotes.len(), if quotes.len() == 1 { "" } else { "s" });
    let mut chapter = None;
    for q in quotes {
        if chapter != Some(&q.chapter_name) {
            chapter = Some(&q.chapter_name);
            let _ = write!(out, "\n## {}\n", q.chapter_name);
        }
        if !q.text.is_empty() {
            out.push('\n');
            for line in q.text.lines() {
                let _ = writeln!(out, "{}", format!("> {line}").trim_end());
            }
        }
        if let Some(note) = &q.note {
            let _ = write!(out, "\nNota: {note}\n");
        }
        let _ = write!(out, "\np. {}\n", q.page);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(chapter: &str, text: &str, note: Option<&str>, page: usize) -> Quote {
        Quote { chapter_name: chapter.into(), text: text.into(), note: note.map(Into::into), page }
    }

    #[test]
    fn highlights_are_grouped_by_chapter_with_notes_and_pages() {
        let quotes = [
            quote("Capítulo primero", "En un lugar de la Mancha…", None, 1),
            quote("Capítulo primero", "Uno.\n\nDos.", Some("la lectura"), 3),
            quote("Capítulo VIII", "", Some("solo nota"), 58),
        ];
        assert_eq!(
            markdown("Don Quijote", Some("Cervantes"), &quotes),
            "# Don Quijote\nCervantes · 3 subrayados\n\
             \n## Capítulo primero\n\
             \n> En un lugar de la Mancha…\n\np. 1\n\
             \n> Uno.\n>\n> Dos.\n\nNota: la lectura\n\np. 3\n\
             \n## Capítulo VIII\n\
             \nNota: solo nota\n\np. 58\n"
        );
        assert!(markdown("T", None, &quotes[..1]).starts_with("# T\n1 subrayado\n"));
    }
}
