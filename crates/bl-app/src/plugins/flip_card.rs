//! Recall and turn: the question, Space shows the idea, and the reader
//! grades themself 1-4. Nothing to write.

use bl_store::study::Concept;

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "flip_card",
    name: "Recuerda y gira",
    about: "En el estudio, una pregunta; Espacio enseña la idea y te pones nota tú (1-4), sin escribir.",
    default_on: true,
};

/// The front of the card: the stored question, else one about the topic.
pub fn front(c: &Concept, question: Option<&str>) -> String {
    match question.map(str::trim).filter(|q| !q.is_empty()) {
        Some(q) => q.to_string(),
        None => format!("¿Qué idea del libro va con «{}»?", c.topic.trim()),
    }
}
