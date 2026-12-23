//! The Kokoro-82M model (Apache-2.0) on this machine: its files, downloaded
//! once into the app's data folder, and speech from them.
//!
//! - The files: the ONNX model (fp16, 163 MB: on a Mac's CPU it is faster
//!   than the 8-bit one), four voices and the CMU dictionary, at fixed
//!   revisions so a download is always the same.
//! - The model is loaded the first time a sentence is asked for, and kept.
//! - Kokoro reads at most 510 phonemes at once: longer text is cut at its
//!   pauses and the pieces joined.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ort::{session::Session, value::Tensor};

use super::en::Dictionary;
use crate::{VoiceError, wav};

/// Kokoro's audio rate.
pub const SAMPLE_RATE: u32 = 24_000;
const MODEL_REV: &str = "1939ad2a8e416c0acfeecc08a694d14ef25f2231";
const DICT_REV: &str = "74790861f652b15e4ac49015a90074ad62a27690";
const ONNX: &str = "onnx/model_fp16.onnx";
const DICT: &str = "cmudict.dict";
/// The voice each language is read with.
pub const SPANISH_VOICE: &str = "ef_dora";
pub const ENGLISH_VOICE: &str = "af_heart";
const VOICES: [&str; 4] = [SPANISH_VOICE, "em_alex", ENGLISH_VOICE, "am_michael"];
/// Phonemes Kokoro takes at once (510 with the two ends).
const MAX_PHONEMES: usize = 500;
/// The size of a voice's style vector, and how many there are (one per length).
const STYLE: usize = 256;
const STYLES: usize = 510;

/// Kokoro's symbols and their ids (its tokenizer.json, without the regex).
const VOCAB: &[(char, i64)] = &[
    (';', 1), (':', 2), (',', 3), ('.', 4), ('!', 5), ('?', 6), ('—', 9), ('…', 10), ('"', 11), ('(', 12), (')', 13),
    ('“', 14), ('”', 15), (' ', 16), ('\u{303}', 17), ('ʣ', 18), ('ʥ', 19), ('ʦ', 20), ('ʨ', 21), ('ᵝ', 22),
    ('ꭧ', 23), ('A', 24), ('I', 25), ('O', 31), ('Q', 33), ('S', 35), ('T', 36), ('W', 39), ('Y', 41), ('ᵊ', 42),
    ('a', 43), ('b', 44), ('c', 45), ('d', 46), ('e', 47), ('f', 48), ('h', 50), ('i', 51), ('j', 52), ('k', 53),
    ('l', 54), ('m', 55), ('n', 56), ('o', 57), ('p', 58), ('q', 59), ('r', 60), ('s', 61), ('t', 62), ('u', 63),
    ('v', 64), ('w', 65), ('x', 66), ('y', 67), ('z', 68), ('ɑ', 69), ('ɐ', 70), ('ɒ', 71), ('æ', 72), ('β', 75),
    ('ɔ', 76), ('ɕ', 77), ('ç', 78), ('ɖ', 80), ('ð', 81), ('ʤ', 82), ('ə', 83), ('ɚ', 85), ('ɛ', 86), ('ɜ', 87),
    ('ɟ', 90), ('ɡ', 92), ('ɥ', 99), ('ɨ', 101), ('ɪ', 102), ('ʝ', 103), ('ɯ', 110), ('ɰ', 111), ('ŋ', 112),
    ('ɳ', 113), ('ɲ', 114), ('ɴ', 115), ('ø', 116), ('ɸ', 118), ('θ', 119), ('œ', 120), ('ɹ', 123), ('ɾ', 125),
    ('ɻ', 126), ('ʁ', 128), ('ɽ', 129), ('ʂ', 130), ('ʃ', 131), ('ʈ', 132), ('ʧ', 133), ('ʊ', 135), ('ʋ', 136),
    ('ʌ', 138), ('ɣ', 139), ('ɤ', 140), ('χ', 142), ('ʎ', 143), ('ʒ', 147), ('ʔ', 148), ('ˈ', 156), ('ˌ', 157),
    ('ː', 158), ('ʰ', 162), ('ʲ', 164), ('↓', 169), ('→', 171), ('↗', 172), ('↘', 173), ('ᵻ', 177),
];

/// Every file, as (path under the folder, where it comes from).
fn files() -> Vec<(String, String)> {
    let hf = |f: &str| format!("https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/{MODEL_REV}/{f}");
    let mut out = vec![(ONNX.to_string(), hf(ONNX))];
    for v in VOICES {
        let f = format!("voices/{v}.bin");
        out.push((f.clone(), hf(&f)));
    }
    out.push((DICT.into(), format!("https://raw.githubusercontent.com/cmusphinx/cmudict/{DICT_REV}/cmudict.dict")));
    out
}

/// Where the model lives under the app's data folder.
pub fn dir(data: &Path) -> PathBuf {
    data.join("models").join("kokoro-82m")
}

pub fn files_ready(dir: &Path) -> bool {
    files().iter().all(|(f, _)| dir.join(f).is_file())
}

/// Downloads what is missing; `progress(done, total)` in bytes (`total` 0
/// until the sizes are known). Each file goes to `.part` first.
pub fn download(dir: &Path, mut progress: impl FnMut(u64, u64)) -> Result<(), VoiceError> {
    let err = |e: String| VoiceError::Kokoro(format!("download: {e}"));
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(None)
        .build()
        .map_err(|e| err(e.to_string()))?;
    let mut responses = Vec::new();
    for (f, url) in files().into_iter().filter(|(f, _)| !dir.join(f).is_file()) {
        let res = client.get(&url).send().and_then(|r| r.error_for_status()).map_err(|e| err(format!("{f}: {e}")))?;
        responses.push((f, res));
    }
    let total: u64 = responses.iter().filter_map(|(_, r)| r.content_length()).sum();
    let mut done = 0u64;
    progress(done, total);
    for (f, mut res) in responses {
        let path = dir.join(&f);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| err(e.to_string()))?;
        }
        let part = path.with_extension("part");
        let mut out = fs::File::create(&part).map_err(|e| err(e.to_string()))?;
        let mut buf = vec![0u8; 1 << 16];
        loop {
            let n = res.read(&mut buf).map_err(|e| err(format!("{f}: {e}")))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| err(e.to_string()))?;
            done += n as u64;
            progress(done, total);
        }
        out.sync_all().map_err(|e| err(e.to_string()))?;
        fs::rename(&part, &path).map_err(|e| err(e.to_string()))?;
    }
    Ok(())
}

/// The model, loaded.
pub struct Kokoro {
    session: Mutex<Session>,
    voices: HashMap<String, Vec<f32>>,
    dict: Dictionary,
}

impl Kokoro {
    pub fn load(dir: &Path) -> Result<Kokoro, VoiceError> {
        let err = |e: String| VoiceError::Kokoro(e);
        let session = Session::builder()
            .and_then(|b| b.commit_from_file(dir.join(ONNX)))
            .map_err(|e| err(format!("model: {e}")))?;
        let mut voices = HashMap::new();
        for v in VOICES {
            let bytes = fs::read(dir.join(format!("voices/{v}.bin"))).map_err(|e| err(format!("{v}: {e}")))?;
            let table: Vec<f32> =
                bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            if table.len() < STYLE * STYLES {
                return Err(err(format!("{v}: too short")));
            }
            voices.insert(v.to_string(), table);
        }
        let dict = Dictionary::parse(&fs::read_to_string(dir.join(DICT)).map_err(|e| err(format!("dictionary: {e}")))?);
        Ok(Kokoro { session: Mutex::new(session), voices, dict })
    }

    /// The phonemes Kokoro reads for `text` in `lang` (none for a language
    /// it has no phonemizer for here).
    pub fn phonemes(&self, text: &str, lang: &str) -> Option<String> {
        let lang = lang.to_ascii_lowercase();
        if lang.starts_with("es") || lang == "spa" {
            Some(super::es::phonemize(text))
        } else if lang.starts_with("en") || lang == "eng" {
            Some(self.dict.phonemize(text))
        } else {
            None
        }
    }

    /// `text` read in `lang`, as a 24 kHz mono 16-bit WAV.
    pub fn speak(&self, text: &str, lang: &str) -> Result<Vec<u8>, VoiceError> {
        let phonemes = self
            .phonemes(text, lang)
            .ok_or_else(|| VoiceError::Kokoro(format!("no local voice for the language «{lang}»")))?;
        let voice = if lang.to_ascii_lowercase().starts_with("en") { ENGLISH_VOICE } else { SPANISH_VOICE };
        let mut samples = Vec::new();
        for piece in pieces(&phonemes) {
            samples.extend(self.synthesize(&piece, voice)?);
        }
        if samples.is_empty() {
            return Err(VoiceError::Kokoro("nothing to say".into()));
        }
        let pcm: Vec<u8> =
            samples.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
        Ok(wav::from_pcm16(&pcm, SAMPLE_RATE))
    }

    fn synthesize(&self, phonemes: &str, voice: &str) -> Result<Vec<f32>, VoiceError> {
        let err = |e: String| VoiceError::Kokoro(e);
        let mut ids = vec![0i64];
        ids.extend(phonemes.chars().filter_map(|c| VOCAB.iter().find(|(v, _)| *v == c).map(|(_, id)| *id)));
        ids.push(0);
        if ids.len() <= 2 {
            return Ok(Vec::new());
        }
        let table = self.voices.get(voice).ok_or_else(|| err(format!("no voice {voice}")))?;
        let row = (ids.len() - 2).min(STYLES - 1);
        let style = table[row * STYLE..(row + 1) * STYLE].to_vec();
        let n = ids.len();
        let ids = Tensor::from_array(([1usize, n], ids)).map_err(|e| err(e.to_string()))?;
        let style = Tensor::from_array(([1usize, STYLE], style)).map_err(|e| err(e.to_string()))?;
        let speed = Tensor::from_array(([1usize], vec![1.0f32])).map_err(|e| err(e.to_string()))?;
        let inputs = ort::inputs! { "input_ids" => ids, "style" => style, "speed" => speed }.map_err(|e| err(e.to_string()))?;
        let session = self.session.lock().unwrap();
        let outputs = session.run(inputs).map_err(|e| err(e.to_string()))?;
        let wave = outputs[0].try_extract_tensor::<f32>().map_err(|e| err(e.to_string()))?;
        Ok(wave.iter().copied().collect())
    }
}

/// Phonemes cut at pauses (or, failing that, spaces) into pieces Kokoro
/// takes whole.
fn pieces(phonemes: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest: Vec<char> = phonemes.chars().collect();
    while rest.len() > MAX_PHONEMES {
        let window = &rest[..MAX_PHONEMES];
        let cut = window
            .iter()
            .rposition(|c| ".,;:!?—…".contains(*c))
            .or_else(|| window.iter().rposition(|c| *c == ' '))
            .map_or(MAX_PHONEMES, |i| i + 1);
        out.push(rest[..cut].iter().collect::<String>().trim().to_string());
        rest.drain(..cut);
    }
    let last: String = rest.into_iter().collect();
    if !last.trim().is_empty() {
        out.push(last.trim().to_string());
    }
    out
}

/// Where the app keeps its data, set once at start.
static DATA: OnceLock<PathBuf> = OnceLock::new();
static ENGINE: Mutex<Option<Arc<Kokoro>>> = Mutex::new(None);
static DOWNLOAD: Mutex<Download> = Mutex::new(Download::Idle);

/// Where the model is in being fetched.
#[derive(Debug, Clone, PartialEq)]
pub enum Download {
    Idle,
    /// (bytes done, total).
    Running(u64, u64),
    Failed(String),
}

/// Tells the local voice where the app's data folder is.
pub fn set_data_dir(data: &Path) {
    let _ = DATA.set(data.to_path_buf());
}

/// The model's files are all on disk.
pub fn ready() -> bool {
    DATA.get().is_some_and(|d| files_ready(&dir(d)))
}

pub fn download_status() -> Download {
    DOWNLOAD.lock().unwrap().clone()
}

/// Fetches the model in the background unless it is there or on its way.
pub fn start_download() {
    let Some(data) = DATA.get().cloned() else { return };
    {
        let mut d = DOWNLOAD.lock().unwrap();
        if matches!(*d, Download::Running(..)) || files_ready(&dir(&data)) {
            return;
        }
        *d = Download::Running(0, 0);
    }
    std::thread::spawn(move || {
        let r = download(&dir(&data), |done, total| *DOWNLOAD.lock().unwrap() = Download::Running(done, total));
        *DOWNLOAD.lock().unwrap() = match r {
            Ok(()) => Download::Idle,
            Err(e) => Download::Failed(e.to_string()),
        };
    });
}

/// The loaded model, loading it the first time (None until it is
/// downloaded, or if it cannot load).
pub fn engine() -> Option<Arc<Kokoro>> {
    let mut e = ENGINE.lock().unwrap();
    if e.is_none() && ready() {
        let data = DATA.get()?;
        match Kokoro::load(&dir(data)) {
            Ok(k) => *e = Some(Arc::new(k)),
            Err(err) => eprintln!("kokoro: {err}"),
        }
    }
    e.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the model on disk (BL_KOKORO_DIR, or the app's data folder),
    /// Kokoro reads Spanish and English; skipped without it.
    #[test]
    fn the_model_reads_both_languages() {
        let dir = std::env::var("BL_KOKORO_DIR").map(PathBuf::from).unwrap_or_else(|_| {
            dir(&PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Application Support/book-learning-rs"))
        });
        if !files_ready(&dir) {
            eprintln!("no Kokoro model in {}; skipped", dir.display());
            return;
        }
        let k = Kokoro::load(&dir).unwrap();
        for (text, lang) in [("Hola, ¿cómo estás?", "es"), ("Hello, how are you?", "en")] {
            let wav = k.speak(text, lang).unwrap();
            let clip = crate::wav::decode(&wav).unwrap();
            assert_eq!(clip.rate, SAMPLE_RATE);
            let secs = clip.samples.len() as f32 / SAMPLE_RATE as f32;
            assert!((0.5..5.0).contains(&secs), "{text}: {secs}s");
        }
        assert!(k.speak("Bonjour", "fr").is_err(), "no French here: the system voice reads it");
    }

    #[test]
    fn long_phonemes_are_cut_at_pauses() {
        let sentence = "ˈola kˈomo estˈas, ".repeat(40);
        let ps = pieces(&sentence);
        assert!(ps.len() > 1);
        assert!(ps.iter().all(|p| p.chars().count() <= MAX_PHONEMES));
        assert!(ps[0].ends_with(','), "cut after a pause: {}", ps[0]);
        assert_eq!(pieces("ˈola").len(), 1);
    }

    #[test]
    fn every_symbol_the_phonemizers_write_is_in_the_vocabulary() {
        let es = super::super::es::phonemize("¿Quién llegó? El niño, la guerra y el pingüino; mil ochocientos.");
        for c in es.chars().filter(|c| *c != '?') {
            assert!(VOCAB.iter().any(|(v, _)| *v == c), "{c:?} in «{es}»");
        }
    }
}
