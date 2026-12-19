//! The voice thread: downloads the models if needed, then listens to the dry microphone at 16 kHz.
//!
//! ```text
//! listen thread ─16 kHz ring─▶ Silero VAD ─▶ Segmenter ─utterance─▶ Parakeet ([voice.stt], mq-bridge-onnx)
//!   ─text─▶ voice::Grammar ─▶ Commands on [fx.control];  what was heard ─▶ [voice.status]
//! ```

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fx::looper::LoopState;
use mq_bridge::models::Endpoint;
use mq_bridge::{Caller, CanonicalMessage, Publisher, Route};
use serde::{Deserialize, Serialize};

use crate::control::Command;
use crate::downloader::{self, PARAKEET, Progress, SILERO};
use crate::looper::Desk;
use crate::music::pcm_message;
use crate::vad::{CHUNK, Segmenter, SileroVad};
use crate::voice::{Grammar, Intent};
use crate::{Error, Result};

const NAME: &str = "voice_stt";
const REQUESTS: &str = "voice.stt";
/// Parakeet loads while the route starts; on a phone that takes well over mq-bridge's default of 5 s.
const STARTUP_MS: u64 = 120_000;
const IDLE: Duration = Duration::from_millis(10);

/// What travels on `[voice.status]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VoiceStatus {
    /// The models are coming; `Guitar::voice_progress` tells how far.
    Downloading,
    Ready,
    /// `understood` is false when the words held no command.
    Heard {
        text: String,
        understood: bool,
    },
    Failed {
        message: String,
    },
}

impl VoiceStatus {
    fn to_message(&self) -> CanonicalMessage {
        CanonicalMessage::from(serde_json::to_string(self).unwrap_or_default())
    }
}

/// What the voice thread works with, all of it from the `Guitar`.
pub(crate) struct Ears {
    pub models: PathBuf,
    pub mic: Arc<Mutex<rtrb::Consumer<f32>>>,
    pub wake: Arc<AtomicBool>,
    pub progress: Arc<Progress>,
    pub desk: Arc<Mutex<Desk>>,
    pub loop_state: Option<Arc<LoopState>>,
    pub commands: Publisher,
    pub status: Publisher,
}

pub(crate) struct Voice {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Voice {
    pub fn start(ears: Ears) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("guitar-voice".into())
            .spawn(move || {
                if let Err(e) = run(&ears, &stopped)
                    && !stopped.load(Ordering::Relaxed)
                {
                    eprintln!("guitar_pal: voice: {e}");
                    report(&ears.status, VoiceStatus::Failed { message: e.to_string() });
                }
            })
            .ok();
        Self { stop, thread }
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn report(status: &Publisher, s: VoiceStatus) {
    if let Err(e) = status.blocking_send(s.to_message()) {
        eprintln!("guitar_pal: voice status: {e}");
    }
}

fn err(e: impl std::fmt::Display) -> Error {
    Error::Voice(e.to_string())
}

fn run(ears: &Ears, stop: &AtomicBool) -> Result<()> {
    if !downloader::ready(&ears.models) {
        report(&ears.status, VoiceStatus::Downloading);
        downloader::ensure(&ears.models, stop, &ears.progress)?;
    }
    register()?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("guitar-voice-rt")
        .enable_all()
        .build()
        .map_err(err)?;
    let mut vad = SileroVad::new(&ears.models.join(SILERO))?;
    let caller = rt.block_on(caller(&ears.models.join(PARAKEET)))?;
    report(&ears.status, VoiceStatus::Ready);
    let result = listen(ears, stop, &rt, &caller, &mut vad);
    rt.block_on(caller.stop());
    result
}

fn listen(
    ears: &Ears,
    stop: &AtomicBool,
    rt: &tokio::runtime::Runtime,
    caller: &Caller,
    vad: &mut SileroVad,
) -> Result<()> {
    let mut segmenter = Segmenter::default();
    let mut chunk = Vec::with_capacity(CHUNK);
    skip_waiting(&ears.mic);
    while !stop.load(Ordering::Relaxed) {
        if !fill(&ears.mic, &mut chunk) {
            std::thread::sleep(IDLE);
            continue;
        }
        let prob = vad.process(&chunk)?;
        let utterance = segmenter.push(&chunk, prob);
        chunk.clear();
        let Some(utterance) = utterance else { continue };
        let since_onset = Duration::from_secs_f32(utterance.since_onset as f32 / 16_000.0);
        let began = Instant::now().checked_sub(since_onset).unwrap_or_else(Instant::now);
        let text = match rt.block_on(transcribe(caller, &utterance.pcm)) {
            Ok(text) if !text.is_empty() => text,
            Ok(_) => continue,
            Err(e) => {
                eprintln!("guitar_pal: {e}");
                continue;
            }
        };
        let understood = obey(ears, &text, began.elapsed());
        report(&ears.status, VoiceStatus::Heard { text, understood });
        skip_waiting(&ears.mic);
    }
    Ok(())
}

/// Drops what the microphone said while nobody listened, e.g. during transcription.
fn skip_waiting(mic: &Mutex<rtrb::Consumer<f32>>) {
    let mut mic = mic.lock().unwrap_or_else(|e| e.into_inner());
    let n = mic.slots();
    if let Ok(waiting) = mic.read_chunk(n) {
        waiting.commit_all();
    }
}

/// Tops `chunk` up from the microphone; true once it holds `CHUNK` samples.
fn fill(mic: &Mutex<rtrb::Consumer<f32>>, chunk: &mut Vec<f32>) -> bool {
    let mut mic = mic.lock().unwrap_or_else(|e| e.into_inner());
    let n = mic.slots().min(CHUNK - chunk.len());
    if let Ok(read) = mic.read_chunk(n) {
        let (a, b) = read.as_slices();
        chunk.extend_from_slice(a);
        chunk.extend_from_slice(b);
        read.commit_all();
    }
    chunk.len() == CHUNK
}

/// Sends the commands in `text`, said `late` ago; false if there were none.
fn obey(ears: &Ears, text: &str, late: Duration) -> bool {
    let grammar = Grammar { wake: ears.wake.load(Ordering::Relaxed) };
    let intents = grammar.parse(text, ears.desk.lock().unwrap_or_else(|e| e.into_inner()).slots());
    let now = ears.loop_state.as_ref().map(|s| s.snapshot()).unwrap_or_default();
    let commands: Vec<_> = intents
        .into_iter()
        .filter_map(|intent| match intent {
            Intent::Command(Command::Loop { action, slot, .. }) => {
                Some(Command::Loop { action, slot, late_ms: late.as_millis().try_into().unwrap_or(u32::MAX) })
            }
            Intent::Command(c) => Some(c),
            Intent::Song(song) => song.tempo_command(&now),
        })
        .collect();
    for command in &commands {
        let msg = CanonicalMessage::from(serde_json::to_string(command).unwrap_or_default());
        if let Err(e) = ears.commands.blocking_send(msg) {
            eprintln!("guitar_pal: voice command: {e}");
        }
    }
    !commands.is_empty()
}

/// Makes mq-bridge-onnx's `onnx` endpoint known in this process; once is enough.
fn register() -> Result<()> {
    static REGISTERED: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    REGISTERED.get_or_init(|| mq_bridge_onnx::register().map_err(|e| format!("{e:#}"))).clone().map_err(err)
}

/// Deploys Parakeet TDT from its folder `model`; it finds the language itself.
async fn caller(model: &Path) -> Result<Caller> {
    let path = model.to_str().ok_or_else(|| err("model path is not UTF-8"))?;
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));
    let endpoint = serde_json::from_value(serde_json::json!({ "custom": { "name": mq_bridge_onnx::NAME, "config": {
        "task": "transcribe", "model": path, "threads": threads,
    }}}))
    .map_err(err)?;
    let route = Route::new(Endpoint::new_memory(REQUESTS, 4), endpoint).with_startup_timeout_ms(STARTUP_MS);
    Caller::deploy(NAME, route).await.map_err(|e| err(format!("{}: {e:#}", model.display())))
}

#[derive(Deserialize)]
struct Heard {
    text: String,
}

/// Text of 16 kHz mono speech, empty if nothing was understood.
async fn transcribe(caller: &Caller, pcm: &[f32]) -> Result<String> {
    let answer = caller.call_message(pcm_message(pcm)).await.map_err(|e| err(format!("{e:#}")))?;
    let heard: Heard = serde_json::from_slice(&answer.payload).map_err(err)?;
    Ok(heard.text.trim().to_string())
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::control::Control;

    /// Samples of a mono float WAV, as `say -o x.wav --data-format=LEF32@16000` writes it.
    fn wav(path: &str) -> Vec<f32> {
        let bytes = std::fs::read(path).unwrap();
        let at = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        bytes[at..].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
    }

    fn wait_for(control: &Control, what: impl Fn(&VoiceStatus) -> bool) -> Vec<VoiceStatus> {
        let (start, mut seen) = (Instant::now(), Vec::new());
        while !seen.iter().any(&what) && start.elapsed() < Duration::from_secs(180) {
            seen.extend(control.drain_voice());
            std::thread::sleep(Duration::from_millis(20));
        }
        seen
    }

    #[test]
    #[ignore = "needs the models (GUITAR_PAL_MODELS) and a spoken command (VOICE_WAV)"]
    fn a_spoken_command_reaches_the_looper() {
        let models = crate::downloader::test_models();
        let pcm = wav(&std::env::var("VOICE_WAV").unwrap());
        let (mut desk, mut audio, _) = Desk::new();
        desk.attach(48_000.0, Arc::new(LoopState::default()));
        let desk = Arc::new(Mutex::new(desk));
        let control = Control::deploy_with_looper(Arc::new(fx::Params::default()), Some(desk.clone())).unwrap();
        let (mut tx, rx) = rtrb::RingBuffer::new(pcm.len() + 2 * crate::vad::RATE);
        let _voice = Voice::start(Ears {
            models,
            mic: Arc::new(Mutex::new(rx)),
            wake: Arc::default(),
            progress: Arc::default(),
            desk,
            loop_state: None,
            commands: control.command_publisher(),
            status: control.voice_publisher(),
        });
        let seen = wait_for(&control, |s| matches!(s, VoiceStatus::Ready | VoiceStatus::Failed { .. }));
        assert!(seen.contains(&VoiceStatus::Ready), "{seen:?}");
        for s in pcm.into_iter().chain(std::iter::repeat_n(0.0, crate::vad::RATE)) {
            tx.push(s).unwrap();
        }
        let seen = wait_for(&control, |s| matches!(s, VoiceStatus::Heard { .. }));
        eprintln!("{seen:?}");
        assert!(seen.iter().any(|s| matches!(s, VoiceStatus::Heard { understood: true, .. })), "{seen:?}");
        let start = Instant::now();
        let mut got = None;
        while got.is_none() && start.elapsed() < Duration::from_secs(2) {
            got = audio.next_command();
            std::thread::sleep(Duration::from_millis(5));
        }
        let (_, late) = got.expect("the looper got no command");
        eprintln!("said {} ms before it reached the looper", late * 1000 / 48_000);
    }
}
