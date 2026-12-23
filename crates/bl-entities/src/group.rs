//! Raw mentions into entities: the same name under one key, short forms of a
//! name joined to the long one (BookNLP's idea: «Juana» with «Juana de
//! Arco»), and each entity shown or hidden with the rule that hid it, so the
//! panel can list both.

use std::collections::{BTreeMap, HashMap};

use bl_store::entities::{EntityOverride, Mention};

use crate::Label;

#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    /// Stable within a book: label and normalized name (`person:juana de arco`).
    pub key: String,
    pub label: String,
    /// The most frequent spelling of the longest form.
    pub name: String,
    /// Other spellings and short forms, most frequent first.
    pub aliases: Vec<String>,
    /// Indices into the mentions given to [`group`], in their order.
    pub mentions: Vec<usize>,
    pub mean_probability: f32,
    /// `None` when shown.
    pub hidden: Option<Hidden>,
}

/// Why an entity is not highlighted. The panel writes it out.
#[derive(Debug, Clone, PartialEq)]
pub enum Hidden {
    /// A label for names, and this one starts in lower case.
    NotAName,
    LowConfidence { mean: f32, threshold: f32 },
    FewMentions { count: usize, min: usize },
    /// The reader removed it as a false positive.
    Removed,
}

const TITLES: &[&str] = &[
    "sr", "sra", "srta", "dr", "dra", "don", "doña", "señor", "señora", "señorita", "mr", "mrs", "ms", "miss", "sir",
    "madame", "monsieur", "mademoiselle", "lady", "lord",
];
const ARTICLES: &[&str] = &["el", "la", "los", "las", "un", "una", "lo", "the", "a", "an"];

/// The words of a mention, lower case, without surrounding punctuation, and
/// without a leading title (people) or article (concepts).
fn words(text: &str, label: &str) -> Vec<String> {
    let mut w: Vec<String> = text
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let drop: &[&str] = match label {
        "person" => TITLES,
        "concept" => ARTICLES,
        _ => &[],
    };
    while w.len() > 1 && drop.contains(&w[0].as_str()) {
        w.remove(0);
    }
    w
}

/// `short` appears in `long` as consecutive whole words.
fn contained(short: &[String], long: &[String]) -> bool {
    short.len() < long.len() && long.windows(short.len()).any(|w| w == short)
}

pub fn group(mentions: &[Mention], labels: &[Label], min_mentions: usize) -> Vec<Entity> {
    // label -> normalized words -> mention indices
    let mut buckets: BTreeMap<&str, BTreeMap<Vec<String>, Vec<usize>>> = BTreeMap::new();
    for (i, m) in mentions.iter().enumerate() {
        let w = words(&m.text, &m.label);
        if !w.is_empty() {
            buckets.entry(m.label.as_str()).or_default().entry(w).or_default().push(i);
        }
    }

    let mut out = Vec::new();
    for (label_key, forms) in buckets {
        let label = labels.iter().find(|l| l.key == label_key);
        // Short forms join a longer one only for people, and only when there
        // is one longest form to join («Malcolm» stays apart if the book has
        // both «Malcolm X» and «Malcolm Gladwell»). Not places or works: in
        // the full-book probe «París» went into «Ópera de París».
        let mut target: HashMap<&Vec<String>, &Vec<String>> = HashMap::new();
        if label_key == "person" {
            for short in forms.keys() {
                let longer: Vec<&Vec<String>> = forms.keys().filter(|l| contained(short, l)).collect();
                let longest: Vec<&Vec<String>> =
                    longer.iter().copied().filter(|l| !longer.iter().any(|o| contained(l, o))).collect();
                if let [only] = longest[..] {
                    target.insert(short, only);
                }
            }
        }
        let mut joined: BTreeMap<&Vec<String>, Vec<&Vec<String>>> = BTreeMap::new();
        for form in forms.keys() {
            joined.entry(target.get(form).copied().unwrap_or(form)).or_default().push(form);
        }

        for (head, members) in joined {
            let mut idx: Vec<usize> = members.iter().flat_map(|f| forms[*f].iter().copied()).collect();
            idx.sort_unstable();
            // Spellings, most frequent first; the name is the head's most frequent.
            let mut spellings: Vec<(String, usize, bool)> = Vec::new();
            for &i in &idx {
                let t = mentions[i].text.trim();
                let of_head = words(t, label_key) == *head;
                match spellings.iter_mut().find(|s| s.0 == t) {
                    Some(s) => s.1 += 1,
                    None => spellings.push((t.to_string(), 1, of_head)),
                }
            }
            // The head's spellings first, then written in mixed case (books
            // set names in capitals in headings: «VIZCONDE DE VALMONT»), then
            // the most frequent.
            let shouting = |t: &str| t.chars().any(char::is_alphabetic) && !t.chars().any(char::is_lowercase);
            spellings.sort_by(|a, b| b.2.cmp(&a.2).then(shouting(&a.0).cmp(&shouting(&b.0))).then(b.1.cmp(&a.1)));
            let name = spellings[0].0.clone();
            let aliases = spellings[1..].iter().map(|s| s.0.clone()).collect();
            let mean = (idx.iter().map(|&i| mentions[i].probability).sum::<f64>() / idx.len() as f64) as f32;
            let hidden = match label {
                Some(l) if l.proper_noun && !name.chars().next().is_some_and(char::is_uppercase) => Some(Hidden::NotAName),
                // A title alone («Madame») is not a person's name.
                Some(_) if label_key == "person" && head.len() == 1 && TITLES.contains(&head[0].as_str()) => {
                    Some(Hidden::NotAName)
                }
                Some(l) if mean < l.threshold => Some(Hidden::LowConfidence { mean, threshold: l.threshold }),
                // A label no longer in use: kept, never highlighted.
                None => Some(Hidden::LowConfidence { mean, threshold: 1.0 }),
                Some(l) if idx.len() < l.min_mentions.unwrap_or(min_mentions) => {
                    Some(Hidden::FewMentions { count: idx.len(), min: l.min_mentions.unwrap_or(min_mentions) })
                }
                _ => None,
            };
            out.push(Entity {
                key: format!("{label_key}:{}", head.join(" ")),
                label: label_key.to_string(),
                name,
                aliases,
                mentions: idx,
                mean_probability: mean,
                hidden,
            });
        }
    }
    out.sort_by(|a, b| b.mentions.len().cmp(&a.mentions.len()).then(a.key.cmp(&b.key)));
    out
}

/// The reader's corrections, over what the model found: another type is
/// always shown (the reader's word beats the thresholds), a removed entity
/// is hidden as removed. Keys stay the model's, so a correction survives the
/// book being processed again.
pub fn apply_overrides(entities: &mut [Entity], overrides: &HashMap<String, EntityOverride>) {
    for e in entities {
        match overrides.get(&e.key) {
            Some(EntityOverride::Removed) => e.hidden = Some(Hidden::Removed),
            Some(EntityOverride::Label(l)) => {
                e.label = l.clone();
                e.hidden = None;
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LABELS;

    fn m(text: &str, label: &str, p: f64) -> Mention {
        Mention {
            chapter_index: 0,
            block_id: "b0000".into(),
            start: 0,
            end: text.len() as i64,
            text: text.into(),
            label: label.into(),
            probability: p,
        }
    }

    fn find<'a>(es: &'a [Entity], key: &str) -> &'a Entity {
        es.iter().find(|e| e.key == key).unwrap_or_else(|| panic!("no {key} in {es:#?}"))
    }

    #[test]
    fn a_short_name_joins_its_one_long_form() {
        let ms = [m("Juana", "person", 0.9), m("Juana de Arco", "person", 0.9), m("Juana", "person", 0.9)];
        let es = group(&ms, LABELS, 3);
        assert_eq!(es.len(), 1);
        let e = &es[0];
        assert_eq!((e.key.as_str(), e.name.as_str()), ("person:juana de arco", "Juana de Arco"));
        assert_eq!(e.aliases, vec!["Juana"]);
        assert_eq!(e.mentions, vec![0, 1, 2]);
        assert_eq!(e.hidden, None);
    }

    #[test]
    fn a_short_name_with_two_long_forms_stays_apart() {
        let ms = [m("Malcolm", "person", 0.9), m("Malcolm X", "person", 0.9), m("Malcolm Gladwell", "person", 0.9)];
        assert_eq!(group(&ms, LABELS, 1).len(), 3);
    }

    #[test]
    fn a_chain_of_forms_joins_the_longest() {
        let ms = [m("Arco", "person", 0.9), m("Juana de Arco", "person", 0.9), m("de Arco", "person", 0.9)];
        let es = group(&ms, LABELS, 1);
        assert_eq!(es.len(), 1, "{es:#?}");
    }

    #[test]
    fn titles_and_punctuation_do_not_split_a_person() {
        let ms = [m("Sr. Sawyer", "person", 0.9), m("Sawyer,", "person", 0.9), m("«Sawyer»", "person", 0.9)];
        let es = group(&ms, LABELS, 3);
        assert_eq!(es.len(), 1);
        assert_eq!(es[0].key, "person:sawyer");
    }

    #[test]
    fn concepts_drop_articles_but_are_never_joined_by_containment() {
        let ms = [m("el carisma", "concept", 0.6), m("carisma", "concept", 0.6), m("poder divino", "concept", 0.6), m("poder", "concept", 0.6)];
        let es = group(&ms, LABELS, 1);
        assert_eq!(find(&es, "concept:carisma").mentions.len(), 2);
        assert_eq!(es.len(), 3);
    }

    #[test]
    fn places_and_works_are_never_joined_by_containment() {
        let ms = [m("París", "place", 0.9), m("Ópera de París", "place", 0.9), m("Prensa", "work", 0.9), m("La Prensa Libre", "work", 0.9)];
        assert_eq!(group(&ms, LABELS, 1).len(), 4);
    }

    #[test]
    fn the_name_prefers_mixed_case_over_capitals() {
        let ms = [m("VIZCONDE DE VALMONT", "person", 0.9), m("VIZCONDE DE VALMONT", "person", 0.9), m("Vizconde de Valmont", "person", 0.9)];
        assert_eq!(group(&ms, LABELS, 1)[0].name, "Vizconde de Valmont");
    }

    #[test]
    fn a_title_alone_is_not_a_name() {
        let ms = [m("Madame", "person", 0.9), m("Madame", "person", 0.9), m("Madame", "person", 0.9)];
        assert_eq!(group(&ms, LABELS, 3)[0].hidden, Some(Hidden::NotAName));
    }

    #[test]
    fn the_same_text_under_two_labels_is_two_entities() {
        let ms = [m("Harlem", "place", 0.9), m("Harlem", "work", 0.9)];
        assert_eq!(group(&ms, LABELS, 1).len(), 2);
    }

    #[test]
    fn each_hiding_rule_names_itself() {
        let ms = [
            m("niño", "person", 0.9),
            m("niño", "person", 0.9),
            m("niño", "person", 0.9),
            m("Phoenix", "place", 0.6),
            m("Phoenix", "place", 0.6),
            m("Phoenix", "place", 0.6),
            m("Lenin", "person", 0.9),
            m("Lenin", "person", 0.9),
            m("aura", "concept", 0.56),
            m("aura", "concept", 0.56),
            m("aura", "concept", 0.56),
        ];
        let es = group(&ms, LABELS, 3);
        assert_eq!(find(&es, "person:niño").hidden, Some(Hidden::NotAName));
        assert!(matches!(find(&es, "place:phoenix").hidden, Some(Hidden::LowConfidence { threshold, .. }) if threshold == 0.7));
        assert_eq!(find(&es, "person:lenin").hidden, Some(Hidden::FewMentions { count: 2, min: 3 }));
        assert_eq!(find(&es, "concept:aura").hidden, None, "concepts pass at 0.55");
    }

    #[test]
    fn a_label_no_longer_in_use_is_kept_but_hidden() {
        let ms = [m("X", "trait", 0.99), m("X", "trait", 0.99), m("X", "trait", 0.99)];
        let es = group(&ms, LABELS, 1);
        assert!(es[0].hidden.is_some());
    }

    #[test]
    fn entities_come_most_mentioned_first() {
        let ms = [m("Evita", "person", 0.9), m("Lenin", "person", 0.9), m("Lenin", "person", 0.9)];
        let es = group(&ms, LABELS, 1);
        assert_eq!(es[0].name, "Lenin");
    }

    #[test]
    fn corrections_win_over_the_model() {
        let ms: Vec<Mention> = ["Aura", "Aura", "Aura", "Madame", "Madame", "Madame", "Ninon", "Ninon", "Ninon"]
            .iter()
            .zip(["concept", "concept", "concept", "person", "person", "person", "person", "person", "person"])
            .map(|(t, l)| m(t, l, if *t == "Aura" { 0.3 } else { 0.9 }))
            .collect();
        let mut es = group(&ms, LABELS, 3);
        let overrides: HashMap<String, EntityOverride> = [
            ("concept:aura".to_string(), EntityOverride::Label("work".into())),
            ("person:ninon".to_string(), EntityOverride::Removed),
        ]
        .into();
        apply_overrides(&mut es, &overrides);
        let aura = find(&es, "concept:aura");
        assert_eq!((aura.label.as_str(), &aura.hidden), ("work", &None), "a new type is shown, low confidence or not");
        assert_eq!(find(&es, "person:ninon").hidden, Some(Hidden::Removed));
        assert_eq!(find(&es, "person:madame").hidden, Some(Hidden::NotAName), "the rest as the model left them");
    }
}
