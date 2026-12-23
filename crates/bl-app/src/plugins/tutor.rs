//! The tutor: it watches how each kind of exercise goes for this reader and
//! asks more of the ones that still teach (missed often) and fewer of the
//! ones already mastered (almost always right). Local, no model call.
//!
//! When the study screen opens it says what it changed since last time, in
//! a card above the first question; Settings switches it off (back to
//! taking turns between the kinds).

use std::collections::BTreeMap;

use bl_store::Store;

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "tutor",
    name: "Tutor",
    about: "Elige el tipo de ejercicio según cómo te va: más de los que fallas, menos de los que ya dominas. Al abrir el estudio dice qué ajustó.",
    default_on: true,
};

/// Where the last weights are kept, to say what changed.
const PROFILE_KEY: &str = "tutorProfile";
/// The answers it looks at: the last 30 days.
const WINDOW_MS: i64 = 30 * 86_400_000;
/// Fewer answers than this and a kind is not judged yet.
const SEEN: usize = 3;
/// Right this often over at least `MASTERED_AFTER` answers: mastered.
const MASTERED: f32 = 0.9;
const MASTERED_AFTER: usize = 8;
const MASTERED_WEIGHT: f32 = 0.4;
/// A change this big in a weight is worth saying.
const NOTABLE: f32 = 0.3;

/// The kinds the study screen asks today.
const KINDS: [&str; 6] = ["tf", "lie", "flip", "cloze", "match", "tiles"];

/// The name each kind has on screen.
pub fn kind_name(kind: &str) -> &'static str {
    match kind {
        "tf" => "Verdadero o falso",
        "lie" => "Encuentra la mentira",
        "flip" => "Recuerda y gira",
        "cloze" => "Completa la frase",
        "match" => "Empareja",
        "tiles" => "Construye la frase",
        _ => "otro ejercicio",
    }
}

/// How a kind has gone: answers and right ones.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Record {
    pub asked: usize,
    pub right: usize,
}

impl Record {
    /// Share right, pulled toward one half while there are few answers.
    fn rate(&self) -> f32 {
        (self.right as f32 + 1.0) / (self.asked as f32 + 2.0)
    }

    fn mastered(&self) -> bool {
        self.asked >= MASTERED_AFTER && self.rate() >= MASTERED
    }
}

/// How much a kind is wanted: 1 when unknown, `MASTERED_WEIGHT` when
/// mastered, more the more it is missed (up to 2).
pub fn weight(r: &Record) -> f32 {
    if r.asked < SEEN {
        1.0
    } else if r.mastered() {
        MASTERED_WEIGHT
    } else {
        (0.6 + (1.0 - r.rate()) * 2.0).clamp(MASTERED_WEIGHT, 2.0)
    }
}

/// Each kind's record over the window.
pub fn records(store: &Store, now: i64) -> BTreeMap<String, Record> {
    store
        .kind_records(now - WINDOW_MS)
        .unwrap_or_default()
        .into_iter()
        // Only today's kinds: v1's old ones (link, relic…) are not asked.
        .filter(|(k, _, _)| KINDS.contains(&k.as_str()))
        .map(|(k, asked, right)| (k, Record { asked, right }))
        .collect()
}

/// Weights of the kinds with a record.
pub fn profile(records: &BTreeMap<String, Record>) -> BTreeMap<String, f32> {
    records.iter().map(|(k, r)| (k.clone(), weight(r))).collect()
}

/// Which of `kinds` to ask: drawn by weight, the same for the same `roll`.
pub fn choose(kinds: &[&str], weights: &BTreeMap<String, f32>, roll: usize) -> usize {
    let ws: Vec<f32> = kinds.iter().map(|k| weights.get(*k).copied().unwrap_or(1.0)).collect();
    let total: f32 = ws.iter().sum();
    if kinds.len() <= 1 || total <= 0.0 {
        return 0;
    }
    let mut at = (roll % 10_000) as f32 / 10_000.0 * total;
    for (i, w) in ws.iter().enumerate() {
        if at < *w {
            return i;
        }
        at -= w;
    }
    kinds.len() - 1
}

/// What changed since `before`, as lines for the card: kinds asked more
/// (and why) and kinds asked less. With nothing before, what stands out now.
pub fn changes(before: Option<&BTreeMap<String, f32>>, records: &BTreeMap<String, Record>) -> Vec<String> {
    let now = profile(records);
    let mut out = Vec::new();
    for (kind, w) in &now {
        let r = records[kind];
        let pct = (r.right * 100 / r.asked.max(1)) as u32;
        let was = before.map_or(1.0, |b| b.get(kind).copied().unwrap_or(1.0));
        if (w - was).abs() < NOTABLE {
            continue;
        }
        let name = kind_name(kind);
        if r.mastered() {
            out.push(format!("Menos «{name}»: ya lo dominas ({pct} % bien)."));
        } else if *w > was {
            out.push(format!("Más «{name}»: todavía te cuesta ({pct} % bien)."));
        } else {
            out.push(format!("Algo menos «{name}»: ya te va mejor ({pct} % bien)."));
        }
    }
    out
}

/// Opening the study screen: the weights to choose by, and what the card
/// says. The weights are kept for next time.
pub fn open(store: &Store, now: i64) -> (BTreeMap<String, f32>, Vec<String>) {
    let records = records(store, now);
    let before: Option<BTreeMap<String, f32>> =
        store.setting(PROFILE_KEY).ok().flatten().and_then(|s| serde_json::from_str(&s).ok());
    let lines = changes(before.as_ref(), &records);
    let weights = profile(&records);
    if let Ok(json) = serde_json::to_string(&weights) {
        let _ = store.set_setting(PROFILE_KEY, &json);
    }
    (weights, lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(asked: usize, right: usize) -> Record {
        Record { asked, right }
    }

    #[test]
    fn missed_kinds_weigh_more_and_mastered_ones_less() {
        assert_eq!(weight(&rec(1, 0)), 1.0, "too few answers: not judged");
        assert_eq!(weight(&rec(20, 20)), MASTERED_WEIGHT);
        assert!(weight(&rec(10, 4)) > weight(&rec(10, 7)));
        assert!(weight(&rec(10, 4)) > 1.0);
    }

    #[test]
    fn the_draw_follows_the_weights() {
        let kinds = ["tf", "match"];
        let weights: BTreeMap<String, f32> = [("tf".to_string(), 0.4), ("match".to_string(), 1.6)].into();
        let matches = (0..1000).filter(|r| choose(&kinds, &weights, r * 10) == 1).count();
        assert!((750..850).contains(&matches), "about 80 % match: {matches}");
        assert_eq!(choose(&["tf"], &weights, 123), 0);
    }

    #[test]
    fn the_card_says_what_moved_and_why() {
        let records: BTreeMap<String, Record> =
            [("tf".to_string(), rec(20, 20)), ("match".to_string(), rec(10, 4)), ("cloze".to_string(), rec(10, 7))].into();
        let lines = changes(None, &records);
        assert!(lines.iter().any(|l| l.starts_with("Menos «Verdadero o falso»")), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("Más «Empareja»") && l.contains("40 %")), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("Completa")), "a small change is not said: {lines:?}");
        let same = changes(Some(&profile(&records)), &records);
        assert!(same.is_empty(), "nothing moved since last time: {same:?}");
    }
}
