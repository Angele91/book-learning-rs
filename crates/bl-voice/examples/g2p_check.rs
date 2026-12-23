//! Compares the phonemizers with reference phonemes, word by word.
//! `cargo run -p bl-voice --example g2p_check -- es <file.jsonl>`, each line
//! `{"text": …, "ph": …}`. Differences the rules choose on purpose (seseo,
//! yeísmo, open e/o, secondary stress) are not counted.

use std::collections::HashMap;

fn norm(s: &str) -> String {
    if std::env::args().nth(1).as_deref() == Some("en") {
        return s.replace('ˌ', "");
    }
    s.replace('θ', "s").replace('ʎ', "ʝ").replace('ɛ', "e").replace('ɔ', "o").replace('ˌ', "").replace('ŋ', "n")
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| c.is_whitespace() || ",.;:!?¿¡—…()\"“”".contains(c)).filter(|w| !w.is_empty()).map(norm).collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (lang, file) = (&a[1], &a[2]);
    let mut same = 0;
    let mut total = 0;
    let mut skipped = 0;
    let mut wrong: HashMap<(String, String), usize> = HashMap::new();
    // English: the CMU dictionary's path in CMUDICT.
    let dict = (lang == "en").then(|| {
        let path = std::env::var("CMUDICT").expect("CMUDICT=<path to cmudict.dict>");
        bl_voice::kokoro::en::Dictionary::parse(&std::fs::read_to_string(path).unwrap())
    });
    for line in std::fs::read_to_string(file).unwrap().lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let text = v["text"].as_str().unwrap();
        let want = words(v["ph"].as_str().unwrap());
        let got = words(&match lang.as_str() {
            "es" => bl_voice::kokoro::es::phonemize(text),
            "en" => dict.as_ref().unwrap().phonemize(text),
            other => panic!("no phonemizer for {other}"),
        });
        if want.len() != got.len() {
            skipped += 1;
            continue;
        }
        for (w, g) in want.iter().zip(&got) {
            total += 1;
            if w == g {
                same += 1;
            } else {
                *wrong.entry((g.clone(), w.clone())).or_default() += 1;
            }
        }
    }
    println!("{same}/{total} words the same ({:.1}%), {skipped} sentences not aligned", 100.0 * same as f64 / total as f64);
    let mut w: Vec<_> = wrong.into_iter().collect();
    w.sort_by_key(|x| std::cmp::Reverse(x.1));
    for ((g, want), n) in w.iter().take(60) {
        println!("{n:3}  got {g:<20} want {want}");
    }
}
