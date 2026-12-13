//! Spike: GLiNER (via gline-rs) on one real chapter.
//!
//! `cargo run --release -- <book.epub> <model dir> [chapter index]`
//! The model dir holds `tokenizer.json` and `onnx/<file>.onnx` (the first
//! `.onnx` found). Without a chapter index, the longest chapter is used.
//! Prints load time, inference time, and the entities found per label.

use std::collections::BTreeMap;
use std::time::Instant;

use gliner::model::pipeline::span::SpanMode;
use gliner::model::{GLiNER, input::text::TextInput, params::Parameters};
use orp::params::RuntimeParameters;

const LABELS: [&str; 5] = ["persona", "lugar", "obra u organización", "técnica", "concepto"];
/// GLiNER sees at most ~384 tokens a sequence: keep chunks well under that.
const CHUNK_WORDS: usize = 180;
const BATCH: usize = 8;

fn main() {
    let mut args = std::env::args().skip(1);
    let epub_path = args.next().expect("book.epub");
    let model_dir = args.next().expect("model dir");
    let chapter_arg: Option<usize> = args.next().map(|s| s.parse().expect("chapter index"));

    let epub = bl_epub::Epub::open(&epub_path).expect("open epub");
    let chapter_text = |i: usize| -> Vec<String> {
        epub.chapter(i)
            .map(|c| bl_epub::anchors::blocks(&c.body).into_iter().map(|b| b.text).collect())
            .unwrap_or_default()
    };
    let index = chapter_arg.unwrap_or_else(|| {
        (0..epub.spine.len())
            .max_by_key(|&i| chapter_text(i).iter().map(String::len).sum::<usize>())
            .expect("a chapter")
    });
    let chunks: Vec<String> = chapter_text(index).iter().flat_map(|t| chunk(t)).collect();
    let words: usize = chunks.iter().map(|c| c.split_whitespace().count()).sum();
    println!("{}: chapter {index}, {words} words, {} chunks", epub.meta.title, chunks.len());

    let onnx = std::fs::read_dir(format!("{model_dir}/onnx"))
        .expect("onnx dir")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "onnx"))
        .expect("an .onnx file");
    let t = Instant::now();
    // LABELS="a,b,c" overrides the default labels, to compare wordings.
    let labels_env = std::env::var("LABELS").ok();
    let labels: Vec<&str> = labels_env.as_deref().map(|l| l.split(',').collect()).unwrap_or(LABELS.to_vec());
    let model = GLiNER::<SpanMode>::new(
        Parameters::default(),
        RuntimeParameters::default(),
        &format!("{model_dir}/tokenizer.json"),
        &onnx.to_str().unwrap().to_string(),
    )
    .expect("load model");
    println!("model {} loaded in {:?}", onnx.display(), t.elapsed());

    // label -> entity text -> (count, best probability)
    let mut found: BTreeMap<String, BTreeMap<String, (usize, f32)>> = BTreeMap::new();
    let mut offsets_checked = 0usize;
    let t = Instant::now();
    for batch in chunks.chunks(BATCH) {
        let texts: Vec<&str> = batch.iter().map(String::as_str).collect();
        let input = TextInput::from_str(&texts, &labels).expect("input");
        let output = model.inference(input).expect("inference");
        for spans in &output.spans {
            for s in spans {
                // Do offsets index the input text as bytes? (needed to anchor marks)
                let (a, b) = s.offsets();
                if texts[s.sequence()].get(a..b) == Some(s.text()) {
                    offsets_checked += 1;
                }
                let e = found.entry(s.class().to_string()).or_default().entry(s.text().to_string()).or_insert((0, 0.0));
                e.0 += 1;
                e.1 = e.1.max(s.probability());
            }
        }
    }
    let elapsed = t.elapsed();
    let total: usize = found.values().flat_map(|m| m.values()).map(|v| v.0).sum();
    println!(
        "inference: {elapsed:?} ({:.0} words/s), {total} mentions, {offsets_checked} with byte offsets that match the text",
        words as f64 / elapsed.as_secs_f64()
    );
    for (label, ents) in &found {
        let mut v: Vec<_> = ents.iter().collect();
        v.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(b.1.1.total_cmp(&a.1.1)));
        println!("\n## {label} ({} distinct)", v.len());
        for (text, (n, p)) in v.iter().take(25) {
            println!("  {n:>3}x  {p:.2}  {text}");
        }
    }
}

/// A block split at sentence ends into chunks of at most ~CHUNK_WORDS words.
fn chunk(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for sentence in text.split_inclusive(['.', '?', '!']) {
        if !cur.is_empty() && cur.split_whitespace().count() + sentence.split_whitespace().count() > CHUNK_WORDS {
            out.push(std::mem::take(&mut cur).trim().to_string());
        }
        cur.push_str(sentence);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}
