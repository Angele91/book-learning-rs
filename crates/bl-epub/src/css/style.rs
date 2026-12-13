//! The cascade: three sheets in, one computed style per element out.
//!
//! Sheets, lowest to highest precedence:
//!
//! 1. `ua.css` — the browser defaults v1 relied on.
//! 2. `reader.css` — the reader's own sheet (v1's `reading-surface.css`), with
//!    the reader's settings as `var(--reader-*)`.
//! 3. The book's sheets, **filtered as v1 filtered them** (`epub/css.ts`):
//!    fonts, sizes, line height, colours, backgrounds, breaks, columns,
//!    positioning and overflow are dropped, so the reader's settings always
//!    win; rules aimed at `html`/`body` also lose margins, padding, widths and
//!    alignment.
//!
//! Within that order the usual rules hold: `!important` beats normal, then
//! specificity, then source order. Inheritance and `em` resolution follow CSS.

use std::collections::HashMap;

use super::parser::{Declaration, Sheet, parse};
use super::selector::{Selector, Subject};
use crate::xml::{Element, Node};

// ---------------------------------------------------------------- values

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Display {
    None,
    Block,
    Inline,
    ListItem,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Length {
    Px(f32),
    /// Of the containing block's width; resolved by layout.
    Percent(f32),
    Auto,
}

impl Length {
    pub const ZERO: Length = Length::Px(0.0);
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    Normal,
    /// A multiple of the element's own font size (inherited as the factor).
    Factor(f32),
    Px(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TextAlign {
    Start,
    Left,
    Right,
    Center,
    Justify,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VerticalAlign {
    Baseline,
    Sub,
    Super,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

/// Colour is the theme's: a style only says which of its inks to use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ink {
    Text,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BreakAfter {
    Auto,
    Avoid,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    pub display: Display,
    pub font_family: Vec<String>,
    pub font_size: f32,
    pub font_weight: u16,
    pub italic: bool,
    pub small_caps: bool,
    pub text_transform: TextTransform,
    pub line_height: LineHeight,
    pub text_align: TextAlign,
    pub text_indent: Length,
    pub letter_spacing: f32,
    pub preformatted: bool,
    pub vertical_align: VerticalAlign,
    pub ink: Ink,
    /// Top, right, bottom, left.
    pub margin: [Length; 4],
    pub padding: [Length; 4],
    pub border: [f32; 4],
    pub width: Length,
    pub break_after: BreakAfter,
    pub break_inside_avoid: bool,
}

/// The reader's settings, as the `var(--reader-*)` the reader sheet uses.
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderVars {
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub justify: bool,
}

impl Default for ReaderVars {
    /// v1's settings on 2026-12-09.
    fn default() -> Self {
        ReaderVars {
            font_family: "'Atkinson Hyperlegible', ui-sans-serif, sans-serif".into(),
            font_size: 25.0,
            line_height: 1.48,
            justify: true,
        }
    }
}

const MEDIUM: f32 = 16.0;

impl Style {
    /// The initial values, for the root's parent.
    fn initial() -> Self {
        Style {
            display: Display::Inline,
            font_family: vec!["serif".into()],
            font_size: MEDIUM,
            font_weight: 400,
            italic: false,
            small_caps: false,
            text_transform: TextTransform::None,
            line_height: LineHeight::Normal,
            text_align: TextAlign::Start,
            text_indent: Length::ZERO,
            letter_spacing: 0.0,
            preformatted: false,
            vertical_align: VerticalAlign::Baseline,
            ink: Ink::Text,
            margin: [Length::ZERO; 4],
            padding: [Length::ZERO; 4],
            border: [0.0; 4],
            width: Length::Auto,
            break_after: BreakAfter::Auto,
            break_inside_avoid: false,
        }
    }

    /// A child's starting point: inherited properties copied, the rest reset.
    fn inherit(parent: &Style) -> Self {
        Style {
            font_family: parent.font_family.clone(),
            font_size: parent.font_size,
            font_weight: parent.font_weight,
            italic: parent.italic,
            small_caps: parent.small_caps,
            text_transform: parent.text_transform,
            line_height: parent.line_height,
            text_align: parent.text_align,
            text_indent: parent.text_indent,
            letter_spacing: parent.letter_spacing,
            preformatted: parent.preformatted,
            ink: parent.ink,
            ..Style::initial()
        }
    }

    /// The used line height in px.
    pub fn line_height_px(&self) -> f32 {
        match self.line_height {
            LineHeight::Normal => self.font_size * 1.2,
            LineHeight::Factor(f) => self.font_size * f,
            LineHeight::Px(px) => px,
        }
    }
}

// ---------------------------------------------------------------- sheets

/// Properties a book may not set (v1's `KILLED_PROPS`).
fn killed(prop: &str) -> bool {
    matches!(
        prop,
        "position"
            | "columns"
            | "overflow"
            | "overflow-x"
            | "overflow-y"
            | "zoom"
            | "font-family"
            | "font-size"
            | "line-height"
            | "color"
            | "background"
            | "background-color"
            | "widows"
            | "orphans"
    ) || prop.starts_with("page-break-")
        || prop.starts_with("break-")
        || prop.starts_with("column-")
}

/// Properties a book's `html`/`body` rule may not set (v1's `ROOT_KILLED_PROPS`).
fn root_killed(prop: &str) -> bool {
    matches!(
        prop,
        "margin" | "padding" | "width" | "max-width" | "min-width" | "text-align"
    ) || prop.starts_with("margin-")
        || prop.starts_with("padding-")
}

/// (important, origin, specificity, source order) of a matched declaration.
type Priority = (bool, Origin, (u32, u32, u32), usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    UserAgent = 0,
    Reader = 1,
    Book = 2,
}

struct CompiledRule {
    selectors: Vec<Selector>,
    declarations: Vec<Declaration>,
    origin: Origin,
}

/// Every rule from every sheet, ready to match.
pub struct Cascade {
    rules: Vec<CompiledRule>,
    vars: HashMap<String, String>,
}

impl Cascade {
    /// The two built-in sheets, with the reader's settings.
    pub fn new(reader: &ReaderVars) -> Self {
        let mut vars = HashMap::new();
        vars.insert("--reader-font".into(), reader.font_family.clone());
        vars.insert("--reader-size".into(), format!("{}px", reader.font_size));
        vars.insert("--reader-leading".into(), reader.line_height.to_string());
        vars.insert(
            "--reader-align".into(),
            if reader.justify { "justify" } else { "left" }.into(),
        );
        let mut cascade = Cascade {
            rules: Vec::new(),
            vars,
        };
        cascade.add(&parse(include_str!("ua.css")), Origin::UserAgent);
        cascade.add(&parse(include_str!("reader.css")), Origin::Reader);
        cascade
    }

    /// Appends a sheet. Book sheets are filtered as v1 filtered them.
    pub fn add(&mut self, sheet: &Sheet, origin: Origin) {
        for rule in &sheet.rules {
            let selectors: Vec<Selector> = rule.selectors.iter().map(|s| Selector::parse(s)).collect();
            let all_root = selectors.iter().all(|s| s.targets_root);
            let declarations = rule
                .declarations
                .iter()
                .filter(|d| {
                    origin != Origin::Book
                        || !(killed(&d.property) || (all_root && root_killed(&d.property)))
                })
                .cloned()
                .collect();
            self.rules.push(CompiledRule {
                selectors,
                declarations,
                origin,
            });
        }
    }

    /// `var(--x)` / `var(--x, fallback)` replaced from the reader's settings.
    fn substitute(&self, value: &str) -> String {
        let mut out = value.to_string();
        while let Some(start) = out.find("var(") {
            let Some(len) = out[start..].find(')') else { break };
            let inner = &out[start + 4..start + len];
            let (name, fallback) = inner
                .split_once(',')
                .map_or((inner.trim(), None), |(n, f)| (n.trim(), Some(f.trim())));
            let replacement = match (self.vars.get(name), fallback) {
                (Some(v), _) => v.clone(),
                (None, Some(f)) => f.to_string(),
                // Colour roles survive as a marker the ink parser reads.
                (None, None) => format!("role:{name}"),
            };
            out.replace_range(start..start + len + 1, &replacement);
        }
        out
    }
}

// ---------------------------------------------------------------- tree

/// An element with its computed style, and its children.
#[derive(Debug, Clone)]
pub struct StyledElement<'a> {
    pub element: &'a Element,
    pub style: Style,
    pub children: Vec<StyledNode<'a>>,
}

#[derive(Debug, Clone)]
pub enum StyledNode<'a> {
    Element(StyledElement<'a>),
    Text(&'a str),
}

/// The arena the matcher walks: one entry per element, with the links
/// selectors need.
struct Arena<'a> {
    nodes: Vec<ArenaNode<'a>>,
}

struct ArenaNode<'a> {
    el: &'a Element,
    tag: String,
    parent: Option<usize>,
    prev: Option<usize>,
    first_child: bool,
    last_child: bool,
    first_of_type: bool,
}

impl<'a> Arena<'a> {
    fn build(root: &'a Element) -> Self {
        let mut nodes = vec![ArenaNode {
            el: root,
            tag: root.local_name().to_ascii_lowercase(),
            parent: None,
            prev: None,
            first_child: true,
            last_child: true,
            first_of_type: true,
        }];
        fn go<'a>(nodes: &mut Vec<ArenaNode<'a>>, at: usize, el: &'a Element) {
            let kids: Vec<&Element> = el.elements().collect();
            let mut prev = None;
            let mut seen: Vec<String> = Vec::new();
            let mut ids = Vec::new();
            for (k, child) in kids.iter().enumerate() {
                let tag = child.local_name().to_ascii_lowercase();
                let first_of_type = !seen.contains(&tag);
                seen.push(tag.clone());
                nodes.push(ArenaNode {
                    el: child,
                    tag,
                    parent: Some(at),
                    prev,
                    first_child: k == 0,
                    last_child: k + 1 == kids.len(),
                    first_of_type,
                });
                prev = Some(nodes.len() - 1);
                ids.push(nodes.len() - 1);
            }
            for (child, id) in kids.into_iter().zip(ids) {
                go(nodes, id, child);
            }
        }
        go(&mut nodes, 0, root);
        Arena { nodes }
    }
}

#[derive(Clone)]
struct At<'r, 'a> {
    arena: &'r Arena<'a>,
    i: usize,
}

impl Subject for At<'_, '_> {
    fn tag(&self) -> &str {
        &self.arena.nodes[self.i].tag
    }
    fn id(&self) -> Option<&str> {
        self.arena.nodes[self.i].el.attr("id")
    }
    fn has_class(&self, class: &str) -> bool {
        self.arena.nodes[self.i]
            .el
            .attr("class")
            .is_some_and(|c| c.split_whitespace().any(|x| x == class))
    }
    fn attr(&self, name: &str) -> Option<&str> {
        self.arena.nodes[self.i].el.attr(name)
    }
    fn parent(&self) -> Option<Self> {
        self.arena.nodes[self.i].parent.map(|i| At { arena: self.arena, i })
    }
    fn prev_sibling(&self) -> Option<Self> {
        self.arena.nodes[self.i].prev.map(|i| At { arena: self.arena, i })
    }
    fn is_first_child(&self) -> bool {
        self.arena.nodes[self.i].first_child
    }
    fn is_last_child(&self) -> bool {
        self.arena.nodes[self.i].last_child
    }
    fn is_first_of_type(&self) -> bool {
        self.arena.nodes[self.i].first_of_type
    }
    fn is_root(&self) -> bool {
        self.i == 0
    }
}

impl Cascade {
    /// Styles `body` and everything in it.
    pub fn style<'a>(&self, body: &'a Element) -> StyledElement<'a> {
        let arena = Arena::build(body);
        let root_font = self
            .vars
            .get("--reader-size")
            .and_then(|v| v.strip_suffix("px"))
            .and_then(|v| v.parse().ok())
            .unwrap_or(MEDIUM);
        self.style_element(&arena, 0, body, &Style::initial(), root_font)
    }

    fn style_element<'a>(
        &self,
        arena: &Arena<'a>,
        index: usize,
        el: &'a Element,
        parent: &Style,
        root_font: f32,
    ) -> StyledElement<'a> {
        let style = self.compute(arena, index, parent, root_font);
        let mut ids = child_indices(arena, index).into_iter();
        let mut children = Vec::new();
        for node in &el.children {
            match node {
                Node::Text(t) => children.push(StyledNode::Text(t)),
                Node::Element(child) => {
                    let id = ids.next().expect("arena and tree agree");
                    children.push(StyledNode::Element(
                        self.style_element(arena, id, child, &style, root_font),
                    ));
                }
                Node::Other => {}
            }
        }
        StyledElement {
            element: el,
            style,
            children,
        }
    }

    fn compute(&self, arena: &Arena<'_>, i: usize, parent: &Style, root_font: f32) -> Style {
        let subject = At { arena, i };
        // (important, origin, specificity, order) → declaration.
        let mut matched: Vec<(Priority, &Declaration)> = Vec::new();
        let mut order = 0;
        for rule in &self.rules {
            let best = rule
                .selectors
                .iter()
                .filter(|s| s.matches(&subject))
                .map(|s| s.specificity)
                .max();
            if let Some(spec) = best {
                for d in &rule.declarations {
                    matched.push(((d.important, rule.origin, spec, order), d));
                    order += 1;
                }
            } else {
                order += rule.declarations.len();
            }
        }
        // Author origins (reader + book) are one origin in v1: the reader's
        // sheet and the book's both sat in the page. Only UA sits below.
        matched.sort_by(|a, b| {
            let ka = (a.0.0, a.0.1 != Origin::UserAgent, a.0.2, a.0.3);
            let kb = (b.0.0, b.0.1 != Origin::UserAgent, b.0.2, b.0.3);
            ka.cmp(&kb)
        });

        let mut style = Style::inherit(parent);
        // font-size first: every other `em` on this element depends on it.
        for (_, d) in matched.iter().filter(|(_, d)| d.property == "font-size") {
            let v = self.substitute(&d.value);
            if let Some(size) = font_size(&v, parent.font_size, root_font) {
                style.font_size = size;
            }
        }
        for (_, d) in matched.iter().filter(|(_, d)| d.property != "font-size") {
            let v = self.substitute(&d.value);
            apply(&mut style, &d.property, &v, root_font);
        }
        style
    }
}

/// Arena ids of the direct children of `i`, in order.
fn child_indices(arena: &Arena<'_>, i: usize) -> Vec<usize> {
    arena
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.parent == Some(i))
        .map(|(k, _)| k)
        .collect()
}

// ---------------------------------------------------------------- parsing values

fn number(s: &str) -> Option<f32> {
    s.trim().parse().ok()
}

/// A length in px, `em` against `em_base`, or a percentage left for layout.
fn length(s: &str, em_base: f32, root_font: f32) -> Option<Length> {
    let s = s.trim().to_ascii_lowercase();
    if s == "auto" {
        return Some(Length::Auto);
    }
    if s == "0" {
        return Some(Length::ZERO);
    }
    let units: [(&str, f32); 7] = [
        ("rem", root_font),
        ("em", em_base),
        ("ex", em_base * 0.5),
        ("px", 1.0),
        ("pt", 4.0 / 3.0),
        ("pc", 16.0),
        ("in", 96.0),
    ];
    if let Some(p) = s.strip_suffix('%') {
        return number(p).map(Length::Percent);
    }
    for (unit, factor) in units {
        if let Some(n) = s.strip_suffix(unit) {
            return number(n).map(|n| Length::Px(n * factor));
        }
    }
    if let Some(n) = s.strip_suffix("cm") {
        return number(n).map(|n| Length::Px(n * 96.0 / 2.54));
    }
    if let Some(n) = s.strip_suffix("mm") {
        return number(n).map(|n| Length::Px(n * 96.0 / 25.4));
    }
    None
}

fn font_size(v: &str, parent: f32, root: f32) -> Option<f32> {
    let v = v.trim().to_ascii_lowercase();
    let keyword = match v.as_str() {
        "xx-small" => Some(MEDIUM * 0.6),
        "x-small" => Some(MEDIUM * 0.75),
        "small" => Some(MEDIUM * 0.89),
        "medium" => Some(MEDIUM),
        "large" => Some(MEDIUM * 1.2),
        "x-large" => Some(MEDIUM * 1.5),
        "xx-large" => Some(MEDIUM * 2.0),
        "smaller" => Some(parent / 1.2),
        "larger" => Some(parent * 1.2),
        _ => None,
    };
    if keyword.is_some() {
        return keyword;
    }
    match length(&v, parent, root)? {
        Length::Px(px) => Some(px),
        Length::Percent(p) => Some(parent * p / 100.0),
        Length::Auto => None,
    }
}

/// `1`, `1 2`, `1 2 3`, `1 2 3 4` → top, right, bottom, left.
fn four(v: &str, em: f32, root: f32) -> Option<[Length; 4]> {
    let parts: Vec<Length> = v
        .split_whitespace()
        .map(|p| length(p, em, root))
        .collect::<Option<_>>()?;
    Some(match parts.as_slice() {
        [a] => [*a; 4],
        [a, b] => [*a, *b, *a, *b],
        [a, b, c] => [*a, *b, *c, *b],
        [a, b, c, d] => [*a, *b, *c, *d],
        _ => return None,
    })
}

/// The width in a `border` shorthand (`2px solid x`, `0`, `none`).
fn border_width(v: &str, em: f32, root: f32) -> Option<f32> {
    let v = v.trim().to_ascii_lowercase();
    if v == "0" || v == "none" || v.starts_with("none ") {
        return Some(0.0);
    }
    for part in v.split_whitespace() {
        match part {
            "thin" => return Some(1.0),
            "medium" => return Some(3.0),
            "thick" => return Some(5.0),
            _ => {
                if let Some(Length::Px(px)) = length(part, em, root) {
                    return Some(px);
                }
            }
        }
    }
    // A style alone (`solid`) means the initial width, medium.
    Some(3.0)
}

const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

fn apply(s: &mut Style, prop: &str, v: &str, root: f32) {
    let em = s.font_size;
    let lv = v.trim().to_ascii_lowercase();
    match prop {
        "display" => {
            s.display = match lv.as_str() {
                "none" => Display::None,
                "inline" | "inline-block" => Display::Inline,
                "list-item" => Display::ListItem,
                "block" | "flex" | "grid" | "table" | "table-row" | "table-cell"
                | "table-caption" | "flow-root" => Display::Block,
                _ => s.display,
            }
        }
        "font-family" => {
            s.font_family = v
                .split(',')
                .map(|f| f.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
                .filter(|f| !f.is_empty())
                .collect();
        }
        "font-weight" => {
            s.font_weight = match lv.as_str() {
                "normal" => 400,
                "bold" => 700,
                "bolder" => (s.font_weight + 300).min(900),
                "lighter" => s.font_weight.saturating_sub(300).max(100),
                n => n.parse().unwrap_or(s.font_weight),
            }
        }
        "font-style" => s.italic = lv == "italic" || lv.starts_with("oblique"),
        "font-variant" | "font-variant-caps" => s.small_caps = lv.contains("small-caps"),
        "text-transform" => {
            s.text_transform = match lv.as_str() {
                "uppercase" => TextTransform::Uppercase,
                "lowercase" => TextTransform::Lowercase,
                "capitalize" => TextTransform::Capitalize,
                _ => TextTransform::None,
            }
        }
        "line-height" => {
            s.line_height = if lv == "normal" {
                LineHeight::Normal
            } else if let Some(n) = number(&lv) {
                LineHeight::Factor(n)
            } else {
                match length(&lv, em, root) {
                    Some(Length::Px(px)) => LineHeight::Px(px),
                    Some(Length::Percent(p)) => LineHeight::Px(em * p / 100.0),
                    _ => s.line_height,
                }
            }
        }
        "text-align" => {
            s.text_align = match lv.as_str() {
                "left" => TextAlign::Left,
                "right" => TextAlign::Right,
                "center" => TextAlign::Center,
                "justify" => TextAlign::Justify,
                "start" => TextAlign::Start,
                "end" => TextAlign::Right,
                _ => s.text_align,
            }
        }
        "text-indent" => {
            if let Some(l) = length(&lv, em, root) {
                s.text_indent = l;
            }
        }
        "letter-spacing" => {
            s.letter_spacing = match length(&lv, em, root) {
                Some(Length::Px(px)) => px,
                _ => 0.0,
            }
        }
        "white-space" => s.preformatted = lv.starts_with("pre"),
        "vertical-align" => {
            s.vertical_align = match lv.as_str() {
                "sub" => VerticalAlign::Sub,
                "super" => VerticalAlign::Super,
                _ => VerticalAlign::Baseline,
            }
        }
        "color" => {
            s.ink = if lv.contains("--page-muted") {
                Ink::Muted
            } else {
                Ink::Text
            }
        }
        "margin" => {
            if let Some(m) = four(&lv, em, root) {
                s.margin = m;
            }
        }
        "padding" => {
            if let Some(p) = four(&lv, em, root) {
                s.padding = p;
            }
        }
        "border" => {
            if let Some(w) = border_width(&lv, em, root) {
                s.border = [w; 4];
            }
        }
        "border-width" => {
            if let Some(w) = four(&lv, em, root) {
                for (k, l) in w.iter().enumerate() {
                    if let Length::Px(px) = l {
                        s.border[k] = *px;
                    }
                }
            }
        }
        "width" => {
            if let Some(l) = length(&lv, em, root) {
                s.width = l;
            }
        }
        "break-after" | "page-break-after" => {
            s.break_after = if lv == "avoid" {
                BreakAfter::Avoid
            } else {
                BreakAfter::Auto
            }
        }
        "break-inside" | "page-break-inside" => s.break_inside_avoid = lv == "avoid",
        _ => {
            for (k, side) in SIDES.iter().enumerate() {
                if prop == format!("margin-{side}") {
                    if let Some(l) = length(&lv, em, root) {
                        s.margin[k] = l;
                    }
                } else if prop == format!("padding-{side}") {
                    if let Some(l) = length(&lv, em, root) {
                        s.padding[k] = l;
                    }
                } else if prop == format!("border-{side}") {
                    if let Some(w) = border_width(&lv, em, root) {
                        s.border[k] = w;
                    }
                } else if prop == format!("border-{side}-width")
                    && let Some(Length::Px(px)) = length(&lv, em, root)
                {
                    s.border[k] = px;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::parse as parse_xml;

    /// Styles `body_src` with an optional book sheet and returns the style of
    /// the first element (depth-first) named `tag`.
    fn style_of(body_src: &str, book: &str, tag: &str) -> Style {
        let body = parse_xml(body_src).unwrap();
        let mut cascade = Cascade::new(&ReaderVars::default());
        cascade.add(&parse(book), Origin::Book);
        let styled = cascade.style(&body);
        fn find(e: &StyledElement<'_>, tag: &str) -> Option<Style> {
            if e.element.local_name() == tag {
                return Some(e.style.clone());
            }
            e.children.iter().find_map(|c| match c {
                StyledNode::Element(e) => find(e, tag),
                StyledNode::Text(_) => None,
            })
        }
        find(&styled, tag).expect("tag present")
    }

    #[test]
    fn the_reader_settings_reach_the_text() {
        let p = style_of("<body><p>x</p></body>", "", "p");
        assert_eq!(p.font_size, 25.0);
        assert_eq!(p.line_height, LineHeight::Factor(1.48));
        assert_eq!(p.text_align, TextAlign::Justify);
        assert_eq!(p.font_family[0], "Atkinson Hyperlegible");
        assert_eq!(p.display, Display::Block);
    }

    #[test]
    fn first_paragraph_has_no_indent_the_second_does() {
        let body = "<body><h1>t</h1><p>a</p><p>b</p></body>";
        let body_el = parse_xml(body).unwrap();
        let styled = Cascade::new(&ReaderVars::default()).style(&body_el);
        let ps: Vec<Length> = styled
            .children
            .iter()
            .filter_map(|c| match c {
                StyledNode::Element(e) if e.element.name == "p" => Some(e.style.text_indent),
                _ => None,
            })
            .collect();
        assert_eq!(ps, vec![Length::ZERO, Length::Px(1.2 * 25.0)]);
    }

    #[test]
    fn headings_scale_from_the_reader_size() {
        let h1 = style_of("<body><h1>t</h1></body>", "", "h1");
        assert!((h1.font_size - 1.7 * 25.0).abs() < 0.01);
        assert_eq!(h1.font_weight, 600);
        assert_eq!(h1.text_align, TextAlign::Left);
        // margin: 2.2em of the heading's own size.
        let Length::Px(top) = h1.margin[0] else { panic!("px margin") };
        assert!((top - 2.2 * 1.7 * 25.0).abs() < 0.01);
    }

    #[test]
    fn a_book_cannot_change_fonts_sizes_or_colours() {
        let p = style_of(
            "<body><p>x</p></body>",
            "p { font-family: Comic; font-size: 9px; line-height: 3; color: red; text-indent: 0 }",
            "p",
        );
        assert_eq!(p.font_family[0], "Atkinson Hyperlegible");
        assert_eq!(p.font_size, 25.0);
        assert_eq!(p.line_height, LineHeight::Factor(1.48));
        assert_eq!(p.ink, Ink::Text);
        // …but a layout property it may set, and it wins the tie by order.
        assert_eq!(p.text_indent, Length::ZERO);
    }

    #[test]
    fn a_book_body_rule_loses_margins_and_alignment_but_keeps_the_rest() {
        let body = parse_xml("<body><p>x</p></body>").unwrap();
        let mut cascade = Cascade::new(&ReaderVars::default());
        cascade.add(
            &parse("body { margin: 5em; text-align: center; font-style: italic }"),
            Origin::Book,
        );
        let styled = cascade.style(&body);
        assert_eq!(styled.style.margin, [Length::ZERO; 4]);
        assert!(styled.style.italic);
        assert_ne!(styled.style.text_align, TextAlign::Center);
    }

    #[test]
    fn book_classes_apply_inside_the_body() {
        let span = style_of(
            r#"<body><p>a <span class="it">b</span></p></body>"#,
            ".it { font-style: italic; font-weight: bold }",
            "span",
        );
        assert!(span.italic);
        assert_eq!(span.font_weight, 700);
    }

    #[test]
    fn important_and_specificity_order_the_cascade() {
        let p = style_of(
            r#"<body><p class="c">x</p></body>"#,
            "p.c { text-indent: 3em } p { text-indent: 1em !important }",
            "p",
        );
        assert_eq!(p.text_indent, Length::Px(25.0));
    }

    #[test]
    fn inheritance_and_ua_defaults() {
        let em = style_of("<body><blockquote><p>a <em>b</em></p></blockquote></body>", "", "em");
        assert!(em.italic, "em is italic (and blockquote's italic inherits anyway)");
        assert_eq!(em.ink, Ink::Muted, "blockquote's muted ink inherits");
        let sup = style_of("<body><p>a<sup>2</sup></p></body>", "", "sup");
        assert_eq!(sup.vertical_align, VerticalAlign::Super);
        assert!(sup.font_size < 25.0);
    }

    #[test]
    fn unjustified_setting_flows_to_paragraphs() {
        let body = parse_xml("<body><p>x</p></body>").unwrap();
        let reader = ReaderVars {
            justify: false,
            ..ReaderVars::default()
        };
        let styled = Cascade::new(&reader).style(&body);
        let StyledNode::Element(p) = &styled.children[0] else {
            panic!()
        };
        assert_eq!(p.style.text_align, TextAlign::Left);
    }
}
