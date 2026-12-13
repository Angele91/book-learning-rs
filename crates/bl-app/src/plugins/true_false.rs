//! True or false: the idea or its false statement, and the reader says
//! which (v / f). The plain way to ask, and the one study falls back on
//! when every exercise plugin is off, so what is due is still asked.

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "true_false",
    name: "Verdadero o falso",
    about: "En el estudio, una frase y dices si es verdadera o falsa (v / f). Si apagas todos los ejercicios, se usa este.",
    default_on: true,
};
