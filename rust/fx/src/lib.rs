//! The guitar's signal path, free of audio devices, threads and UI.
//!
//! ```text
//! params    the knobs: atomics written by the control side, read by the audio thread
//! chain     front: input gain → high-pass → notches; back: echo → reverb → limiter   ← start reading here
//! reverb    room reverb: pre-delay, early reflections, 8-line feedback delay network
//! delay     stereo ping-pong echo with a filtered, softly limited feedback path
//! notch     the notch filters that hold back acoustic feedback
//! howl      finds acoustic feedback in the microphone signal and decides where the notches go
//! display   spectrum, waveform and loudness of the output, for the UI
//! listen    notes, chords and the beat of what is played (at 16 kHz): pitch, chord and rhythm together
//! pitch     YIN: the pitch of a single note
//! chord     chromagram and chord templates
//! rhythm    onsets (spectral flux), tempo and beat phase
//! clock     the bar grid: sample position ↔ bar, beat and phase at a set tempo and meter
//! repeat    finds the loop in a take: period, start, bars and tempo, or whole bars of one pass
//! structure the sections of a finished song: beats, bars, and which part is verse, chorus or bridge
//! backing   a finished song to play along with: from any section, or one section over and over
//! looper    named loops on the bar grid: count-in, record, play, switch on a bar line or at the loop end
//! ```
//!
//! `Chain::process` and `Looper::process` run on the audio thread: it never allocates, locks or blocks. `howl` and `listen` run beside
//! it, on threads of their own, `display` on the UI thread.

pub mod backing;
pub mod chain;
pub mod chord;
pub mod clock;
pub mod delay;
pub mod display;
mod filter;
pub mod howl;
mod line;
pub mod listen;
pub mod looper;
pub mod notch;
pub mod params;
pub mod pitch;
pub mod repeat;
pub mod reverb;
pub mod rhythm;
pub mod structure;

pub use chain::Chain;
pub use params::Params;
