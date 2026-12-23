//! Plugins: features that live in their own module, behind one contract, and
//! that the reader can switch off in Settings.
//!
//! They are compiled in (no loading from disk: v1's SDK was dropped with the
//! rewrite). Each one declares a [`Manifest`]; the app calls it at a few
//! fixed hook points, and only when it is on:
//!
//! | Hook | Where | Plugins |
//! |---|---|---|
//! | the library opens / Space there | `library.rs` | `quick_start` |
//! | a stretch is heard to its end | `reader.rs` | `stretch_moment` |
//! | a sentence is highlighted | `reader.rs` | `catch_sentences` |
//! | the study screen opens / picks a kind | `study_view.rs` | `tutor`, `by_book` |
//! | a study turn comes up | `study_view.rs` | `true_false`, `find_the_lie`, `flip_card`, `timed_true_false`, `cloze`, `match_pairs`, `word_tiles` |
//! | the reader goes back to the library | `app.rs`, `library.rs` | `close_summary` |
//! | the library opens on a new week | `library.rs` | `weekly_recap` |
//!
//! A plugin's code reads the store and draws its own pieces; the host owns
//! the keys and the screens, so a plugin switched off leaves no trace.

use bl_store::Store;

pub mod catch_sentences;
pub mod by_book;
pub mod close_summary;
pub mod cloze;
pub mod find_the_lie;
pub mod flip_card;
pub mod match_pairs;
pub mod quick_start;
pub mod stretch_moment;
pub mod timed_true_false;
pub mod true_false;
pub mod tutor;
pub mod weekly_recap;
pub mod word_tiles;

/// What a plugin says about itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Manifest {
    pub id: &'static str,
    pub name: &'static str,
    /// One sentence for Settings.
    pub about: &'static str,
    pub default_on: bool,
}

/// Every plugin, in the order Settings lists them.
pub const ALL: [Manifest; 14] = [
    quick_start::MANIFEST,
    stretch_moment::MANIFEST,
    catch_sentences::MANIFEST,
    true_false::MANIFEST,
    find_the_lie::MANIFEST,
    flip_card::MANIFEST,
    timed_true_false::MANIFEST,
    cloze::MANIFEST,
    match_pairs::MANIFEST,
    word_tiles::MANIFEST,
    close_summary::MANIFEST,
    weekly_recap::MANIFEST,
    tutor::MANIFEST,
    by_book::MANIFEST,
];

/// Every exercise plugin: each one a way a study turn can ask (the clock
/// changes true/false). Tests switch them all off and one on.
#[cfg(test)]
pub const EXERCISES: [&str; 7] = [
    true_false::MANIFEST.id,
    find_the_lie::MANIFEST.id,
    flip_card::MANIFEST.id,
    timed_true_false::MANIFEST.id,
    cloze::MANIFEST.id,
    match_pairs::MANIFEST.id,
    word_tiles::MANIFEST.id,
];

/// A number from text, the same every time (which exercise a concept gets,
/// how its pieces are shuffled).
pub fn seed(text: &str) -> usize {
    text.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize))
}

/// The numbers 0..n in an order picked by `seed`, never the starting one
/// (for n > 1).
pub fn shuffled(n: usize, seed: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    let mut s = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    for i in (1..n).rev() {
        s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        order.swap(i, (s >> 33) % (i + 1));
    }
    if n > 1 && order.iter().enumerate().all(|(i, &o)| i == o) {
        order.rotate_left(1);
    }
    order
}

fn key(id: &str) -> String {
    format!("plugin:{id}")
}

/// Whether plugin `id` is on: its stored switch, else its default.
pub fn on(store: &Store, id: &str) -> bool {
    let default = ALL.iter().find(|m| m.id == id).is_some_and(|m| m.default_on);
    match store.setting(&key(id)).ok().flatten().as_deref().map(|v| v.trim_matches('"')) {
        Some("on") => true,
        Some("off") => false,
        _ => default,
    }
}

pub fn set(store: &Store, id: &str, on: bool) {
    let _ = store.set_setting(&key(id), if on { "on" } else { "off" });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_is_on_by_default_until_switched_off() {
        let s = Store::open_in_memory().unwrap();
        for m in ALL {
            assert_eq!(on(&s, m.id), m.default_on, "{}", m.id);
        }
        set(&s, ALL[0].id, false);
        assert!(!on(&s, ALL[0].id));
        set(&s, ALL[0].id, true);
        assert!(on(&s, ALL[0].id));
        let ids: std::collections::HashSet<_> = ALL.iter().map(|m| m.id).collect();
        assert_eq!(ids.len(), ALL.len(), "ids are unique");
        assert!(EXERCISES.iter().all(|e| ids.contains(e)));
    }

    #[test]
    fn a_shuffle_moves_something_and_loses_nothing() {
        for n in 2..7 {
            for seed in 0..50 {
                let o = shuffled(n, seed);
                let mut sorted = o.clone();
                sorted.sort();
                assert_eq!(sorted, (0..n).collect::<Vec<_>>());
                assert_ne!(o, sorted);
            }
        }
        assert_eq!(shuffled(1, 3), vec![0]);
    }
}
