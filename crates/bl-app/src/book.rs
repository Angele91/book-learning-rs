//! An open book: the EPUB, its chapters styled and laid out on demand for the
//! current page size, and the images they show.

use std::collections::HashMap;
use std::sync::Arc;

use bl_epub::{
    Epub,
    container::resolve_from,
    css::{Cascade, Origin, ReaderVars},
};
use bl_layout::{ChapterLayout, Layouter, PageSize};
use gpui::{Image, ImageFormat};

/// The reader's own font, Atkinson Hyperlegible (OFL), regular, italic, bold
/// and bold italic. Registered with both parley and gpui so they agree on
/// every glyph.
pub const BUNDLED_FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/AtkinsonHyperlegible-400.ttf"),
    include_bytes!("../assets/fonts/AtkinsonHyperlegible-400i.ttf"),
    include_bytes!("../assets/fonts/AtkinsonHyperlegible-700.ttf"),
    include_bytes!("../assets/fonts/AtkinsonHyperlegible-700i.ttf"),
];

/// One chapter's entity spans, by anchor: (bytes of the anchor's text, kind).
pub type ChapterMarks = HashMap<String, Vec<(std::ops::Range<usize>, u8)>>;

pub struct OpenBook {
    pub epub: Epub,
    pub reader: ReaderVars,
    layouter: Layouter,
    /// (chapter, page size) → layout. Rebuilt when the window changes size.
    layouts: HashMap<usize, (PageSize, Arc<ChapterLayout>)>,
    images: HashMap<String, Option<Arc<Image>>>,
    /// The theme fonts the layouter has been given.
    theme_fonts: std::collections::HashSet<std::path::PathBuf>,
    /// Entities drawn bold in their colour, by chapter; `None`: none drawn.
    marks: Option<HashMap<usize, ChapterMarks>>,
}

impl OpenBook {
    pub fn open(path: &str, reader: ReaderVars) -> bl_epub::Result<Self> {
        let mut layouter = Layouter::new();
        for bytes in BUNDLED_FONTS {
            layouter
                .fonts
                .collection
                .register_fonts(parley::fontique::Blob::new(Arc::new(bytes)), None);
        }
        let epub = Epub::open(path)?;
        layouter.set_language(Some(&epub.meta.language));
        let mut book = OpenBook {
            epub,
            reader,
            layouter,
            layouts: HashMap::new(),
            images: HashMap::new(),
            theme_fonts: Default::default(),
            marks: None,
        };
        book.load_theme_fonts();
        Ok(book)
    }

    /// Gives the layouter the fonts the theme in use ships.
    fn load_theme_fonts(&mut self) {
        for path in crate::theme::current().fonts {
            if self.theme_fonts.contains(&path) {
                continue;
            }
            if let Some(bytes) = crate::theme::font_bytes(&path) {
                self.layouter.fonts.collection.register_fonts(parley::fontique::Blob::new(bytes), None);
            }
            self.theme_fonts.insert(path);
        }
    }

    /// New type for the book (a theme changed it): every chapter is laid out
    /// again when next shown.
    pub fn set_reader(&mut self, reader: ReaderVars) {
        self.load_theme_fonts();
        if reader != self.reader {
            self.reader = reader;
            self.layouts.clear();
        }
    }

    /// Entities to draw (or `None`, none): every chapter is laid out again,
    /// since bold type takes more room.
    pub fn set_marks(&mut self, marks: Option<HashMap<usize, ChapterMarks>>) {
        if marks != self.marks {
            self.marks = marks;
            self.layouts.clear();
        }
    }

    /// The chapter's layout as last made, if any.
    pub fn cached(&self, chapter: usize) -> Option<Arc<ChapterLayout>> {
        self.layouts.get(&chapter).map(|(_, l)| l.clone())
    }

    pub fn chapters(&self) -> usize {
        self.epub.spine.len()
    }

    /// The chapter laid out for `page`, from cache when the size is unchanged.
    pub fn layout(&mut self, chapter: usize, page: PageSize) -> Arc<ChapterLayout> {
        if let Some((size, layout)) = self.layouts.get(&chapter)
            && *size == page
        {
            return layout.clone();
        }
        let laid = Arc::new(self.lay_out(chapter, page));
        self.layouts.insert(chapter, (page, laid.clone()));
        laid
    }

    fn lay_out(&mut self, chapter: usize, page: PageSize) -> ChapterLayout {
        let Ok(ch) = self.epub.chapter(chapter) else {
            return self.layouter.layout_empty(page);
        };
        let mut cascade = Cascade::new(&self.reader);
        for sheet in self.epub.chapter_sheets(&ch) {
            cascade.add(&sheet, Origin::Book);
        }
        let styled = cascade.style(&ch.body);
        self.layouter.marks = self.marks.as_ref().and_then(|m| m.get(&chapter)).cloned().unwrap_or_default();
        let epub = &self.epub;
        let href = ch.href.clone();
        let sizes = move |src: &str| -> Option<(f32, f32)> {
            let bytes = epub.bytes(&resolve_from(&href, src)).ok()?;
            let size = imagesize::blob_size(&bytes).ok()?;
            Some((size.width as f32, size.height as f32))
        };
        self.layouter.layout(&styled, page, &sizes)
    }

    /// An image of `chapter`, by its `src` as written, decoded once.
    pub fn image(&mut self, chapter: usize, src: &str) -> Option<Arc<Image>> {
        let href = self.epub.spine.get(chapter)?.href.clone();
        let path = resolve_from(&href, src);
        if let Some(hit) = self.images.get(&path) {
            return hit.clone();
        }
        let image = self.epub.bytes(&path).ok().and_then(|bytes| {
            let format = match path.rsplit('.').next()?.to_ascii_lowercase().as_str() {
                "png" => ImageFormat::Png,
                "jpg" | "jpeg" => ImageFormat::Jpeg,
                "gif" => ImageFormat::Gif,
                "webp" => ImageFormat::Webp,
                "svg" => ImageFormat::Svg,
                "bmp" => ImageFormat::Bmp,
                _ => return None,
            };
            Some(Arc::new(Image::from_bytes(format, bytes)))
        });
        self.images.insert(path, image.clone());
        image
    }
}
