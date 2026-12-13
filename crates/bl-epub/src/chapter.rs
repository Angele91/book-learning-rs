//! Layer 2: a spine item becomes the chapter body the reader walks.
//!
//! Same steps as v1's `chapterTextBody`: parse the file, take `<body>` (or the
//! root if there is none), and drop the elements that are never content —
//! `script`, `link`, `style`, `meta`, `base` — wherever they are.

use crate::{
    Result,
    container::{Epub, resolve_from},
    css::{self, Sheet},
    xml::{self, Element},
};

/// How deep `@import` chains are followed (v1's `MAX_IMPORT_DEPTH`).
const MAX_IMPORT_DEPTH: usize = 5;

/// Elements removed from the body before anything walks it (v1's `NON_CONTENT`).
pub const NON_CONTENT: &[&str] = &["script", "link", "style", "meta", "base"];

/// A chapter, parsed and cleaned.
#[derive(Debug, Clone)]
pub struct Chapter {
    pub index: usize,
    pub href: String,
    /// The `<body>` element (or the document root when there is no body).
    pub body: Element,
    /// The whole document, for what lives in `<head>` (stylesheets).
    pub root: Element,
}

/// The `<body>` a browser's `document.body` would return: the first `body`
/// child of an `html` root.
fn body_of(root: &Element) -> Option<&Element> {
    if root.local_name() != "html" {
        return None;
    }
    root.elements().find(|e| e.local_name() == "body")
}

/// The body the reader walks: `<body>` (or the root), without [`NON_CONTENT`].
pub fn clean_body(root: &Element) -> Element {
    let mut body = body_of(root).unwrap_or(root).clone();
    body.remove_descendants(NON_CONTENT);
    body
}

impl Epub {
    /// The chapter's own stylesheets, in v1's order: every
    /// `<link rel="stylesheet">`, then every `<style>`, each with its
    /// `@import`s spliced in before it. A sheet missing from the ZIP is skipped.
    pub fn chapter_sheets(&self, chapter: &Chapter) -> Vec<Sheet> {
        let mut out = Vec::new();
        for link in chapter.root.descendants() {
            if link.local_name() != "link" {
                continue;
            }
            let is_sheet = link
                .attr("rel")
                .is_some_and(|r| r.split_whitespace().any(|x| x.eq_ignore_ascii_case("stylesheet")));
            if let (true, Some(href)) = (is_sheet, link.attr("href")) {
                let path = resolve_from(&chapter.href, href);
                if let Ok(text) = self.text(&path) {
                    self.with_imports(&text, &path, &mut vec![path.clone()], 0, &mut out);
                }
            }
        }
        for style in chapter.root.descendants() {
            if style.local_name() == "style" {
                let text = style.text_content();
                self.with_imports(&text, &chapter.href, &mut vec![chapter.href.clone()], 0, &mut out);
            }
        }
        out
    }

    fn with_imports(
        &self,
        text: &str,
        path: &str,
        seen: &mut Vec<String>,
        depth: usize,
        out: &mut Vec<Sheet>,
    ) {
        let sheet = css::parse(text);
        if depth < MAX_IMPORT_DEPTH {
            for import in &sheet.imports {
                let target = resolve_from(path, import);
                if seen.contains(&target) {
                    continue;
                }
                seen.push(target.clone());
                if let Ok(imported) = self.text(&target) {
                    self.with_imports(&imported, &target, seen, depth + 1, out);
                }
            }
        }
        out.push(sheet);
    }

    pub fn chapter(&self, index: usize) -> Result<Chapter> {
        let item = self
            .spine
            .get(index)
            .ok_or_else(|| crate::Error::Missing(format!("chapter {index}")))?;
        let root = xml::parse(&self.text(&item.href)?)?;
        let body = clean_body(&root);
        Ok(Chapter {
            index,
            href: item.href.clone(),
            body,
            root,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anchors::blocks;

    #[test]
    fn non_content_is_removed_before_numbering() {
        let root = xml::parse(
            "<html><head><title>t</title></head><body><style>p{}</style><p>a</p>\
             <div><script>x()</script><p>b</p></div><link/><p>c</p></body></html>",
        )
        .unwrap();
        let body = clean_body(&root);
        let paths: Vec<_> = blocks(&body).into_iter().map(|b| b.path).collect();
        // Without stripping, style/script/link would take slots: 1, 2.1, 4.
        assert_eq!(paths, vec!["0", "1.0", "2"]);
    }

    #[test]
    fn a_document_without_body_uses_its_root() {
        let root = xml::parse("<section><p>x</p></section>").unwrap();
        assert_eq!(clean_body(&root).name, "section");
    }
}
