//! The voice models, downloaded once into a folder of the app's own (Godot: `OS.get_user_data_dir()`).
//!
//! Each file is checked against its sha256 while it arrives; it gets its name only once the hash matches, so a
//! file in the folder is always whole. Ported from llm_pal's downloader (same author).
//!
//! Shared module: near the same as llm_pal `pal/src/downloader.rs`; a change here belongs there too.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::{Error, Result};

const HF: &str = "https://huggingface.co";

/// A connection that sends nothing for this long is given up.
const STALL: Duration = Duration::from_secs(30);

/// Bytes of the running download, both 0 without one. `total` stays 0 if a server doesn't tell a file's size.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
}

/// Path in the model folder, URL (relative ones are on Hugging Face), sha256.
type Entry = (&'static str, &'static str, &'static str);

/// Silero VAD, MIT.
pub const SILERO: &str = "silero_vad.onnx";
/// Parakeet TDT 0.6B v3 by NVIDIA, int8 ONNX export by istupakov, CC-BY-4.0. The export of the tag
/// `onnx-asr-v0.13`: the newer one (December 2026) is not tested with parakeet-rs.
pub const PARAKEET: &str = "parakeet-tdt-0.6b-v3";

const CATALOG: [Entry; 4] = [
    (
        SILERO,
        "https://github.com/snakers4/silero-vad/raw/bfdc0193023f121ea5b3cc7b176dbed570a68a59/src/silero_vad/data/silero_vad.onnx",
        "1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3",
    ),
    (
        "parakeet-tdt-0.6b-v3/encoder-model.int8.onnx",
        "istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/a332dd0b85e0d8c8486ef1b833aea3e89213d725/encoder-model.int8.onnx",
        "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09",
    ),
    (
        "parakeet-tdt-0.6b-v3/decoder_joint-model.int8.onnx",
        "istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/a332dd0b85e0d8c8486ef1b833aea3e89213d725/decoder_joint-model.int8.onnx",
        "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70",
    ),
    (
        "parakeet-tdt-0.6b-v3/vocab.txt",
        "istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/a332dd0b85e0d8c8486ef1b833aea3e89213d725/vocab.txt",
        "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
    ),
];

/// True when every voice model is in `dir`.
pub fn ready(dir: &Path) -> bool {
    CATALOG.iter().all(|(path, ..)| dir.join(path).exists())
}

/// Downloads every voice model missing in `dir`. Setting `stop` ends it within a read.
pub fn ensure(dir: &Path, stop: &AtomicBool, progress: &Progress) -> Result<()> {
    let result = fetch_missing(dir, stop, progress);
    progress.done.store(0, Ordering::Relaxed);
    progress.total.store(0, Ordering::Relaxed);
    result
}

fn fetch_missing(dir: &Path, stop: &AtomicBool, progress: &Progress) -> Result<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(STALL))
        .timeout_recv_response(Some(STALL))
        .timeout_per_read(Some(STALL))
        .build()
        .into();
    let missing: Vec<_> = CATALOG
        .iter()
        .filter(|(path, ..)| !dir.join(path).exists())
        .map(|(path, url, sha256)| (*path, full_url(url), *sha256))
        .collect();
    let total = missing.iter().map(|(_, url, _)| remote_size(&agent, url)).sum::<Option<u64>>();
    progress.total.store(total.unwrap_or(0), Ordering::Relaxed);
    for (name, url, sha256) in missing {
        eprintln!("guitar_pal: downloading {name}");
        if let Err(e) = download(&agent, &url, &dir.join(name), sha256, stop, progress) {
            return Err(Error::Download(if stop.load(Ordering::Relaxed) {
                "stopped".into()
            } else {
                format!("{name}: {e}")
            }));
        }
    }
    Ok(())
}

fn full_url(url: &str) -> String {
    if url.starts_with("https://") { url.to_string() } else { format!("{HF}/{url}") }
}

/// The file's size, asked uncompressed as it is counted while downloading.
fn remote_size(agent: &ureq::Agent, url: &str) -> Option<u64> {
    let response = agent.head(url).header("Accept-Encoding", "identity").call().ok()?;
    response.headers().get("content-length")?.to_str().ok()?.parse().ok()
}

fn download(
    agent: &ureq::Agent,
    url: &str,
    path: &Path,
    sha256: &str,
    stop: &AtomicBool,
    progress: &Progress,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let part = path.with_extension("part");
    let mut body = agent.get(url).call()?.into_body().into_reader();
    let mut file = File::create(&part)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    loop {
        if stop.load(Ordering::Relaxed) {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err("stopped".into());
        }
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        progress.done.fetch_add(n as u64, Ordering::Relaxed);
    }
    file.sync_all()?;
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("sha256 {got}, expected {sha256}").into());
    }
    std::fs::rename(&part, path)?;
    Ok(())
}

/// Where the ignored tests find the models: `GUITAR_PAL_MODELS`, else a folder in the temp dir.
#[cfg(test)]
pub(crate) fn test_models() -> std::path::PathBuf {
    std::env::var("GUITAR_PAL_MODELS").map_or_else(|_| std::env::temp_dir().join("guitar_pal_models"), Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_holds_silero_and_parakeet() {
        assert!(CATALOG.iter().any(|(p, ..)| *p == SILERO));
        assert_eq!(CATALOG.iter().filter(|(p, ..)| p.starts_with(PARAKEET)).count(), 3);
        for (_, url, sha256) in CATALOG {
            assert!(full_url(url).starts_with("https://"));
            assert!(sha256.len() == 64 && sha256.chars().all(|c| c.is_ascii_hexdigit()));
        }
        assert!(!ready(Path::new("/nonexistent")));
    }

    #[test]
    #[ignore = "downloads about 700 MB"]
    fn downloads_the_models() {
        let dir = test_models();
        ensure(&dir, &AtomicBool::new(false), &Progress::default()).unwrap();
        assert!(ready(&dir));
    }
}
