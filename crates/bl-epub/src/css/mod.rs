//! Layer 3: CSS. A parser for the subset books ship, scoped selectors, and the
//! cascade that turns three sheets — browser defaults, the reader's own, the
//! book's — into one computed style per element.

pub mod parser;
pub mod selector;
pub mod style;

pub use parser::{Sheet, parse};
pub use style::{Cascade, Origin, ReaderVars, Style, StyledElement, StyledNode};
