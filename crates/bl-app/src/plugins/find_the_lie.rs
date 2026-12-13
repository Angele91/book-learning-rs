//! Find the lie: a true/false turn becomes three statements from the same
//! chapter, two of its ideas and one false statement, and the reader picks
//! the false one after betting how sure they are (certainty-based marking).

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "find_the_lie",
    name: "¿Cuál es la mentira?",
    about: "En el estudio, tres frases del capítulo y una es falsa; antes de elegir apuestas cuánto estás seguro.",
    default_on: true,
};
