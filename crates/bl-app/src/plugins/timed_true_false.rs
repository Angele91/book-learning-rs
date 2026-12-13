//! True or false against the clock: a bar empties while the statement is
//! up, and when it runs out the turn counts as a miss.

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "timed_true_false",
    name: "Verdadero o falso con cuenta atrás",
    about: "En el estudio, el verdadero o falso tiene una barra de tiempo; si se acaba, cuenta como fallo.",
    default_on: true,
};

/// How long a statement stays up.
pub const SECONDS: i64 = 12;

/// What is left of the time, 1 at the start and 0 at the end.
pub fn left(deadline: i64, now: i64) -> f32 {
    ((deadline - now) as f32 / (SECONDS * 1000) as f32).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_empties_over_the_seconds() {
        assert_eq!(left(SECONDS * 1000, 0), 1.0);
        assert_eq!(left(SECONDS * 1000, SECONDS * 500), 0.5);
        assert_eq!(left(1000, 5000), 0.0);
    }
}
