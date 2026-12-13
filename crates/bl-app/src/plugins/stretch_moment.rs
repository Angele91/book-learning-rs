//! The end of a stretch, marked: when the voice reads a stretch to its end, a
//! card shows for a few seconds without stopping the voice (the stretch's
//! ring closes, the XP, how far into the chapter, and how the next one
//! opens). The reader also shows the stretch's progress as a bar.

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "stretch_moment",
    name: "Cierre del tramo",
    about: "Al terminar cada tramo, una tarjeta breve celebra el avance y anuncia el siguiente; la voz no se para.",
    default_on: true,
};

/// What the card says.
#[derive(Debug, Clone)]
pub struct Moment {
    pub title: String,
    /// This stretch's number in the chapter, from 1, and how many there are.
    pub n: usize,
    pub of: usize,
    pub today_ms: i64,
    pub goal_ms: i64,
    /// The next stretch: its title and the sentence it opens with.
    pub next: Option<(String, String)>,
}

/// How long the card stays.
pub const SHOWN_FOR: std::time::Duration = std::time::Duration::from_secs(7);

/// Today's reading, for the card.
pub fn today_ms(store: &bl_store::Store) -> i64 {
    let now = crate::measure::now_ms();
    let tz = crate::measure::tz_offset_min();
    let sessions = store.session_rows().unwrap_or_default();
    let goal = crate::prefs::daily_goal_ms(store);
    let guarded = store.guarded_days().unwrap_or_default();
    bl_core::stats::overview(&sessions, now, tz, goal, &guarded).today_ms
}
