//! A small DOM for XHTML chapters, shaped like the one a browser's XML parser
//! builds — because v1's anchors were numbered over that DOM, and this app has to
//! reproduce them exactly.
//!
//! What that means in practice:
//!
//! - Line ends are normalised (`\r\n` and lone `\r` become `\n`) before
//!   anything else, as XML 1.0 §2.11 requires and browsers do.
//! - Text and entity references next to each other form **one** text node;
//!   a comment, CDATA section or processing instruction between two runs of
//!   text keeps them as **two** text nodes, as in the browser. Those nodes are
//!   kept as [`Node::Other`]: they are never counted in a path and never
//!   contribute text, but they do separate text nodes.
//! - Named entities resolve against the XHTML set (`&nbsp;` and friends).
//! - Element names keep their qualified form (`epub:switch`), like `tagName`.
//!
//! Tokenising is quick-xml's; the tree and every rule above are ours.

use quick_xml::{Reader, events::Event};

use crate::{Error, Result, entities};

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Element(Element),
    Text(String),
    /// Comment, CDATA, processing instruction: present, never counted.
    Other,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Element {
    /// Qualified name as written (`p`, `epub:switch`).
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Element {
    /// The part after any prefix, as CSS type selectors and `localName` see it.
    pub fn local_name(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or(&self.name)
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            _ => None,
        })
    }

    pub fn elements_mut(&mut self) -> impl Iterator<Item = &mut Element> {
        self.children.iter_mut().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            _ => None,
        })
    }

    /// First descendant (depth-first, document order) matching `pred`.
    pub fn find(&self, pred: &impl Fn(&Element) -> bool) -> Option<&Element> {
        for child in self.elements() {
            if pred(child) {
                return Some(child);
            }
            if let Some(found) = child.find(pred) {
                return Some(found);
            }
        }
        None
    }

    /// Whether any descendant matches `pred`.
    pub fn any_descendant(&self, pred: &impl Fn(&Element) -> bool) -> bool {
        self.find(pred).is_some()
    }

    /// Every descendant, depth-first, in document order.
    pub fn descendants(&self) -> Vec<&Element> {
        let mut out = Vec::new();
        fn go<'a>(e: &'a Element, out: &mut Vec<&'a Element>) {
            for c in e.elements() {
                out.push(c);
                go(c, out);
            }
        }
        go(self, &mut out);
        out
    }

    /// The concatenated text of every descendant text node (`textContent`).
    pub fn text_content(&self) -> String {
        let mut out = String::new();
        fn go(e: &Element, out: &mut String) {
            for c in &e.children {
                match c {
                    Node::Text(t) => out.push_str(t),
                    Node::Element(e) => go(e, out),
                    Node::Other => {}
                }
            }
        }
        go(self, &mut out);
        out
    }

    /// Removes every descendant element whose local name is in `names`,
    /// leaving the nodes around it untouched (two text nodes that were
    /// separated by it stay two, as `Element.remove()` leaves them).
    pub fn remove_descendants(&mut self, names: &[&str]) {
        self.children.retain(|n| match n {
            Node::Element(e) => !names.contains(&e.local_name()),
            _ => true,
        });
        for child in self.elements_mut() {
            child.remove_descendants(names);
        }
    }
}

/// Parses a whole XML document and returns its root element.
pub fn parse(source: &str) -> Result<Element> {
    let source = normalize_eol(source);
    let mut reader = Reader::from_str(&source);
    reader.config_mut().check_end_names = true;

    // The open elements; the bottom one is a synthetic document holder.
    let mut stack: Vec<Element> = vec![Element::default()];
    // Text being accumulated for the current run of text + references.
    let mut text: Option<String> = None;

    fn flush(stack: &mut [Element], text: &mut Option<String>) {
        if let Some(t) = text.take() {
            stack.last_mut().unwrap().children.push(Node::Text(t));
        }
    }

    loop {
        let event = reader
            .read_event()
            .map_err(|e| Error::Xml(format!("{e} at byte {}", reader.error_position())))?;
        match event {
            Event::Start(start) => {
                flush(&mut stack, &mut text);
                stack.push(element_from(&start)?);
            }
            Event::Empty(start) => {
                flush(&mut stack, &mut text);
                let el = element_from(&start)?;
                stack.last_mut().unwrap().children.push(Node::Element(el));
            }
            Event::End(_) => {
                flush(&mut stack, &mut text);
                if stack.len() < 2 {
                    return Err(Error::Xml("unbalanced end tag".into()));
                }
                let done = stack.pop().unwrap();
                stack.last_mut().unwrap().children.push(Node::Element(done));
            }
            Event::Text(t) => {
                let s: &str = &t;
                // Outside the root element only whitespace may appear, and the
                // DOM keeps none of it.
                if stack.len() > 1 {
                    text.get_or_insert_with(String::new).push_str(s);
                }
            }
            Event::GeneralRef(r) => {
                let name: &str = &r;
                let ch = resolve_reference(name)
                    .ok_or_else(|| Error::Xml(format!("unknown entity &{name};")))?;
                if stack.len() > 1 {
                    text.get_or_insert_with(String::new).push(ch);
                }
            }
            Event::CData(_) | Event::Comment(_) | Event::PI(_) => {
                flush(&mut stack, &mut text);
                if stack.len() > 1 {
                    stack.last_mut().unwrap().children.push(Node::Other);
                }
            }
            Event::Decl(_) | Event::DocType(_) => {}
            Event::Eof => break,
        }
    }
    flush(&mut stack, &mut text);
    if stack.len() != 1 {
        return Err(Error::Xml("unclosed element at end of document".into()));
    }
    let doc = stack.pop().unwrap();
    doc.children
        .into_iter()
        .find_map(|n| match n {
            Node::Element(e) => Some(e),
            _ => None,
        })
        .ok_or_else(|| Error::Xml("no root element".into()))
}

fn element_from(start: &quick_xml::events::BytesStart<'_>) -> Result<Element> {
    let name = start.name().as_ref().to_string();
    let mut attrs = Vec::new();
    for attr in start.attributes() {
        let attr = attr.map_err(|e| Error::Xml(e.to_string()))?;
        let key = attr.key.as_ref().to_string();
        let raw: &str = &attr.value;
        attrs.push((key, unescape(raw)?));
    }
    Ok(Element {
        name,
        attrs,
        children: Vec::new(),
    })
}

/// `#123`, `#x1F`, or a name from the XHTML set.
fn resolve_reference(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(code);
    }
    entities::lookup(name)
}

/// Resolves references inside an attribute value.
pub fn unescape(raw: &str) -> Result<String> {
    if !raw.contains('&') {
        return Ok(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let semi = after
            .find(';')
            .ok_or_else(|| Error::Xml(format!("unterminated reference in {raw:?}")))?;
        let name = &after[..semi];
        out.push(
            resolve_reference(name)
                .ok_or_else(|| Error::Xml(format!("unknown entity &{name};")))?,
        );
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// XML 1.0 §2.11: `\r\n` and lone `\r` both become `\n`.
pub fn normalize_eol(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('\r') {
        return std::borrow::Cow::Borrowed(s);
    }
    std::borrow::Cow::Owned(s.replace("\r\n", "\n").replace('\r', "\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(e: &Element) -> Vec<String> {
        e.children
            .iter()
            .map(|n| match n {
                Node::Element(e) => format!("<{}>", e.name),
                Node::Text(t) => format!("{t:?}"),
                Node::Other => "other".into(),
            })
            .collect()
    }

    #[test]
    fn text_and_references_form_one_node() {
        let root = parse(
            r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "x"><p>a&nbsp;b&amp;&#233;c</p>"#,
        )
        .unwrap();
        assert_eq!(kinds(&root), vec![r#""a\u{a0}b&éc""#]);
    }

    #[test]
    fn comment_and_cdata_split_text_and_are_not_text() {
        let root = parse("<p>a<!-- x -->b<![CDATA[zz]]>c</p>").unwrap();
        assert_eq!(kinds(&root), vec!["\"a\"", "other", "\"b\"", "other", "\"c\""]);
        assert_eq!(root.text_content(), "abc");
    }

    #[test]
    fn whitespace_between_elements_is_kept() {
        let root = parse("<div>\n  <p>x</p>\n</div>").unwrap();
        assert_eq!(kinds(&root), vec!["\"\\n  \"", "<p>", "\"\\n\""]);
    }

    #[test]
    fn crlf_and_cr_become_lf() {
        let root = parse("<p>a\r\nb\rc</p>").unwrap();
        assert_eq!(root.text_content(), "a\nb\nc");
    }

    #[test]
    fn removing_an_element_leaves_two_text_nodes() {
        let mut root = parse("<body>a<script>x</script>b</body>").unwrap();
        root.remove_descendants(&["script"]);
        assert_eq!(kinds(&root), vec!["\"a\"", "\"b\""]);
    }

    #[test]
    fn prefixed_names_keep_the_prefix() {
        let root = parse(r#"<html xmlns:epub="e"><epub:switch/></html>"#).unwrap();
        let child = root.elements().next().unwrap();
        assert_eq!(child.name, "epub:switch");
        assert_eq!(child.local_name(), "switch");
    }

    #[test]
    fn attributes_resolve_references() {
        let root = parse(r#"<a href="x?a=1&amp;b=2" title="a&nbsp;b"/>"#).unwrap();
        assert_eq!(root.attr("href"), Some("x?a=1&b=2"));
        assert_eq!(root.attr("title"), Some("a\u{a0}b"));
    }

    #[test]
    fn malformed_documents_are_errors() {
        assert!(parse("<p><b>x</p>").is_err());
        assert!(parse("<p>x").is_err());
        assert!(parse("<p>&bogus;</p>").is_err());
    }
}
