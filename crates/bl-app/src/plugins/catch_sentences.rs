//! Catching sentences: `h` answers with a small reward and never stops the
//! voice. A quiet coin under the voice and a short flash on the sentence;
//! each catch close after the last one rings a little higher, so a run of
//! catches feels like a combo without a counter on screen.

use std::time::{Duration, Instant};

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "catch_sentences",
    name: "Atrapar frases",
    about: "Al resaltar con h suena una moneda bajita bajo la voz y la frase destella; varias seguidas suenan cada vez más agudas.",
    default_on: true,
};

/// How long the flash lasts.
pub const FLASH: Duration = Duration::from_millis(350);
/// Catches further apart than this start the combo again.
const COMBO_GAP: Duration = Duration::from_secs(90);
/// Each catch in a run raises the pitch by this much, up to `TOP`.
const STEP: f32 = 0.04;
const TOP: f32 = 1.4;

/// The run of catches so far.
#[derive(Debug, Default)]
pub struct Combo {
    count: u32,
    last: Option<Instant>,
}

impl Combo {
    /// A new catch at `now`: the playback speed (pitch) its coin rings at.
    pub fn catch(&mut self, now: Instant) -> f32 {
        let close = self.last.is_some_and(|l| now.duration_since(l) <= COMBO_GAP);
        self.count = if close { self.count + 1 } else { 0 };
        self.last = Some(now);
        (1.0 + STEP * self.count as f32).min(TOP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_catches_climb_and_a_pause_starts_again() {
        let mut c = Combo::default();
        let t = Instant::now();
        assert_eq!(c.catch(t), 1.0);
        assert!((c.catch(t + Duration::from_secs(10)) - 1.04).abs() < 1e-6);
        assert!((c.catch(t + Duration::from_secs(20)) - 1.08).abs() < 1e-6);
        assert_eq!(c.catch(t + Duration::from_secs(200)), 1.0, "a long pause starts the run again");
        let mut top = 0.0;
        for i in 0..30 {
            top = c.catch(t + Duration::from_secs(200 + i));
        }
        assert_eq!(top, TOP, "capped");
    }
}
