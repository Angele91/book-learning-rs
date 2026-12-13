//! Selectors: parsing, specificity and matching, for the subset book and
//! reader sheets use — type, `*`, `.class`, `#id`, `[attr]`, `[attr=v]`,
//! `[attr~=v]`, `:first-child`, `:first-of-type`, `:last-child`, and the four
//! combinators. Anything else (`:hover`, `::before`, `:not(…)`) makes the
//! selector match nothing, which is what a reader that draws no generated
//! content and has no hover state should do with it.
//!
//! Every selector is **scoped** to the chapter body the way v1 scoped it
//! (`epub/css.ts`, `scopeSelector`): `sel` becomes "a descendant of the body
//! matching `sel`"; a leading `html` or `body` is stripped once, so `body`
//! alone is the body itself, `body > p` is a child of it, and `body.x` matches
//! nothing (v1 welded `.x` onto its own reading surface, which never wore it).

/// A node as the matcher sees it.
pub trait Subject {
    /// Lower-cased local name.
    fn tag(&self) -> &str;
    fn id(&self) -> Option<&str>;
    fn has_class(&self, class: &str) -> bool;
    fn attr(&self, name: &str) -> Option<&str>;
    fn parent(&self) -> Option<Self>
    where
        Self: Sized;
    fn prev_sibling(&self) -> Option<Self>
    where
        Self: Sized;
    fn is_first_child(&self) -> bool;
    fn is_last_child(&self) -> bool;
    fn is_first_of_type(&self) -> bool;
    /// Whether this is the scope root (the chapter body).
    fn is_root(&self) -> bool;
}

#[derive(Debug, Clone, PartialEq)]
enum Simple {
    Tag(String),
    Class(String),
    Id(String),
    Attr(String, AttrOp),
    FirstChild,
    LastChild,
    FirstOfType,
}

#[derive(Debug, Clone, PartialEq)]
enum AttrOp {
    Exists,
    Equals(String),
    Includes(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Combinator {
    Descendant,
    Child,
    Adjacent,
    Sibling,
}

#[derive(Debug, Clone, PartialEq)]
enum Compound {
    /// The chapter body itself.
    Scope,
    Parts(Vec<Simple>),
}

/// A parsed, scoped selector.
#[derive(Debug, Clone, PartialEq)]
pub struct Selector {
    /// Right to left: the subject first, then each step outward with the
    /// combinator that links it to the previous one.
    steps: Vec<(Compound, Combinator)>,
    /// (ids, classes + attributes + pseudo-classes, types). The scope adds the
    /// same to every selector, so it is left out.
    pub specificity: (u32, u32, u32),
    /// `body`/`html` alone: the declarations land on the reading surface.
    pub targets_root: bool,
    never: bool,
}

impl Selector {
    pub fn parse(text: &str) -> Selector {
        let never = || Selector {
            steps: Vec::new(),
            specificity: (0, 0, 0),
            targets_root: false,
            never: true,
        };
        let text = text.trim();
        // v1: `sel.replace(/^(html|body)\b/i, '')`, once.
        let lower = text.to_ascii_lowercase();
        let mut rest = text;
        let mut named_root = false;
        for root in ["html", "body"] {
            if lower.starts_with(root) {
                let after = &text[root.len()..];
                let boundary = after
                    .chars()
                    .next()
                    .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                if boundary {
                    rest = after;
                    named_root = true;
                }
                break;
            }
        }
        let rewritten = rest.trim();
        if named_root && rewritten.is_empty() {
            return Selector {
                steps: vec![(Compound::Scope, Combinator::Descendant)],
                specificity: (0, 0, 0),
                targets_root: true,
                never: false,
            };
        }
        if named_root && rewritten.starts_with(['.', '#', ':', '[']) {
            return never();
        }

        // Tokenise the remainder into compounds and combinators.
        let Some(mut left_to_right) = tokenize(rewritten) else {
            return never();
        };
        // `.epub-content <rest>`: the scope, then the rest. If the rest starts
        // with a combinator (`> p` from `body > p`), that links it to the scope.
        let first_link = match left_to_right.first() {
            Some(Token::Comb(c)) => {
                let c = *c;
                left_to_right.remove(0);
                c
            }
            _ => Combinator::Descendant,
        };
        let mut compounds: Vec<(Compound, Combinator)> = vec![(Compound::Scope, first_link)];
        let mut pending = Combinator::Descendant;
        let mut spec = (0, 0, 0);
        for tok in left_to_right {
            match tok {
                Token::Comb(c) => pending = c,
                Token::Compound(parts) => {
                    for p in &parts {
                        match p {
                            Simple::Id(_) => spec.0 += 1,
                            Simple::Tag(t) if t != "*" => spec.2 += 1,
                            Simple::Tag(_) => {}
                            _ => spec.1 += 1,
                        }
                    }
                    // The combinator stored with a compound links it to the
                    // compound on its LEFT.
                    let link = if compounds.len() == 1 { first_link } else { pending };
                    compounds.push((Compound::Parts(parts), link));
                    pending = Combinator::Descendant;
                }
            }
        }
        if compounds.len() == 1 {
            return never();
        }
        // Store right to left, each step with the combinator to its left.
        compounds.reverse();
        Selector {
            steps: compounds,
            specificity: spec,
            targets_root: false,
            never: false,
        }
    }

    pub fn matches<S: Subject + Clone>(&self, el: &S) -> bool {
        if self.never {
            return false;
        }
        if self.targets_root {
            return el.is_root();
        }
        // The subject is never the scope itself.
        if el.is_root() {
            return false;
        }
        match_from(&self.steps, 0, el)
    }
}

fn match_compound<S: Subject>(c: &Compound, el: &S) -> bool {
    match c {
        Compound::Scope => el.is_root(),
        Compound::Parts(parts) => {
            !el.is_root()
                && parts.iter().all(|p| match p {
                    Simple::Tag(t) => t == "*" || el.tag() == t,
                    Simple::Class(c) => el.has_class(c),
                    Simple::Id(id) => el.id() == Some(id.as_str()),
                    Simple::Attr(name, op) => match (el.attr(name), op) {
                        (None, _) => false,
                        (Some(_), AttrOp::Exists) => true,
                        (Some(v), AttrOp::Equals(w)) => v == w,
                        (Some(v), AttrOp::Includes(w)) => v.split_whitespace().any(|x| x == w),
                    },
                    Simple::FirstChild => el.is_first_child(),
                    Simple::LastChild => el.is_last_child(),
                    Simple::FirstOfType => el.is_first_of_type(),
                })
        }
    }
}

fn match_from<S: Subject + Clone>(steps: &[(Compound, Combinator)], i: usize, el: &S) -> bool {
    let (compound, link) = &steps[i];
    if !match_compound(compound, el) {
        return false;
    }
    if i + 1 == steps.len() {
        return true;
    }
    match link {
        Combinator::Child => el.parent().is_some_and(|p| match_from(steps, i + 1, &p)),
        Combinator::Descendant => {
            let mut cur = el.parent();
            while let Some(p) = cur {
                if match_from(steps, i + 1, &p) {
                    return true;
                }
                cur = p.parent();
            }
            false
        }
        Combinator::Adjacent => el
            .prev_sibling()
            .is_some_and(|s| match_from(steps, i + 1, &s)),
        Combinator::Sibling => {
            let mut cur = el.prev_sibling();
            while let Some(s) = cur {
                if match_from(steps, i + 1, &s) {
                    return true;
                }
                cur = s.prev_sibling();
            }
            false
        }
    }
}

enum Token {
    Compound(Vec<Simple>),
    Comb(Combinator),
}

fn ident_end(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == b'-' || s[i] == b'_' || s[i] >= 0x80 || s[i] == b'\\') {
        if s[i] == b'\\' {
            i += 1;
        }
        i += 1;
    }
    i.min(s.len())
}

fn tokenize(text: &str) -> Option<Vec<Token>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut parts: Vec<Simple> = Vec::new();
    let mut saw_space = false;
    let flush = |parts: &mut Vec<Simple>, out: &mut Vec<Token>| {
        if !parts.is_empty() {
            out.push(Token::Compound(std::mem::take(parts)));
        }
    };
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            saw_space = true;
            i += 1;
            continue;
        }
        if matches!(c, b'>' | b'+' | b'~') {
            flush(&mut parts, &mut out);
            out.push(Token::Comb(match c {
                b'>' => Combinator::Child,
                b'+' => Combinator::Adjacent,
                _ => Combinator::Sibling,
            }));
            saw_space = false;
            i += 1;
            continue;
        }
        if saw_space && !parts.is_empty() {
            flush(&mut parts, &mut out);
            out.push(Token::Comb(Combinator::Descendant));
        }
        saw_space = false;
        match c {
            b'.' | b'#' => {
                let end = ident_end(b, i + 1);
                if end == i + 1 {
                    return None;
                }
                let name = text[i + 1..end].replace('\\', "");
                parts.push(if c == b'.' {
                    Simple::Class(name)
                } else {
                    Simple::Id(name)
                });
                i = end;
            }
            b'*' => {
                parts.push(Simple::Tag("*".into()));
                i += 1;
            }
            b'[' => {
                let close = text[i..].find(']')? + i;
                let inner = &text[i + 1..close];
                let attr = if let Some((n, v)) = inner.split_once("~=") {
                    Simple::Attr(n.trim().to_ascii_lowercase(), AttrOp::Includes(unquote(v)))
                } else if let Some((n, v)) = inner.split_once('=') {
                    if n.ends_with(['^', '$', '*', '|']) {
                        return None;
                    }
                    Simple::Attr(n.trim().to_ascii_lowercase(), AttrOp::Equals(unquote(v)))
                } else {
                    Simple::Attr(inner.trim().to_ascii_lowercase(), AttrOp::Exists)
                };
                parts.push(attr);
                i = close + 1;
            }
            b':' => {
                if b.get(i + 1) == Some(&b':') {
                    return None; // pseudo-element
                }
                let end = ident_end(b, i + 1);
                let name = text[i + 1..end].to_ascii_lowercase();
                if b.get(end) == Some(&b'(') {
                    return None; // :not(), :nth-child()…
                }
                parts.push(match name.as_str() {
                    "first-child" => Simple::FirstChild,
                    "last-child" => Simple::LastChild,
                    "first-of-type" => Simple::FirstOfType,
                    _ => return None,
                });
                i = end;
            }
            c if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 => {
                let end = ident_end(b, i);
                // `epub|switch` and other namespaced types: unsupported.
                if b.get(end) == Some(&b'|') {
                    return None;
                }
                parts.push(Simple::Tag(text[i..end].to_ascii_lowercase()));
                i = end;
            }
            _ => return None,
        }
    }
    flush(&mut parts, &mut out);
    if matches!(out.last(), Some(Token::Comb(_))) {
        return None;
    }
    Some(out)
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    let v = v.strip_suffix(" i").unwrap_or(v).trim();
    v.trim_matches(|c| c == '"' || c == '\'').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny tree for tests: (tag, classes, parent, previous sibling).
    #[derive(Clone)]
    struct T<'a> {
        nodes: &'a [(&'a str, &'a str, Option<usize>, Option<usize>)],
        i: usize,
    }
    impl Subject for T<'_> {
        fn tag(&self) -> &str {
            self.nodes[self.i].0
        }
        fn id(&self) -> Option<&str> {
            None
        }
        fn has_class(&self, c: &str) -> bool {
            self.nodes[self.i].1.split(' ').any(|x| x == c)
        }
        fn attr(&self, _: &str) -> Option<&str> {
            None
        }
        fn parent(&self) -> Option<Self> {
            self.nodes[self.i].2.map(|i| T { nodes: self.nodes, i })
        }
        fn prev_sibling(&self) -> Option<Self> {
            self.nodes[self.i].3.map(|i| T { nodes: self.nodes, i })
        }
        fn is_first_child(&self) -> bool {
            self.nodes[self.i].3.is_none()
        }
        fn is_last_child(&self) -> bool {
            false
        }
        fn is_first_of_type(&self) -> bool {
            let mut cur = self.prev_sibling();
            while let Some(s) = cur {
                if s.tag() == self.tag() {
                    return false;
                }
                cur = s.prev_sibling();
            }
            true
        }
        fn is_root(&self) -> bool {
            self.i == 0
        }
    }

    // body > [h1, p.a, div > p]
    const TREE: &[(&str, &str, Option<usize>, Option<usize>)] = &[
        ("body", "", None, None),
        ("h1", "", Some(0), None),
        ("p", "a", Some(0), Some(1)),
        ("div", "", Some(0), Some(2)),
        ("p", "", Some(3), None),
    ];
    fn m(sel: &str, i: usize) -> bool {
        Selector::parse(sel).matches(&T { nodes: TREE, i })
    }

    #[test]
    fn types_classes_and_combinators() {
        assert!(m("p", 2) && m("p", 4));
        assert!(m(".a", 2) && !m(".a", 4));
        assert!(m("div p", 4) && !m("div p", 2));
        assert!(m("div > p", 4));
        assert!(m("h1 + p", 2) && !m("h1 + p", 4));
        assert!(m("h1 ~ div", 3));
        assert!(m("p:first-of-type", 2) && m("p:first-of-type", 4));
        assert!(m("p:first-child", 4) && !m("p:first-child", 2));
    }

    #[test]
    fn scoping_follows_v1() {
        assert!(m("body", 0), "body alone is the surface");
        assert!(!m("p", 0) && !m("body", 2));
        assert!(m("body > p", 2) && !m("body > p", 4));
        assert!(m("body p", 4));
        assert!(!m("body.x", 0), "welded class never matches");
        assert!(!m("html body p", 2), "only one root name is stripped");
        assert!(!m("bodyx", 0));
    }

    #[test]
    fn unsupported_selectors_match_nothing() {
        assert!(!m("p::before", 2));
        assert!(!m("p:hover", 2));
        assert!(!m("p:not(.a)", 4));
    }

    #[test]
    fn specificity() {
        assert_eq!(Selector::parse("p").specificity, (0, 0, 1));
        assert_eq!(Selector::parse("div p.a").specificity, (0, 1, 2));
        assert_eq!(Selector::parse("#x .y:first-child").specificity, (1, 2, 0));
    }
}
