//! Parley's fonts, named for gpui.
//!
//! Parley shapes with fonts from fontique's database; gpui rasterises with its
//! own. A glyph id only means something within one font file, so every run's
//! font is read once (family, weight, italic, from its own tables) and resolved
//! to the gpui face with the same name — the same file on disk, hence the same
//! glyph ids.

use std::collections::HashMap;

use gpui::{App, Font, FontId, FontStyle, FontWeight, font};
use parley::FontData;
use read_fonts::{FontRef, TableProvider, types::NameId};

#[derive(Default)]
pub struct FontMap {
    ids: HashMap<(u64, u32), FontId>,
    hyphens: HashMap<(u64, u32), Option<u32>>,
}

impl FontMap {
    pub fn id(&mut self, data: &FontData, cx: &App) -> FontId {
        let key = (data.data.id(), data.index);
        if let Some(id) = self.ids.get(&key) {
            return *id;
        }
        let id = cx.text_system().resolve_font(&describe(data));
        self.ids.insert(key, id);
        id
    }
}

impl FontMap {
    /// The glyph for `-` in this font, if it has one.
    pub fn hyphen(&mut self, data: &FontData) -> Option<u32> {
        *self
            .hyphens
            .entry((data.data.id(), data.index))
            .or_insert_with(|| {
                let f = FontRef::from_index(data.data.as_ref(), data.index).ok()?;
                f.cmap().ok()?.map_codepoint('-').map(|g| g.to_u32())
            })
    }
}

/// The gpui description of a font file: family, weight and style as the
/// file's own `name` and `OS/2` tables give them.
fn describe(data: &FontData) -> Font {
    let bytes = data.data.as_ref();
    let Ok(f) = FontRef::from_index(bytes, data.index) else {
        return font(".SystemUIFont");
    };
    let family = family_name(&f).unwrap_or_else(|| ".SystemUIFont".into());
    let (weight, italic) = f.os2().map_or((400.0, false), |os2| {
        (
            f32::from(os2.us_weight_class()),
            os2.fs_selection().bits() & 0x0001 != 0,
        )
    });
    let mut out = font(family);
    out.weight = FontWeight(weight);
    out.style = if italic {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    };
    out
}

/// The family name a font file gives itself, if it reads.
pub fn family_of(bytes: &[u8]) -> Option<String> {
    family_name(&FontRef::from_index(bytes, 0).ok()?)
}

/// The typographic family name (id 16), else the family name (id 1), from an
/// English Unicode or Mac Roman record.
fn family_name(f: &FontRef<'_>) -> Option<String> {
    let name = f.name().ok()?;
    let data = name.string_data();
    for wanted in [NameId::TYPOGRAPHIC_FAMILY_NAME, NameId::FAMILY_NAME] {
        let mut fallback = None;
        for record in name.name_record() {
            if record.name_id() != wanted {
                continue;
            }
            let Ok(s) = record.string(data) else { continue };
            let text: String = s.chars().collect();
            // English first; any language as a fallback.
            let english = matches!(record.language_id(), 0x0409 | 0);
            if english && !text.is_empty() {
                return Some(text);
            }
            fallback.get_or_insert(text);
        }
        if let Some(t) = fallback {
            return Some(t);
        }
    }
    None
}
