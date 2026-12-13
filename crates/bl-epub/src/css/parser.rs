//! A CSS parser for the subset EPUBs ship and the reader needs: rules with
//! selector lists and declarations, `@media` blocks (kept unless they are
//! print-only), `@import` (reported, resolved by the caller), and every other
//! at-rule skipped whole. Comments, strings and nested brackets are respected
//! everywhere, so a `;` inside `url(data:…;base64,…)` or a `}` inside a quoted
//! value never ends anything.

#[derive(Debug, Clone, PartialEq)]
pub struct Declaration {
    /// Lower-cased property name.
    pub property: String,
    /// The value as written, trimmed, without `!important`.
    pub value: String,
    pub important: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// The selector list as written (split on top-level commas).
    pub selectors: Vec<String>,
    pub declarations: Vec<Declaration>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sheet {
    pub rules: Vec<Rule>,
    /// `@import` targets, in order, as written (not yet resolved).
    pub imports: Vec<String>,
}

/// Removes comments, leaving strings alone. An unterminated comment runs to
/// the end of the sheet, as the grammar says.
fn strip_comments(css: &str) -> String {
    let b = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut i = 0;
    let mut start = 0;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => i = end_of_string(b, i),
            b'/' if b.get(i + 1) == Some(&b'*') => {
                out.push_str(&css[start..i]);
                i = css[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
                start = i;
                // A comment separates tokens.
                out.push(' ');
            }
            _ => i += 1,
        }
    }
    out.push_str(&css[start.min(css.len())..]);
    out
}

/// Index just past the string starting at `i` (which holds the quote).
fn end_of_string(b: &[u8], i: usize) -> usize {
    let quote = b[i];
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == quote => return j + 1,
            b'\n' => return j,
            _ => j += 1,
        }
    }
    b.len()
}

/// Index of the matching `}` for the `{` at `open`, or the end.
fn matching_brace(b: &[u8], open: usize) -> usize {
    let mut depth = 0usize;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                i = end_of_string(b, i);
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// Splits on `sep` at bracket depth 0, outside strings.
pub fn split_top_level(s: &str, sep: u8) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                i = end_of_string(b, i);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = (depth - 1).max(0),
            c if c == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

pub fn parse_declarations(body: &str) -> Vec<Declaration> {
    split_top_level(body, b';')
        .into_iter()
        .filter_map(|d| {
            let (prop, value) = d.split_once(':')?;
            let property = prop.trim().to_ascii_lowercase();
            if property.is_empty() {
                return None;
            }
            let mut value = value.trim().to_string();
            let mut important = false;
            if let Some(bang) = value.to_ascii_lowercase().rfind("!important") {
                important = true;
                value.truncate(bang);
                value = value.trim_end().to_string();
            }
            Some(Declaration {
                property,
                value,
                important,
            })
        })
        .collect()
}

/// Whether a `@media` prelude applies to an on-screen reader.
fn media_applies(prelude: &str) -> bool {
    let q = prelude.to_ascii_lowercase();
    // Print-only blocks are for paper; everything else (screen, all, sizes,
    // features) applies — v1 left those to the browser, which on a laptop
    // screen matched almost all of them.
    !split_top_level(&q, b',')
        .iter()
        .all(|m| m.trim().starts_with("print") || m.trim().starts_with("only print"))
}

/// The target of an `@import` prelude: `"x.css"`, `'x.css'` or `url(x.css)`.
fn import_target(prelude: &str) -> Option<String> {
    let p = prelude.trim();
    let inner = if let Some(rest) = p.strip_prefix("url(") {
        rest.split(')').next()?.trim()
    } else {
        p.split_whitespace().next()?
    };
    let t = inner.trim_matches(|c| c == '"' || c == '\'').trim();
    (!t.is_empty()).then(|| t.to_string())
}

pub fn parse(css: &str) -> Sheet {
    let mut sheet = Sheet::default();
    parse_into(&strip_comments(css), &mut sheet);
    sheet
}

fn parse_into(css: &str, sheet: &mut Sheet) {
    let b = css.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // Find the next `{` or `;` at top level, outside strings.
        let mut j = i;
        let mut stop = None;
        while j < b.len() {
            match b[j] {
                b'"' | b'\'' => {
                    j = end_of_string(b, j);
                    continue;
                }
                b'{' | b';' => {
                    stop = Some(j);
                    break;
                }
                _ => j += 1,
            }
        }
        let Some(stop) = stop else { break };
        let prelude = css[i..stop].trim();

        if b[stop] == b';' {
            // A statement at-rule (`@import`, `@charset`, `@namespace`).
            if let Some(rest) = prelude.strip_prefix('@') {
                let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                if name.eq_ignore_ascii_case("import")
                    && let Some(t) = import_target(args)
                {
                    sheet.imports.push(t);
                }
            }
            i = stop + 1;
            continue;
        }

        let close = matching_brace(b, stop);
        let body = &css[stop + 1..close.min(css.len())];
        if let Some(rest) = prelude.strip_prefix('@') {
            let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if name.eq_ignore_ascii_case("media") && media_applies(args) {
                parse_into(body, sheet);
            }
            // @font-face, @page, @keyframes, @supports…: skipped whole.
        } else if !prelude.is_empty() {
            let selectors: Vec<String> = split_top_level(prelude, b',')
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !selectors.is_empty() {
                sheet.rules.push(Rule {
                    selectors,
                    declarations: parse_declarations(body),
                });
            }
        }
        i = close + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_and_declarations() {
        let s = parse("p, .a > b { margin: 0 1em; text-indent: 1.2em !important }");
        assert_eq!(s.rules.len(), 1);
        assert_eq!(s.rules[0].selectors, vec!["p", ".a > b"]);
        let d = &s.rules[0].declarations;
        assert_eq!(d[0].property, "margin");
        assert_eq!(d[0].value, "0 1em");
        assert!(d[1].important);
        assert_eq!(d[1].value, "1.2em");
    }

    #[test]
    fn comments_inside_strings_are_text() {
        let s = parse(r#"a { content: "/* no */" } /* yes */ p { x: 1 }"#);
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[0].declarations[0].value, r#""/* no */""#);
    }

    #[test]
    fn semicolons_inside_urls_do_not_split() {
        let s = parse("i { background-image: url(data:image/png;base64,AAA); x: 1 }");
        let d = &s.rules[0].declarations;
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].value, "url(data:image/png;base64,AAA)");
    }

    #[test]
    fn media_print_is_dropped_screen_kept_others_skipped() {
        let s = parse(
            "@media print { p { a: 1 } } @media screen { p { b: 2 } } \
             @font-face { font-family: X } @page { margin: 0 } h1 { c: 3 }",
        );
        let props: Vec<_> = s
            .rules
            .iter()
            .map(|r| r.declarations[0].property.as_str())
            .collect();
        assert_eq!(props, vec!["b", "c"]);
    }

    #[test]
    fn imports_are_collected() {
        let s = parse(r#"@charset "utf-8"; @import url("a.css"); @import 'b.css' screen; p{}"#);
        assert_eq!(s.imports, vec!["a.css", "b.css"]);
        assert_eq!(s.rules.len(), 1);
    }

    #[test]
    fn unterminated_comment_eats_the_rest() {
        let s = parse("p { a: 1 } /* never closed q { b: 2 }");
        assert_eq!(s.rules.len(), 1);
    }
}
