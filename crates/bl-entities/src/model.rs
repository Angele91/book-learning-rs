//! The model files: not shipped with the app, downloaded from HuggingFace
//! the first time, with progress the reader can see.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{Error, Result};

/// `knowledgator/gliner-x-base`, quantized: multilingual, 303 MB, ~900
/// words/s on a Mac's CPU. `gliner_multi-v2.1`'s int8
/// file found nothing in the spike.
pub const REPO: &str = "knowledgator/gliner-x-base";
/// Stored with each finished chapter: a chapter done with another model is
/// done again.
pub const MODEL_ID: &str = "gliner-x-base/model_quantized";
pub const TOKENIZER: &str = "tokenizer.json";
pub const ONNX: &str = "onnx/model_quantized.onnx";
const FILES: [&str; 2] = [TOKENIZER, ONNX];

/// Where the model lives under the app's data folder.
pub fn dir(data: &Path) -> PathBuf {
    data.join("models").join("gliner-x-base")
}

pub fn files_ready(dir: &Path) -> bool {
    FILES.iter().all(|f| dir.join(f).is_file())
}

/// Downloads the files that are missing. `progress(done, total)` gets bytes
/// across all of them (`total` is 0 until the server says the sizes). Each
/// file is written to `.part` and renamed when whole, so a download cut
/// short never looks ready.
pub fn download(dir: &Path, mut progress: impl FnMut(u64, u64)) -> Result<()> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        // The model is hundreds of MB: no limit on the whole transfer.
        .timeout(None)
        .build()
        .map_err(|e| Error::Download(e.to_string()))?;
    let missing: Vec<&str> = FILES.iter().copied().filter(|f| !dir.join(f).is_file()).collect();
    let mut responses = Vec::new();
    for f in &missing {
        let url = format!("https://huggingface.co/{REPO}/resolve/main/{f}");
        let res = client
            .get(&url)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| Error::Download(format!("{f}: {e}")))?;
        responses.push((*f, res));
    }
    let total: u64 = responses.iter().filter_map(|(_, r)| r.content_length()).sum();
    let mut done = 0u64;
    progress(done, total);
    for (f, mut res) in responses {
        let path = dir.join(f);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let part = path.with_extension("part");
        let mut out = fs::File::create(&part)?;
        let mut buf = vec![0u8; 1 << 16];
        loop {
            let n = res.read(&mut buf).map_err(|e| Error::Download(format!("{f}: {e}")))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            done += n as u64;
            progress(done, total);
        }
        out.sync_all()?;
        fs::rename(&part, &path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_without_both_files_is_not_ready() {
        let d = std::env::temp_dir().join(format!("bl-entities-model-{}", std::process::id()));
        fs::create_dir_all(d.join("onnx")).unwrap();
        fs::write(d.join(TOKENIZER), "{}").unwrap();
        assert!(!files_ready(&d));
        fs::write(d.join("onnx/model_quantized.part"), "half").unwrap();
        assert!(!files_ready(&d), "a .part file is not the model");
        fs::write(d.join(ONNX), "x").unwrap();
        assert!(files_ready(&d));
        fs::remove_dir_all(&d).unwrap();
    }
}
