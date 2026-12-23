//! The look of the app in one value: every colour, the reader's type and
//! page, and the interface's text size, spacing and corners.
//!
//! Screens read it with [`look`] (colours and sizes, `Copy`) and the reader's
//! type with [`reader_vars`]; [`activate`] swaps it and redraws every window.
//!
//! Themes are built in (dark, light, sepia) or installed as folders in the
//! data folder's `themes/`: `themes/<id>/theme.json`, plus any fonts in
//! `themes/<id>/fonts/`. A file sets only what it changes; the rest comes
//! from its `base` (a built-in or another installed theme), else from the
//! dark theme. A value that does not parse or is out of range is ignored
//! (its base's value is kept) and listed in the theme's `problems`.
//!
//! ```json
//! { "name": "Sepia mío", "base": "sepia",
//!   "colors": { "page": "#f4ecd8", "accent": "#4f6a93" },
//!   "reader": { "font": "'Literata', serif", "font_size": 24 },
//!   "ui": { "text_scale": 1.1, "corners": 1.5 } }
//! ```
//!
//! The current theme lives in a thread-local: gpui draws on one thread, and
//! free functions that build elements (buttons, keycaps, the page painter)
//! read it without a context.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use bl_epub::css::ReaderVars;
use bl_store::Store;
use gpui::{App, Pixels, Rgba, px};
use serde_json::{Map, Value, json};

/// The store key of the theme in use.
pub const ACTIVE_KEY: &str = "v2Theme";
/// The theme used when none is chosen or the chosen one is gone.
pub const DEFAULT_ID: &str = "dark";

const fn hex(h: u32) -> Rgba {
    Rgba {
        r: ((h >> 16) & 0xff) as f32 / 255.0,
        g: ((h >> 8) & 0xff) as f32 / 255.0,
        b: (h & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

/// Where a token is written in a theme file, and where the editor lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Colors,
    Reader,
    Ui,
}

impl Group {
    pub fn section(self) -> &'static str {
        match self {
            Group::Colors => "colors",
            Group::Reader => "reader",
            Group::Ui => "ui",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Group::Colors => "Colores",
            Group::Reader => "Lector",
            Group::Ui => "Interfaz",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Color,
    Num { min: f32, max: f32, step: f32 },
    Switch,
    Font,
}

/// One value a theme sets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Token {
    pub group: Group,
    pub key: &'static str,
    pub label: &'static str,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Color(Rgba),
    Num(f32),
    Switch(bool),
    Font(String),
}

macro_rules! look {
    ($($key:ident, $label:literal, $dark:literal, $light:literal, $sepia:literal;)*) => {
        /// Everything a screen paints with, by value: the colours, then the
        /// sizes. Read it with [`look`].
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct Look {
            $(pub $key: Rgba,)*
            /// The interface's text, × (1 = as designed).
            pub text_scale: f32,
            /// The interface's gaps and padding, ×.
            pub spacing: f32,
            /// The interface's rounded corners, × (0 = square).
            pub corners: f32,
            pub font_size: f32,
            pub line_height: f32,
            /// Space around the reader's page: sides, top, bottom (the band
            /// with the page number).
            pub margin_side: f32,
            pub margin_top: f32,
            pub margin_bottom: f32,
        }

        const COLOR_TOKENS: &[Token] = &[
            $(Token { group: Group::Colors, key: stringify!($key), label: $label, kind: Kind::Color },)*
        ];

        impl Look {
            fn with_colors(dark: bool, sepia: bool) -> Look {
                Look {
                    $($key: hex(if sepia { $sepia } else if dark { $dark } else { $light }),)*
                    text_scale: 1.0,
                    spacing: 1.0,
                    corners: 1.0,
                    font_size: 25.0,
                    line_height: 1.48,
                    margin_side: 56.0,
                    margin_top: 48.0,
                    margin_bottom: 64.0,
                }
            }

            fn color(&self, key: &str) -> Option<Rgba> {
                match key {
                    $(stringify!($key) => Some(self.$key),)*
                    _ => None,
                }
            }

            fn color_mut(&mut self, key: &str) -> Option<&mut Rgba> {
                match key {
                    $(stringify!($key) => Some(&mut self.$key),)*
                    _ => None,
                }
            }
        }
    };
}

// key, label, dark (v1's), light, sepia
look! {
    page, "Fondo", 0x1b1b1d, 0xf7f5f0, 0xf4ecd8;
    text, "Texto", 0xe8e4da, 0x26241f, 0x3b3024;
    muted, "Texto tenue", 0x9a968d, 0x6b675e, 0x7a6a55;
    faint, "Texto apagado", 0x6f6c66, 0x9b968b, 0xa39178;
    card, "Tarjeta", 0x26262a, 0xffffff, 0xfbf5e6;
    sunken, "Campo y barra", 0x232326, 0xefece5, 0xede3ca;
    raised, "Ventana flotante", 0x2c2c30, 0xffffff, 0xfffaf0;
    track, "Pista", 0x34343a, 0xe4e0d7, 0xe3d6b9;
    rule, "Línea", 0x3a3a40, 0xd9d5cc, 0xd6c7a6;
    rule_strong, "Línea marcada", 0x4a4a52, 0xbdb8ad, 0xc0ae8a;
    plank, "Estante", 0x3d3d44, 0xcdc7bb, 0xc7b48d;
    accent, "Acento", 0x6b8cc7, 0x3d62a8, 0x4f6a93;
    ideas, "Ideas y logros", 0xc7a46b, 0xa3762a, 0xa26f25;
    done, "Hecho", 0x6bbf7a, 0x3a8a4c, 0x58844a;
    right, "Acierto", 0x7fb38a, 0x3f8a55, 0x5a8656;
    wrong, "Fallo", 0xd27d6f, 0xb54e3d, 0xa64c38;
    entity_person, "Entidad: persona", 0xe39a7b, 0xb04a22, 0x9e4524;
    entity_place, "Entidad: lugar", 0x72c2b2, 0x17766a, 0x357566;
    entity_work, "Entidad: obra u organización", 0xb59be3, 0x6a44aa, 0x6a4889;
    entity_concept, "Entidad: concepto", 0xe48fb6, 0xa5306a, 0x963760;
    entity_technique, "Entidad: técnica", 0x9fc76b, 0x4d7a1f, 0x5a7330;
    tint, "Realce (hover)", 0xffffff, 0x000000, 0x000000;
    shade, "Sombra", 0x000000, 0x000000, 0x3b3024;
}

const OTHER_TOKENS: &[Token] = &[
    Token { group: Group::Reader, key: "font", label: "Fuente del libro", kind: Kind::Font },
    Token { group: Group::Reader, key: "font_size", label: "Tamaño de letra", kind: Kind::Num { min: 12.0, max: 48.0, step: 1.0 } },
    Token { group: Group::Reader, key: "line_height", label: "Interlineado", kind: Kind::Num { min: 1.0, max: 2.4, step: 0.02 } },
    Token { group: Group::Reader, key: "justify", label: "Justificar", kind: Kind::Switch },
    Token { group: Group::Reader, key: "margin_side", label: "Margen lateral", kind: Kind::Num { min: 16.0, max: 160.0, step: 4.0 } },
    Token { group: Group::Reader, key: "margin_top", label: "Margen superior", kind: Kind::Num { min: 16.0, max: 120.0, step: 4.0 } },
    Token { group: Group::Reader, key: "margin_bottom", label: "Margen inferior", kind: Kind::Num { min: 32.0, max: 120.0, step: 4.0 } },
    Token { group: Group::Ui, key: "font", label: "Fuente de la interfaz", kind: Kind::Font },
    Token { group: Group::Ui, key: "text_scale", label: "Tamaño del texto", kind: Kind::Num { min: 0.8, max: 1.6, step: 0.05 } },
    Token { group: Group::Ui, key: "spacing", label: "Espaciado", kind: Kind::Num { min: 0.6, max: 1.8, step: 0.05 } },
    Token { group: Group::Ui, key: "corners", label: "Esquinas", kind: Kind::Num { min: 0.0, max: 2.5, step: 0.25 } },
];

/// Every token, in the order the editor lists them.
pub static TOKENS: LazyLock<Vec<Token>> =
    LazyLock::new(|| COLOR_TOKENS.iter().chain(OTHER_TOKENS).copied().collect());

impl Look {
    /// The colour of entity kind `k` (its place in `bl_entities::KINDS`).
    pub fn entity(&self, k: u8) -> Rgba {
        match k {
            0 => self.entity_person,
            1 => self.entity_place,
            2 => self.entity_work,
            3 => self.entity_concept,
            4 => self.entity_technique,
            // The reader's own kinds: a fixed set of hues, by turns.
            k => {
                const OWN: [u32; 6] = [0xe0b04f, 0x5fb3d9, 0xd9775f, 0x8f8fe0, 0x5fd99a, 0xd95fa8];
                hex(OWN[(k as usize - 5) % OWN.len()])
            }
        }
    }

    /// An interface text size, scaled.
    pub fn fs(&self, n: f32) -> Pixels {
        px((n * self.text_scale).round())
    }

    /// A gap or padding, scaled.
    pub fn sp(&self, n: f32) -> Pixels {
        px(n * self.spacing)
    }

    /// A corner radius, scaled.
    pub fn r(&self, n: f32) -> Pixels {
        px(n * self.corners)
    }

    /// `c` with the highlight laid over it: a hover, a pressed state.
    pub fn lift(&self, c: Rgba, by: f32) -> Rgba {
        c.blend(self.tint.alpha(by))
    }

    /// The veil behind a dialog: the page, darker, nearly opaque.
    pub fn scrim(&self) -> Rgba {
        self.page.blend(self.shade.alpha(0.33)).alpha(0.9)
    }
}

/// A theme: its look, plus the fonts it names and ships.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    /// The theme it starts from (installed themes).
    pub base: Option<String>,
    /// Its folder (installed themes); built-ins have none and are read-only.
    pub dir: Option<PathBuf>,
    pub look: Look,
    /// The book's font, as CSS `font-family`.
    pub reader_font: String,
    pub justify: bool,
    /// The interface's font family; empty for the system's.
    pub ui_font: String,
    /// Font files it ships, its base's first.
    pub fonts: Vec<PathBuf>,
    /// What was wrong with its file: values ignored, a base not found.
    pub problems: Vec<String>,
}

impl Theme {
    fn builtin(id: &str, name: &str, look: Look) -> Theme {
        let reader = ReaderVars::default();
        Theme {
            id: id.into(),
            name: name.into(),
            base: None,
            dir: None,
            look: Look { font_size: reader.font_size, line_height: reader.line_height, ..look },
            reader_font: reader.font_family,
            justify: reader.justify,
            ui_font: String::new(),
            fonts: Vec::new(),
            problems: Vec::new(),
        }
    }

    pub fn dark() -> Theme {
        Theme::builtin("dark", "Oscuro", Look::with_colors(true, false))
    }

    pub fn light() -> Theme {
        Theme::builtin("light", "Claro", Look::with_colors(false, false))
    }

    pub fn sepia() -> Theme {
        Theme::builtin("sepia", "Sepia", Look::with_colors(false, true))
    }

    pub fn is_builtin(&self) -> bool {
        self.dir.is_none()
    }

    pub fn reader_vars(&self) -> ReaderVars {
        ReaderVars {
            font_family: self.reader_font.clone(),
            font_size: self.look.font_size,
            line_height: self.look.line_height,
            justify: self.justify,
        }
    }

    pub fn get(&self, t: &Token) -> Val {
        let l = &self.look;
        match (t.group, t.key) {
            (Group::Colors, k) => Val::Color(l.color(k).unwrap_or_default()),
            (Group::Reader, "font") => Val::Font(self.reader_font.clone()),
            (Group::Reader, "justify") => Val::Switch(self.justify),
            (Group::Ui, "font") => Val::Font(self.ui_font.clone()),
            (Group::Reader, "font_size") => Val::Num(l.font_size),
            (Group::Reader, "line_height") => Val::Num(l.line_height),
            (Group::Reader, "margin_side") => Val::Num(l.margin_side),
            (Group::Reader, "margin_top") => Val::Num(l.margin_top),
            (Group::Reader, "margin_bottom") => Val::Num(l.margin_bottom),
            (Group::Ui, "text_scale") => Val::Num(l.text_scale),
            (Group::Ui, "spacing") => Val::Num(l.spacing),
            (Group::Ui, "corners") => Val::Num(l.corners),
            _ => unreachable!("token {}.{} has no field", t.group.section(), t.key),
        }
    }

    /// Sets a token, if `v` is a value it takes (the right kind, in range).
    pub fn set(&mut self, t: &Token, v: Val) -> bool {
        if !accepts(t, &v) {
            return false;
        }
        let l = &mut self.look;
        match (v, t.group, t.key) {
            (Val::Color(c), Group::Colors, k) => *l.color_mut(k).expect("a colour token") = c,
            (Val::Font(f), Group::Reader, "font") => self.reader_font = f,
            (Val::Font(f), Group::Ui, "font") => self.ui_font = f,
            (Val::Switch(b), Group::Reader, "justify") => self.justify = b,
            (Val::Num(n), g, k) => {
                let field = match (g, k) {
                    (Group::Reader, "font_size") => &mut l.font_size,
                    (Group::Reader, "line_height") => &mut l.line_height,
                    (Group::Reader, "margin_side") => &mut l.margin_side,
                    (Group::Reader, "margin_top") => &mut l.margin_top,
                    (Group::Reader, "margin_bottom") => &mut l.margin_bottom,
                    (Group::Ui, "text_scale") => &mut l.text_scale,
                    (Group::Ui, "spacing") => &mut l.spacing,
                    (Group::Ui, "corners") => &mut l.corners,
                    _ => return false,
                };
                *field = n;
            }
            _ => return false,
        }
        true
    }
}

fn accepts(t: &Token, v: &Val) -> bool {
    match (t.kind, v) {
        (Kind::Color, Val::Color(_)) | (Kind::Switch, Val::Switch(_)) => true,
        (Kind::Num { min, max, .. }, Val::Num(n)) => n.is_finite() && (min - 1e-4..=max + 1e-4).contains(n),
        // The interface may go back to the system's font; the book needs one.
        (Kind::Font, Val::Font(f)) => t.group == Group::Ui || !f.trim().is_empty(),
        _ => false,
    }
}

/// The value `v` from a theme file, as the token's kind reads it.
fn read_val(t: &Token, v: &Value) -> Option<Val> {
    match t.kind {
        Kind::Color => v.as_str().and_then(|s| Rgba::try_from(s).ok()).map(Val::Color),
        Kind::Num { .. } => v.as_f64().map(|n| Val::Num(n as f32)),
        Kind::Switch => v.as_bool().map(Val::Switch),
        Kind::Font => v.as_str().map(|s| Val::Font(s.to_string())),
    }
}

fn write_val(v: &Val) -> Value {
    match v {
        Val::Color(c) => Value::String(color_hex(*c)),
        Val::Num(n) => json!(((*n as f64) * 1000.0).round() / 1000.0),
        Val::Switch(b) => Value::Bool(*b),
        Val::Font(f) => Value::String(f.clone()),
    }
}

/// `#rrggbb`, or `#rrggbbaa` when not opaque.
pub fn color_hex(c: Rgba) -> String {
    let v = u32::from(c);
    if c.a >= 1.0 { format!("#{:06x}", v >> 8) } else { format!("#{v:08x}") }
}

fn same(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Num(x), Val::Num(y)) => (x - y).abs() < 1e-4,
        (Val::Color(x), Val::Color(y)) => u32::from(*x) == u32::from(*y),
        _ => a == b,
    }
}

/// A theme from its file's text: what it sets over `base`, the theme its
/// `base` names (resolved by the caller). `Err` when the text is not a JSON
/// object.
pub fn parse(id: &str, text: &str, base: &Theme) -> Result<Theme, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("el archivo no es JSON válido: {e}"))?;
    let obj = root.as_object().ok_or("el archivo no es un objeto JSON")?;
    let mut t = Theme {
        id: id.into(),
        name: obj.get("name").and_then(Value::as_str).unwrap_or(id).to_string(),
        base: Some(base.id.clone()),
        dir: None,
        problems: Vec::new(),
        ..base.clone()
    };
    for (key, value) in obj {
        match key.as_str() {
            "name" | "base" => {}
            section => match [Group::Colors, Group::Reader, Group::Ui].into_iter().find(|g| g.section() == section) {
                None => t.problems.push(format!("«{section}» no es una sección de tema")),
                Some(group) => {
                    let Some(values) = value.as_object() else {
                        t.problems.push(format!("«{section}» tiene que ser un objeto"));
                        continue;
                    };
                    for (k, v) in values {
                        let Some(token) = TOKENS.iter().find(|x| x.group == group && x.key == k) else {
                            t.problems.push(format!("«{section}.{k}» no existe"));
                            continue;
                        };
                        let ok = read_val(token, v).is_some_and(|val| t.set(token, val));
                        if !ok {
                            t.problems.push(format!("«{section}.{k}»: {v} no vale; se usa el de la base"));
                        }
                    }
                }
            },
        }
    }
    Ok(t)
}

/// A theme's file: its name, its base and only what differs from `base`.
pub fn to_json(theme: &Theme, base: &Theme) -> String {
    let mut root = Map::new();
    root.insert("name".into(), Value::String(theme.name.clone()));
    root.insert("base".into(), Value::String(base.id.clone()));
    for group in [Group::Colors, Group::Reader, Group::Ui] {
        let mut section = Map::new();
        for t in TOKENS.iter().filter(|t| t.group == group) {
            let (mine, theirs) = (theme.get(t), base.get(t));
            if !same(&mine, &theirs) {
                section.insert(t.key.into(), write_val(&mine));
            }
        }
        if !section.is_empty() {
            root.insert(group.section().into(), Value::Object(section));
        }
    }
    serde_json::to_string_pretty(&Value::Object(root)).unwrap_or_default() + "\n"
}

fn font_files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir.join("fonts"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
        })
        .collect();
    out.sort();
    out
}

/// The built-in themes, their book type set to the reader's own settings
/// (v1's keys) when there are any.
pub fn builtins(reader: Option<&ReaderVars>) -> Vec<Theme> {
    let mut out = vec![Theme::dark(), Theme::light(), Theme::sepia()];
    if let Some(r) = reader {
        for t in &mut out {
            t.reader_font = r.font_family.clone();
            t.look.font_size = r.font_size;
            t.look.line_height = r.line_height;
            t.justify = r.justify;
        }
    }
    out
}

/// Every theme: the built-ins, then each folder in `themes_dir` with a
/// `theme.json`, by id. A folder whose file does not parse is listed as its
/// base with the problem, so Settings can show what is wrong.
pub fn scan(themes_dir: &Path, builtins: &[Theme]) -> Vec<Theme> {
    let mut raw: Vec<(String, PathBuf, Result<Value, String>, String)> = std::fs::read_dir(themes_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("theme.json").is_file())
        .map(|e| {
            let dir = e.path();
            let id = e.file_name().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(dir.join("theme.json")).unwrap_or_default();
            let value = serde_json::from_str::<Value>(&text).map_err(|e| format!("el archivo no es JSON válido: {e}"));
            (id, dir, value, text)
        })
        .filter(|(id, ..)| !builtins.iter().any(|b| &b.id == id))
        .collect();
    raw.sort_by(|a, b| a.0.cmp(&b.0));

    let mut done: HashMap<String, Theme> = builtins.iter().map(|t| (t.id.clone(), t.clone())).collect();
    fn resolve(
        i: usize,
        raw: &[(String, PathBuf, Result<Value, String>, String)],
        done: &mut HashMap<String, Theme>,
        stack: &mut Vec<usize>,
    ) -> Theme {
        let (id, dir, value, text) = &raw[i];
        if let Some(t) = done.get(id) {
            return t.clone();
        }
        let base_id = value
            .as_ref()
            .ok()
            .and_then(|v| v.get("base"))
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_ID)
            .to_string();
        let mut base_problem = None;
        let base = if let Some(t) = done.get(&base_id) {
            t.clone()
        } else if let Some(j) = raw.iter().position(|r| r.0 == base_id) {
            if stack.contains(&j) || j == i {
                base_problem = Some(format!("base «{base_id}»: se hereda en círculo; se usa Oscuro"));
                done[DEFAULT_ID].clone()
            } else {
                stack.push(i);
                let t = resolve(j, raw, done, stack);
                stack.pop();
                t
            }
        } else {
            base_problem = Some(format!("base «{base_id}» no está instalada; se usa Oscuro"));
            done[DEFAULT_ID].clone()
        };
        let mut theme = match value {
            Ok(_) => parse(id, text, &base).unwrap_or_else(|e| failed(id, &base, e)),
            Err(e) => failed(id, &base, e.clone()),
        };
        theme.problems.extend(base_problem);
        theme.dir = Some(dir.clone());
        let mut fonts = base.fonts.clone();
        fonts.extend(font_files(dir));
        theme.fonts = fonts;
        done.insert(id.clone(), theme.clone());
        theme
    }
    fn failed(id: &str, base: &Theme, problem: String) -> Theme {
        Theme { id: id.into(), name: id.into(), base: Some(base.id.clone()), problems: vec![problem], ..base.clone() }
    }

    let mut out = builtins.to_vec();
    for i in 0..raw.len() {
        out.push(resolve(i, &raw, &mut done, &mut Vec::new()));
    }
    out
}

/// A number that changes when anything under `themes_dir` does (a file
/// saved, added or removed).
pub fn fingerprint(themes_dir: &Path) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut walk = vec![themes_dir.to_path_buf()];
    let mut seen = Vec::new();
    while let Some(dir) = walk.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if p.components().count() <= themes_dir.components().count() + 2 {
                    walk.push(p);
                }
            } else {
                seen.push((p, m.len(), m.modified().ok()));
            }
        }
    }
    seen.sort();
    seen.hash(&mut h);
    h.finish()
}

// ---- the theme in use ----

struct State {
    current: Theme,
    catalog: Vec<Theme>,
    dir: Option<PathBuf>,
    builtins: Vec<Theme>,
    print: u64,
    fonts: HashSet<PathBuf>,
    bytes: HashMap<PathBuf, Arc<Vec<u8>>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        current: Theme::dark(),
        catalog: builtins(None),
        dir: None,
        builtins: builtins(None),
        print: 0,
        fonts: HashSet::new(),
        bytes: HashMap::new(),
    });
    static LOOK: Cell<Look> = Cell::new(Theme::dark().look);
}

/// What screens paint with now.
pub fn look() -> Look {
    LOOK.with(Cell::get)
}

/// The theme in use.
pub fn current() -> Theme {
    STATE.with(|s| s.borrow().current.clone())
}

/// The reader's type, from the theme in use.
pub fn reader_vars() -> ReaderVars {
    STATE.with(|s| s.borrow().current.reader_vars())
}

/// Every theme, built-ins first.
pub fn catalog() -> Vec<Theme> {
    STATE.with(|s| s.borrow().catalog.clone())
}

/// The installed themes' folder, once [`init`] set it.
pub fn themes_dir() -> Option<PathBuf> {
    STATE.with(|s| s.borrow().dir.clone())
}

/// A font file's bytes, read once.
pub fn font_bytes(path: &Path) -> Option<Arc<Vec<u8>>> {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(b) = s.bytes.get(path) {
            return Some(b.clone());
        }
        let b = Arc::new(std::fs::read(path).ok()?);
        s.bytes.insert(path.to_path_buf(), b.clone());
        Some(b)
    })
}

/// Makes `theme` the one in use: its fonts are loaded and every window is
/// redrawn.
pub fn activate(theme: Theme, cx: &mut App) {
    let new_fonts: Vec<PathBuf> = STATE.with(|s| {
        let s = s.borrow();
        theme.fonts.iter().filter(|p| !s.fonts.contains(*p)).cloned().collect()
    });
    let bytes: Vec<Cow<'static, [u8]>> =
        new_fonts.iter().filter_map(|p| font_bytes(p)).map(|b| Cow::Owned(b.as_ref().clone())).collect();
    if !bytes.is_empty()
        && let Err(e) = cx.text_system().add_fonts(bytes)
    {
        eprintln!("theme fonts: {e}");
    }
    LOOK.with(|l| l.set(theme.look));
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.fonts.extend(new_fonts);
        s.current = theme;
    });
    cx.refresh_windows();
}

/// Reads the installed themes and puts the chosen one in use. `themes_dir`
/// is created if missing.
pub fn init(themes_dir: Option<PathBuf>, store: &Store, cx: &mut App) {
    let reader = crate::app::stored_reader_vars(store);
    let builtins = builtins(reader.as_ref());
    if let Some(d) = &themes_dir {
        let _ = std::fs::create_dir_all(d);
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.builtins = builtins.clone();
        s.catalog = builtins;
        s.dir = themes_dir;
    });
    rescan();
    let chosen = chosen_id(store);
    let theme = find(&chosen).or_else(|| find(DEFAULT_ID)).unwrap_or_else(Theme::dark);
    activate(theme, cx);
}

fn find(id: &str) -> Option<Theme> {
    STATE.with(|s| s.borrow().catalog.iter().find(|t| t.id == id).cloned())
}

pub fn chosen_id(store: &Store) -> String {
    store
        .setting(ACTIVE_KEY)
        .ok()
        .flatten()
        .map(|v| v.trim_matches('"').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_ID.into())
}

/// Puts theme `id` in use and remembers it.
pub fn choose(id: &str, store: &Store, cx: &mut App) {
    if let Some(t) = find(id) {
        let _ = store.set_setting(ACTIVE_KEY, id);
        activate(t, cx);
    }
}

/// Reads the themes folder again (and remembers how it looked).
pub fn rescan() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(dir) = s.dir.clone() else { return };
        s.catalog = scan(&dir, &s.builtins);
        s.print = fingerprint(&dir);
    });
}

/// When something in the themes folder changed since the last look: reads
/// it again and, if the theme in use changed, puts the new one in use.
/// Returns whether it reloaded.
pub fn reload_if_changed(cx: &mut App) -> bool {
    let changed = STATE.with(|s| {
        let s = s.borrow();
        s.dir.as_ref().is_some_and(|d| fingerprint(d) != s.print)
    });
    if !changed {
        return false;
    }
    rescan();
    let id = STATE.with(|s| s.borrow().current.id.clone());
    if let Some(t) = find(&id)
        && t != current()
    {
        activate(t, cx);
    } else {
        cx.refresh_windows();
    }
    true
}

/// Writes `theme`'s file (only what differs from its base) and puts it in
/// use. A built-in is never written: a copy `<id>-mio` is made first, and
/// the returned theme is that copy.
pub fn save(theme: Theme, store: &Store, cx: &mut App) -> std::io::Result<Theme> {
    let Some(root) = themes_dir() else {
        activate(theme.clone(), cx);
        return Ok(theme);
    };
    let mut theme = theme;
    if theme.is_builtin() {
        let base_id = theme.id.clone();
        let id = format!("{base_id}-mio");
        theme.name = format!("{} (mío)", theme.name);
        theme.id = id.clone();
        theme.base = Some(base_id);
        theme.dir = Some(root.join(&id));
    }
    let dir = theme.dir.clone().expect("an installed theme has a folder");
    let base_id = theme.base.clone().unwrap_or_else(|| DEFAULT_ID.into());
    let base = find(&base_id).unwrap_or_else(Theme::dark);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("theme.json"), to_json(&theme, &base))?;
    rescan();
    let _ = store.set_setting(ACTIVE_KEY, &theme.id);
    let saved = find(&theme.id).unwrap_or(theme);
    activate(saved.clone(), cx);
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(group: Group, key: &str) -> &'static Token {
        TOKENS.iter().find(|t| t.group == group && t.key == key).unwrap()
    }

    #[test]
    fn every_token_reads_and_writes_its_own_field() {
        let mut t = Theme::dark();
        for tok in TOKENS.iter() {
            let v = match tok.kind {
                Kind::Color => Val::Color(hex(0x123456)),
                Kind::Num { min, max, .. } => Val::Num((min + max) / 2.0),
                Kind::Switch => Val::Switch(!t.justify),
                Kind::Font => Val::Font("'Prueba', serif".into()),
            };
            assert!(t.set(tok, v.clone()), "{}.{}", tok.group.section(), tok.key);
            assert!(same(&t.get(tok), &v), "{}.{}", tok.group.section(), tok.key);
        }
        let keys: HashSet<_> = TOKENS.iter().map(|t| (t.group.section(), t.key)).collect();
        assert_eq!(keys.len(), TOKENS.len(), "keys are unique");
    }

    #[test]
    fn a_theme_file_sets_only_what_it_names_and_keeps_its_base() {
        let base = Theme::sepia();
        let t = parse(
            "mio",
            r##"{ "name": "Mío", "colors": { "accent": "#ff0000" }, "reader": { "font_size": 30 }, "ui": { "corners": 0 } }"##,
            &base,
        )
        .unwrap();
        assert_eq!(t.name, "Mío");
        assert_eq!(color_hex(t.look.accent), "#ff0000");
        assert_eq!(t.look.font_size, 30.0);
        assert_eq!(t.look.corners, 0.0);
        assert_eq!(t.look.page, base.look.page, "what it does not name is its base's");
        assert_eq!(t.reader_font, base.reader_font);
        assert!(t.problems.is_empty(), "{:?}", t.problems);
    }

    #[test]
    fn a_bad_value_is_ignored_and_reported() {
        let base = Theme::dark();
        let t = parse(
            "x",
            r##"{ "colors": { "page": "azul", "text": "#00ff00" }, "reader": { "font_size": 200, "font": "" }, "ui": { "wobble": 1 }, "extra": {} }"##,
            &base,
        )
        .unwrap();
        assert_eq!(t.look.page, base.look.page);
        assert_eq!(color_hex(t.look.text), "#00ff00");
        assert_eq!(t.look.font_size, base.look.font_size, "out of range keeps the base's");
        assert_eq!(t.reader_font, base.reader_font, "the book needs a font");
        assert_eq!(t.problems.len(), 5, "{:?}", t.problems);
        assert!(parse("x", "{ not json", &base).is_err());
        assert!(parse("x", "[1, 2]", &base).is_err());
    }

    #[test]
    fn a_saved_file_holds_only_the_difference_and_reads_back_the_same() {
        let base = Theme::light();
        let mut t = base.clone();
        t.id = "mio".into();
        t.name = "Mío".into();
        t.set(token(Group::Colors, "accent"), Val::Color(hex(0x112233)));
        t.set(token(Group::Ui, "spacing"), Val::Num(1.25));
        t.set(token(Group::Reader, "justify"), Val::Switch(false));
        let text = to_json(&t, &base);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["base"], "light");
        assert_eq!(v["colors"].as_object().unwrap().len(), 1, "{text}");
        assert_eq!(v["colors"]["accent"], "#112233");
        assert_eq!(v["ui"]["spacing"], 1.25);
        assert_eq!(v["reader"]["justify"], false);
        let back = parse("mio", &text, &base).unwrap();
        assert_eq!(back.look, t.look);
        assert_eq!(back.justify, t.justify);
        assert_eq!(back.name, t.name);
        let translucent = Rgba { a: 0.5, ..hex(0x112233) };
        assert_eq!(color_hex(translucent), "#1122337f");
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bl-themes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn install(root: &Path, id: &str, text: &str) {
        std::fs::create_dir_all(root.join(id)).unwrap();
        std::fs::write(root.join(id).join("theme.json"), text).unwrap();
    }

    #[test]
    fn installed_themes_inherit_through_each_other_and_ship_fonts() {
        let root = folder("scan");
        install(&root, "a", r##"{ "base": "sepia", "colors": { "accent": "#010203" } }"##);
        install(&root, "b", r##"{ "base": "a", "ui": { "spacing": 1.5 } }"##);
        install(&root, "loop1", r##"{ "base": "loop2" }"##);
        install(&root, "loop2", r##"{ "base": "loop1" }"##);
        install(&root, "orphan", r##"{ "base": "nowhere" }"##);
        install(&root, "broken", "{ nope");
        std::fs::create_dir_all(root.join("a/fonts")).unwrap();
        std::fs::write(root.join("a/fonts/Mine.otf"), b"x").unwrap();
        std::fs::write(root.join("a/fonts/notes.txt"), b"x").unwrap();
        std::fs::create_dir_all(root.join("not-a-theme")).unwrap();

        let all = scan(&root, &builtins(None));
        let get = |id: &str| all.iter().find(|t| t.id == id).unwrap();
        assert_eq!(all.len(), 3 + 6, "built-ins, then every folder with a theme.json");
        let b = get("b");
        assert_eq!(color_hex(b.look.accent), "#010203", "from a");
        assert_eq!(b.look.page, Theme::sepia().look.page, "from sepia, through a");
        assert_eq!(b.look.spacing, 1.5);
        assert_eq!(b.fonts, vec![root.join("a/fonts/Mine.otf")], "a's fonts come along");
        assert!(get("loop1").problems.iter().chain(&get("loop2").problems).any(|p| p.contains("círculo")));
        assert!(get("orphan").problems[0].contains("nowhere"));
        assert_eq!(get("orphan").look, Theme::dark().look);
        assert!(get("broken").problems[0].contains("JSON"));
        assert_eq!(get("broken").dir.as_deref(), Some(root.join("broken").as_path()));

        let before = fingerprint(&root);
        assert_eq!(before, fingerprint(&root));
        std::fs::write(root.join("b/theme.json"), r##"{ "base": "a", "ui": { "spacing": 1.6 } }"##).unwrap();
        assert_ne!(before, fingerprint(&root), "a saved file changes the fingerprint");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Every colour comes from the theme: a hex colour written anywhere else
    /// would not change with it.
    #[test]
    fn no_screen_paints_with_a_colour_of_its_own() {
        let sources = [
            ("answer_box.rs", include_str!("answer_box.rs")),
            ("app.rs", include_str!("app.rs")),
            ("book.rs", include_str!("book.rs")),
            ("chapter_map.rs", include_str!("chapter_map.rs")),
            ("fonts.rs", include_str!("fonts.rs")),
            ("lead_in.rs", include_str!("lead_in.rs")),
            ("library.rs", include_str!("library.rs")),
            ("main.rs", include_str!("main.rs")),
            ("measure.rs", include_str!("measure.rs")),
            ("prefs.rs", include_str!("prefs.rs")),
            ("read_aloud.rs", include_str!("read_aloud.rs")),
            ("reader.rs", include_str!("reader.rs")),
            ("session_end.rs", include_str!("session_end.rs")),
            ("settings_view.rs", include_str!("settings_view.rs")),
            ("sounds.rs", include_str!("sounds.rs")),
            ("stats_view.rs", include_str!("stats_view.rs")),
            ("stretch.rs", include_str!("stretch.rs")),
            ("study_jobs.rs", include_str!("study_jobs.rs")),
            ("study_view.rs", include_str!("study_view.rs")),
            ("theme_editor.rs", include_str!("theme_editor.rs")),
            ("toc.rs", include_str!("toc.rs")),
            ("tooltip.rs", include_str!("tooltip.rs")),
            ("plugins/close_summary.rs", include_str!("plugins/close_summary.rs")),
            ("plugins/cloze.rs", include_str!("plugins/cloze.rs")),
            ("plugins/find_the_lie.rs", include_str!("plugins/find_the_lie.rs")),
            ("plugins/flip_card.rs", include_str!("plugins/flip_card.rs")),
            ("plugins/match_pairs.rs", include_str!("plugins/match_pairs.rs")),
            ("plugins/mod.rs", include_str!("plugins/mod.rs")),
            ("plugins/quick_start.rs", include_str!("plugins/quick_start.rs")),
            ("plugins/stretch_moment.rs", include_str!("plugins/stretch_moment.rs")),
            ("plugins/timed_true_false.rs", include_str!("plugins/timed_true_false.rs")),
            ("plugins/true_false.rs", include_str!("plugins/true_false.rs")),
            ("plugins/weekly_recap.rs", include_str!("plugins/weekly_recap.rs")),
            ("plugins/word_tiles.rs", include_str!("plugins/word_tiles.rs")),
        ];
        let mut found = Vec::new();
        for (name, src) in sources {
            for (n, line) in src.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                let bytes = code.as_bytes();
                for i in 0..bytes.len().saturating_sub(1) {
                    if bytes[i] == b'0' && bytes[i + 1] == b'x' {
                        let digits = bytes[i + 2..].iter().take_while(|b| b.is_ascii_hexdigit()).count();
                        if digits >= 6 {
                            found.push(format!("{name}:{}: {}", n + 1, line.trim()));
                        }
                    }
                }
            }
        }
        assert!(found.is_empty(), "colours outside the theme:\n{}", found.join("\n"));
    }

    #[test]
    fn the_readers_own_settings_set_the_built_ins_type() {
        let r = ReaderVars { font_family: "'Literata', serif".into(), font_size: 22.0, line_height: 1.6, justify: false };
        for t in builtins(Some(&r)) {
            assert_eq!(t.reader_vars(), r, "{}", t.id);
        }
        assert_eq!(Theme::dark().reader_vars(), ReaderVars::default());
    }
}
