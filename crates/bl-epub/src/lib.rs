//! EPUB layers 1-3: container, XHTML block tree, CSS subset, and anchors
//! compatible with v1.
//!
//! - Layer 1, [`container`]: ZIP, OPF, spine, table of contents.
//! - Layer 2, [`xml`] and [`chapter`]: a chapter file becomes a DOM shaped like
//!   the browser's, and its cleaned body.
//! - Layer 3, [`css`]: the cascade, filtered as v1 filtered book sheets.
//! - [`anchors`]: the leaf blocks of a body, numbered exactly as v1 numbered them.

pub mod anchors;
pub mod chapter;
pub mod container;
pub mod css;
pub mod outline;
mod entities;
pub mod xml;

pub use anchors::{Block, blocks, text_hash};
pub use chapter::Chapter;
pub use container::{Epub, ManifestItem, Meta, SpineItem, TocEntry, TocSource};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not an EPUB: {0}")]
    NotEpub(&'static str),
    #[error("zip: {0}")]
    Zip(String),
    #[error("xml: {0}")]
    Xml(String),
    #[error("missing from the book: {0}")]
    Missing(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
