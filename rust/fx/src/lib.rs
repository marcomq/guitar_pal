//! The guitar's signal path, free of audio devices, threads and UI.
//!
//! ```text
//! params    the knobs: atomics written by the control side, read by the audio thread
//! chain     front: input gain → high-pass; back: echo → reverb → limiter   ← start reading here
//! reverb    room reverb: pre-delay, early reflections, 8-line feedback delay network
//! delay     stereo ping-pong echo with a filtered, softly limited feedback path
//! display   spectrum, waveform and loudness of the output, for the UI
//! listen    notes, chords and the beat of what is played (at 16 kHz): pitch, chord and rhythm together
//! pitch     YIN: the pitch of a single note
//! chord     chromagram and chord templates (from the crate song_parts)
//! rhythm    onsets (spectral flux), tempo and beat phase (from the crate song_parts)
//! strike    when a string is struck, on the audio thread, to compare it with the beat
//! stretch   another tempo for a loop, at the same pitch
//! clock     the bar grid: sample position ↔ bar, beat and phase at a set tempo and meter
//! repeat    finds the loop in a take: period, start, bars and tempo, or whole bars of one pass
//! backing   a finished song to play along with: from any section, or one section over and over
//! latency   test tones out, and how late the microphone hears them
//! looper    named loops on the bar grid: count-in, record, play, switch on a bar line or at the loop end
//! ```
//!
//! `Chain::process` and `Looper::process` run on the audio thread: it never allocates, locks or blocks. `listen` runs beside
//! it, on a thread of its own, `display` on the UI thread.

pub mod backing;
pub mod chain;
pub mod clock;
pub mod delay;
pub mod display;
mod filter;
pub mod latency;
mod line;
pub mod listen;
pub mod looper;
pub mod params;
pub mod pitch;
pub mod repeat;
pub mod reverb;
pub mod stretch;
pub mod strike;

pub use chain::Chain;
pub use params::Params;
pub use song_parts::{chord, rhythm};
