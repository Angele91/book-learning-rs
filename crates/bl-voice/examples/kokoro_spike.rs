//! Spike: Kokoro from Rust. `cargo run -p bl-voice --example kokoro_spike --
//! <dir> <voice> <out.wav> <phonemes>`; <dir> holds onnx/ and voices/.

use std::time::Instant;

use ort::{session::Session, value::Tensor};

const VOCAB: &str = r#"{"$": 0, ";": 1, ":": 2, ",": 3, ".": 4, "!": 5, "?": 6, "—": 9, "…": 10, "\"": 11, "(": 12, ")": 13, "“": 14, "”": 15, " ": 16, "̃": 17, "ʣ": 18, "ʥ": 19, "ʦ": 20, "ʨ": 21, "ᵝ": 22, "ꭧ": 23, "A": 24, "I": 25, "O": 31, "Q": 33, "S": 35, "T": 36, "W": 39, "Y": 41, "ᵊ": 42, "a": 43, "b": 44, "c": 45, "d": 46, "e": 47, "f": 48, "h": 50, "i": 51, "j": 52, "k": 53, "l": 54, "m": 55, "n": 56, "o": 57, "p": 58, "q": 59, "r": 60, "s": 61, "t": 62, "u": 63, "v": 64, "w": 65, "x": 66, "y": 67, "z": 68, "ɑ": 69, "ɐ": 70, "ɒ": 71, "æ": 72, "β": 75, "ɔ": 76, "ɕ": 77, "ç": 78, "ɖ": 80, "ð": 81, "ʤ": 82, "ə": 83, "ɚ": 85, "ɛ": 86, "ɜ": 87, "ɟ": 90, "ɡ": 92, "ɥ": 99, "ɨ": 101, "ɪ": 102, "ʝ": 103, "ɯ": 110, "ɰ": 111, "ŋ": 112, "ɳ": 113, "ɲ": 114, "ɴ": 115, "ø": 116, "ɸ": 118, "θ": 119, "œ": 120, "ɹ": 123, "ɾ": 125, "ɻ": 126, "ʁ": 128, "ɽ": 129, "ʂ": 130, "ʃ": 131, "ʈ": 132, "ʧ": 133, "ʊ": 135, "ʋ": 136, "ʌ": 138, "ɣ": 139, "ɤ": 140, "χ": 142, "ʎ": 143, "ʒ": 147, "ʔ": 148, "ˈ": 156, "ˌ": 157, "ː": 158, "ʰ": 162, "ʲ": 164, "↓": 169, "→": 171, "↗": 172, "↘": 173, "ᵻ": 177}"#;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (dir, voice, out, phonemes) = (&a[1], &a[2], &a[3], &a[4]);
    let model = std::env::var("MODEL").unwrap_or("model_quantized".into());
    let vocab: std::collections::HashMap<String, i64> = serde_json::from_str(VOCAB).unwrap();
    let mut ids = vec![0i64];
    ids.extend(phonemes.chars().filter_map(|c| vocab.get(&c.to_string()).copied()));
    ids.push(0);
    let bytes = std::fs::read(format!("{dir}/voices/{voice}.bin")).unwrap();
    let table: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let row = (ids.len() - 2).min(509);
    let style = table[row * 256..(row + 1) * 256].to_vec();

    let t = Instant::now();
    let session = Session::builder().unwrap().commit_from_file(format!("{dir}/onnx/{model}.onnx")).unwrap();
    println!("load {:?}", t.elapsed());
    let n = ids.len();
    let t = Instant::now();
    let inputs = ort::inputs! {
        "input_ids" => Tensor::from_array(([1usize, n], ids)).unwrap(),
        "style" => Tensor::from_array(([1usize, 256], style)).unwrap(),
        "speed" => Tensor::from_array(([1usize], vec![1.0f32])).unwrap(),
    }
    .unwrap();
    let outputs = session.run(inputs).unwrap();
    let wave = outputs[0].try_extract_tensor::<f32>().unwrap();
    let samples: Vec<f32> = wave.iter().copied().collect();
    let secs = samples.len() as f32 / 24_000.0;
    println!("{} tokens → {secs:.2}s of audio in {:?}", n, t.elapsed());
    let pcm: Vec<u8> = samples.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
    std::fs::write(out, bl_voice::wav::from_pcm16(&pcm, 24_000)).unwrap();
}
