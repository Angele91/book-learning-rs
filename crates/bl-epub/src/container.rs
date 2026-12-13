//! Layer 1: the EPUB container — ZIP, `container.xml`, the OPF package
//! (metadata, manifest, spine, cover) and the table of contents (EPUB 3 nav,
//! else EPUB 2 NCX, else the spine listing).
//!
//! Ported from v1's `epub/parse.ts` and `epub/path.ts` rule for rule, because
//! `chapter_index` — the key of every stored row — is a position in the spine
//! as v1 built it: itemrefs whose idref is missing from the manifest are
//! skipped, and `linear="no"` items are kept.

use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek},
    path::Path,
    sync::Mutex,
};

use zip::ZipArchive;

use crate::{
    Error, Result,
    xml::{self, Element},
};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Meta {
    pub title: String,
    pub author: String,
    pub language: String,
    pub identifier: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ManifestItem {
    pub id: String,
    /// Path inside the ZIP, resolved against the OPF and normalised.
    pub href: String,
    pub media_type: String,
    pub properties: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpineItem {
    pub idref: String,
    pub href: String,
    pub linear: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TocSource {
    Nav,
    Ncx,
    Spine,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TocEntry {
    pub label: String,
    pub href: String,
    pub chapter_index: usize,
    /// The `#fragment` of the link, if any.
    pub anchor: Option<String>,
    pub depth: usize,
    pub source: TocSource,
}

/// An open book. Reads from the ZIP on demand.
pub struct Epub {
    zip: Mutex<ZipArchive<Box<dyn ReadSeek>>>,
    pub opf_path: String,
    pub meta: Meta,
    pub manifest: Vec<ManifestItem>,
    pub spine: Vec<SpineItem>,
    pub toc: Vec<TocEntry>,
    pub cover_href: Option<String>,
}

pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

impl Epub {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_reader(Box::new(File::open(path)?))
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        Self::from_reader(Box::new(std::io::Cursor::new(bytes)))
    }

    fn from_reader(reader: Box<dyn ReadSeek>) -> Result<Self> {
        let zip = ZipArchive::new(reader).map_err(|e| Error::Zip(e.to_string()))?;
        let mut book = Epub {
            zip: Mutex::new(zip),
            opf_path: String::new(),
            meta: Meta::default(),
            manifest: Vec::new(),
            spine: Vec::new(),
            toc: Vec::new(),
            cover_href: None,
        };

        let container = xml::parse(
            &book
                .text("META-INF/container.xml")
                .map_err(|_| Error::NotEpub("META-INF/container.xml is missing"))?,
        )?;
        let rootfile = container
            .find(&|e| e.local_name() == "rootfile")
            .and_then(|e| e.attr("full-path"))
            .ok_or(Error::NotEpub("no rootfile in container.xml"))?;
        book.opf_path = normalize_path(rootfile);
        let opf = xml::parse(&book.text(&book.opf_path)?)?;

        let meta_of = |name: &str| {
            opf.find(&|e| e.local_name() == name && e.name.starts_with("dc:"))
                .or_else(|| opf.find(&|e| e.name == name))
                .map(|e| e.text_content().trim().to_string())
                .unwrap_or_default()
        };
        book.meta = Meta {
            title: Some(meta_of("title"))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Untitled".into()),
            author: meta_of("creator"),
            language: meta_of("language"),
            identifier: meta_of("identifier"),
        };

        // `manifest > item`, `spine > itemref`: direct children only.
        let child = |parent: &str| opf.find(&|e| e.local_name() == parent);
        if let Some(manifest) = child("manifest") {
            for el in manifest.elements().filter(|e| e.local_name() == "item") {
                let (Some(id), Some(href)) = (el.attr("id"), el.attr("href")) else {
                    continue;
                };
                book.manifest.push(ManifestItem {
                    id: id.into(),
                    href: resolve_from(&book.opf_path, href),
                    media_type: el.attr("media-type").unwrap_or_default().into(),
                    properties: el
                        .attr("properties")
                        .unwrap_or_default()
                        .split_whitespace()
                        .map(String::from)
                        .collect(),
                });
            }
        }
        let by_id: HashMap<&str, &ManifestItem> =
            book.manifest.iter().map(|i| (i.id.as_str(), i)).collect();
        let spine_el = child("spine");
        if let Some(spine) = spine_el {
            for el in spine.elements().filter(|e| e.local_name() == "itemref") {
                let Some(idref) = el.attr("idref") else { continue };
                let Some(item) = by_id.get(idref) else { continue };
                book.spine.push(SpineItem {
                    idref: idref.into(),
                    href: item.href.clone(),
                    linear: el.attr("linear") != Some("no"),
                });
            }
        }

        book.cover_href = find_cover(&opf, &book.manifest);
        let ncx_id = spine_el.and_then(|s| s.attr("toc")).map(String::from);
        book.toc = book.read_toc(ncx_id.as_deref());
        Ok(book)
    }

    /// Raw bytes of a file in the ZIP, by exact path.
    pub fn bytes(&self, path: &str) -> Result<Vec<u8>> {
        let mut zip = self.zip.lock().expect("zip lock");
        let mut file = zip
            .by_name(path)
            .map_err(|_| Error::Missing(path.to_string()))?;
        let mut out = Vec::with_capacity(file.size() as usize);
        file.read_to_end(&mut out)?;
        Ok(out)
    }

    /// A file in the ZIP as UTF-8 text (a leading BOM is dropped).
    pub fn text(&self, path: &str) -> Result<String> {
        let bytes = self.bytes(path)?;
        let s = String::from_utf8_lossy(&bytes).into_owned();
        Ok(s.strip_prefix('\u{feff}').map(String::from).unwrap_or(s))
    }

    /// The spine position a link points at, or `None`.
    pub fn chapter_index_for_href(&self, href: &str) -> Option<usize> {
        let clean = normalize_path(&decode_uri(href.split('#').next().unwrap_or("")));
        self.spine.iter().position(|s| s.href == clean)
    }

    fn read_toc(&self, ncx_id: Option<&str>) -> Vec<TocEntry> {
        for item in &self.manifest {
            if item.properties.iter().any(|p| p == "nav")
                && let Ok(text) = self.text(&item.href)
                && let Ok(doc) = xml::parse(&text)
            {
                let nav = self.parse_nav(&doc, &item.href);
                if !nav.is_empty() {
                    return nav;
                }
            }
        }
        let ncx = ncx_id
            .and_then(|id| self.manifest.iter().find(|i| i.id == id))
            .or_else(|| self.manifest.iter().find(|i| i.media_type.contains("ncx")));
        if let Some(ncx) = ncx
            && let Ok(text) = self.text(&ncx.href)
            && let Ok(doc) = xml::parse(&text)
        {
            let points = self.parse_ncx(&doc, &ncx.href);
            if !points.is_empty() {
                return points;
            }
        }
        self.spine
            .iter()
            .enumerate()
            .map(|(i, s)| TocEntry {
                label: s
                    .href
                    .rsplit('/')
                    .next()
                    .map(String::from)
                    .unwrap_or_else(|| format!("Section {}", i + 1)),
                href: s.href.clone(),
                chapter_index: i,
                anchor: None,
                depth: 0,
                source: TocSource::Spine,
            })
            .collect()
    }

    fn entry(
        &self,
        base: &str,
        raw: &str,
        label: String,
        depth: usize,
        source: TocSource,
    ) -> Option<TocEntry> {
        let target = resolve_from(base, raw);
        let chapter_index = self.chapter_index_for_href(&target)?;
        Some(TocEntry {
            label,
            href: target,
            chapter_index,
            anchor: raw.split_once('#').map(|(_, h)| h.to_string()),
            depth,
            source,
        })
    }

    fn parse_nav(&self, doc: &Element, nav_href: &str) -> Vec<TocEntry> {
        let is_toc_nav = |e: &Element| {
            e.local_name() == "nav"
                && e.attrs
                    .iter()
                    .any(|(k, v)| k.rsplit(':').next() == Some("type") && v == "toc")
        };
        let Some(nav) = doc
            .find(&is_toc_nav)
            .or_else(|| doc.find(&|e| e.local_name() == "nav"))
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        fn walk(book: &Epub, list: &Element, depth: usize, base: &str, out: &mut Vec<TocEntry>) {
            for li in list.elements().filter(|e| e.name.eq_ignore_ascii_case("li")) {
                let link = li.elements().find(|e| e.local_name() == "a").or_else(|| {
                    li.elements()
                        .filter(|e| e.local_name() == "span")
                        .find_map(|s| s.elements().find(|e| e.local_name() == "a"))
                });
                if let Some(a) = link {
                    let label = a.text_content().trim().to_string();
                    if let Some(href) = a.attr("href")
                        && !label.is_empty()
                        && let Some(e) = book.entry(base, href, label, depth, TocSource::Nav)
                    {
                        out.push(e);
                    }
                }
                if let Some(sub) = li
                    .elements()
                    .find(|e| matches!(e.local_name(), "ol" | "ul"))
                {
                    walk(book, sub, depth + 1, base, out);
                }
            }
        }
        if let Some(root) = nav.find(&|e| matches!(e.local_name(), "ol" | "ul")) {
            walk(self, root, 0, nav_href, &mut out);
        }
        out
    }

    fn parse_ncx(&self, doc: &Element, ncx_href: &str) -> Vec<TocEntry> {
        let mut out = Vec::new();
        fn walk(book: &Epub, parent: &Element, depth: usize, base: &str, out: &mut Vec<TocEntry>) {
            for np in parent
                .elements()
                .filter(|e| e.name.eq_ignore_ascii_case("navpoint"))
            {
                let label = np
                    .find(&|e| e.local_name() == "navLabel")
                    .and_then(|l| l.elements().find(|e| e.local_name() == "text"))
                    .map(|t| t.text_content().trim().to_string())
                    .unwrap_or_default();
                let href = np
                    .find(&|e| e.local_name() == "content")
                    .and_then(|c| c.attr("src"));
                if let Some(href) = href
                    && !label.is_empty()
                    && let Some(e) = book.entry(base, href, label, depth, TocSource::Ncx)
                {
                    out.push(e);
                }
                walk(book, np, depth + 1, base, out);
            }
        }
        if let Some(map) = doc.find(&|e| e.local_name() == "navMap") {
            walk(self, map, 0, ncx_href, &mut out);
        }
        out
    }
}

/// EPUB 3 `cover-image` property, else EPUB 2 `<meta name="cover">`, else any
/// image whose path says "cover".
fn find_cover(opf: &Element, manifest: &[ManifestItem]) -> Option<String> {
    if let Some(item) = manifest
        .iter()
        .rev()
        .find(|i| i.properties.iter().any(|p| p == "cover-image"))
    {
        return Some(item.href.clone());
    }
    let meta_cover = opf
        .find(&|e| e.local_name() == "metadata")
        .and_then(|m| {
            m.elements()
                .find(|e| e.local_name() == "meta" && e.attr("name") == Some("cover"))
        })
        .and_then(|e| e.attr("content"));
    if let Some(id) = meta_cover
        && let Some(item) = manifest.iter().find(|i| i.id == id)
    {
        return Some(item.href.clone());
    }
    manifest
        .iter()
        .find(|i| i.href.to_lowercase().contains("cover") && i.media_type.starts_with("image/"))
        .map(|i| i.href.clone())
}

/// Collapses `.`, `..` and empty segments. Same as v1's `normalizePath`.
pub fn normalize_path(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// `rel` resolved against the directory of `base_file`. Same as v1's `resolveFrom`.
pub fn resolve_from(base_file: &str, rel: &str) -> String {
    let has_scheme = rel
        .split_once(':')
        .is_some_and(|(s, _)| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic()));
    if has_scheme {
        return rel.to_string();
    }
    let clean = decode_uri(rel.split('#').next().unwrap_or(""));
    if clean.starts_with('/') {
        return normalize_path(&clean);
    }
    match base_file.rfind('/') {
        Some(i) => normalize_path(&format!("{}/{}", &base_file[..i], clean)),
        None => normalize_path(&clean),
    }
}

/// JavaScript's `decodeURI`: `%XX` escapes are decoded, except those that
/// would produce a reserved character (`;/?:@&=+$,#`), which stay escaped.
pub fn decode_uri(s: &str) -> String {
    const RESERVED: &[u8] = b";/?:@&=+$,#";
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
            && !RESERVED.contains(&(h * 16 + l))
        {
            let v = h * 16 + l;
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_match_v1() {
        assert_eq!(normalize_path("OEBPS/./text/../a.xhtml"), "OEBPS/a.xhtml");
        assert_eq!(resolve_from("OEBPS/content.opf", "Text/c%201.xhtml#x"), "OEBPS/Text/c 1.xhtml");
        assert_eq!(resolve_from("content.opf", "a.xhtml"), "a.xhtml");
        assert_eq!(resolve_from("OEBPS/content.opf", "/abs.xhtml"), "abs.xhtml");
        assert_eq!(resolve_from("a/b.opf", "http://x/y"), "http://x/y");
        assert_eq!(decode_uri("a%2Fb%20c"), "a%2Fb c");
    }
}
