//! Where speech is: Silero VAD gives each 32 ms its speech probability, the `Segmenter` turns those into
//! utterances. Ported from llm_pal's `hear/vad.rs` and `hear/segmenter.rs` (same author); the segmenter is cut
//! down to what a short command needs.
//!
//! Shared module: near the same as llm_pal `pal/src/hear/vad.rs`; a change here belongs there too.

use std::collections::VecDeque;
use std::path::Path;

use ort::session::Session;
use ort::session::builder::{AutoDevicePolicy, GraphOptimizationLevel};
use ort::value::TensorRef;

use crate::Error;

pub const RATE: usize = fx::listen::RATE as usize;
/// Samples per call of `SileroVad::process`.
pub const CHUNK: usize = 512;
const CONTEXT: usize = 64;
const STATE_LEN: usize = 2 * 128;

/// Silero VAD (v5/v6 ONNX). Stateful: the LSTM state and the last 64 samples carry over between chunks.
pub struct SileroVad {
    session: Session,
    state: [f32; STATE_LEN],
    input: [f32; CONTEXT + CHUNK],
}

impl SileroVad {
    /// Loads the model into mq-bridge-onnx's ONNX Runtime: ort allows one per process.
    pub fn new(model: &Path) -> Result<Self, Error> {
        let err = |e: &dyn std::fmt::Display| Error::Voice(format!("{}: {e}", model.display()));
        let env = mq_bridge_onnx::environment().map_err(|e| err(&e))?;
        let session = Session::builder(env)
            .map_err(|e| err(&e))?
            .with_optimization_level(GraphOptimizationLevel::All)
            .map_err(|e| err(&e))?
            .with_intra_threads(1)
            .map_err(|e| err(&e))?
            // ONNX Runtime would otherwise pick CoreML on macOS.
            .with_auto_device(AutoDevicePolicy::PreferCPU)
            .map_err(|e| err(&e))?
            .commit_from_file(model)
            .map_err(|e| err(&e))?;
        Ok(Self { session, state: [0.0; STATE_LEN], input: [0.0; CONTEXT + CHUNK] })
    }

    /// Speech probability of the next 512 samples at 16 kHz.
    pub fn process(&mut self, chunk: &[f32]) -> Result<f32, Error> {
        assert_eq!(chunk.len(), CHUNK, "Silero takes chunks of {CHUNK} samples");
        self.input.copy_within(CHUNK.., 0);
        self.input[CONTEXT..].copy_from_slice(chunk);
        let err = |e: ort::Error| Error::Voice(e.to_string());
        let sr = [RATE as i64];
        let outputs = self
            .session
            .run(ort::inputs![
                "input" => TensorRef::from_array_view(([1usize, CONTEXT + CHUNK], &self.input[..])).map_err(err)?,
                "state" => TensorRef::from_array_view(([2usize, 1, 128], &self.state[..])).map_err(err)?,
                "sr" => TensorRef::from_array_view(((), &sr[..])).map_err(err)?,
            ])
            .map_err(err)?;
        let (_, prob) = outputs["output"].try_extract_tensor::<f32>().map_err(err)?;
        let prob = prob[0];
        let (_, state) = outputs["stateN"].try_extract_tensor::<f32>().map_err(err)?;
        self.state.copy_from_slice(state);
        Ok(prob)
    }
}

/// Speech starts at this probability or above.
const ON: f32 = 0.5;
/// During speech, chunks below this count as silence.
const OFF: f32 = 0.35;
const PRE_ROLL_MS: usize = 300;
const END_SILENCE_MS: usize = 500;
/// Trailing silence kept at the end of an utterance.
const TAIL_MS: usize = 150;
const MIN_SPEECH_MS: usize = 200;
/// A command is short: longer talk is cut here.
const MAX_MS: usize = 8_000;

const fn samples(ms: usize) -> usize {
    ms * RATE / 1000
}

struct Speech {
    pcm: Vec<f32>,
    silence: usize,
    speech: usize,
    /// Where in `pcm` the speech began, after the pre-roll.
    onset: usize,
}

/// 16 kHz speech with a little before and after it.
pub struct Utterance {
    pub pcm: Vec<f32>,
    /// Samples from the start of the speech to the end of the chunk that ended it.
    pub since_onset: usize,
}

/// Speech probabilities per chunk → utterances, with a little audio from before the start.
#[derive(Default)]
pub struct Segmenter {
    pre: VecDeque<f32>,
    speech: Option<Speech>,
}

impl Segmenter {
    /// The utterance that `chunk` ends, if it does.
    pub fn push(&mut self, chunk: &[f32], prob: f32) -> Option<Utterance> {
        let Some(sp) = &mut self.speech else {
            if prob >= ON {
                let mut pcm: Vec<f32> = self.pre.drain(..).collect();
                let onset = pcm.len();
                pcm.extend_from_slice(chunk);
                self.speech = Some(Speech { pcm, silence: 0, speech: chunk.len(), onset });
            } else {
                self.pre.extend(chunk);
                let excess = self.pre.len().saturating_sub(samples(PRE_ROLL_MS));
                self.pre.drain(..excess);
            }
            return None;
        };
        sp.pcm.extend_from_slice(chunk);
        if prob >= OFF {
            sp.silence = 0;
            sp.speech += chunk.len();
        } else {
            sp.silence += chunk.len();
        }
        if sp.silence < samples(END_SILENCE_MS) && sp.pcm.len() < samples(MAX_MS) {
            return None;
        }
        let mut sp = self.speech.take()?;
        let since_onset = sp.pcm.len() - sp.onset;
        sp.pcm.truncate(sp.pcm.len() - sp.silence.saturating_sub(samples(TAIL_MS)));
        (sp.speech >= samples(MIN_SPEECH_MS)).then_some(Utterance { pcm: sp.pcm, since_onset })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(parts: &[(f32, usize)]) -> Vec<usize> {
        let mut s = Segmenter::default();
        let probs = parts.iter().flat_map(|&(p, n)| std::iter::repeat_n(p, n));
        probs.filter_map(|p| s.push(&[0.0; CHUNK], p)).map(|u| u.pcm.len()).collect()
    }

    #[test]
    fn an_utterance_has_pre_roll_and_ends_after_silence() {
        let lens = run(&[(0.0, 20), (0.9, 30), (0.0, 40)]);
        assert_eq!(lens.len(), 1);
        assert_eq!(lens[0], samples(PRE_ROLL_MS) + 30 * CHUNK + samples(TAIL_MS));
    }

    #[test]
    fn an_utterance_knows_when_the_speech_began() {
        let mut s = Segmenter::default();
        let probs = [(0.0, 20), (0.9, 30), (0.0, 40)].into_iter().flat_map(|(p, n)| std::iter::repeat_n(p, n));
        let ended = probs.enumerate().find_map(|(i, p)| s.push(&[0.0; CHUNK], p).map(|u| (i, u))).unwrap();
        assert_eq!(ended.1.since_onset, (ended.0 + 1 - 20) * CHUNK);
    }

    #[test]
    fn a_click_is_no_speech_and_long_talk_is_cut() {
        assert!(run(&[(0.9, 2), (0.0, 40)]).is_empty());
        let lens = run(&[(0.9, 600)]);
        assert!(!lens.is_empty() && lens.iter().all(|&n| n <= samples(MAX_MS) + CHUNK), "{lens:?}");
    }

    #[test]
    #[ignore = "needs the models: cargo test -p guitar_pal downloads_the_models -- --ignored"]
    fn silence_is_not_speech() {
        let model = crate::downloader::test_models().join(crate::downloader::SILERO);
        let mut vad = SileroVad::new(&model).unwrap();
        for _ in 0..20 {
            assert!(vad.process(&[0.0; CHUNK]).unwrap() < 0.1);
        }
    }
}
