//! The guitar's signal path, free of audio devices, threads and UI.
//!
//! ```text
//! params    the knobs: atomics written by the control side, read by the audio thread
//! chain     input gain → high-pass → notches → echo → reverb → limiter   ← start reading here
//! reverb    room reverb: pre-delay, early reflections, 8-line feedback delay network
//! delay     stereo ping-pong echo with a filtered, softly limited feedback path
//! notch     the notch filters that hold back acoustic feedback
//! howl      finds acoustic feedback in the microphone signal and decides where the notches go
//! display   spectrum, waveform and loudness of the output, for the UI
//! listen    notes, chords and the beat of what is played (at 16 kHz): pitch, chord and rhythm together
//! pitch     YIN: the pitch of a single note
//! chord     chromagram and chord templates
//! rhythm    onsets (spectral flux), tempo and beat phase
//! ```
//!
//! `Chain::process` runs on the audio thread: it never allocates, locks or blocks. `howl` and `listen` run beside
//! it, on threads of their own, `display` on the UI thread.

pub mod chain;
pub mod chord;
pub mod delay;
pub mod display;
mod filter;
pub mod howl;
mod line;
pub mod listen;
pub mod notch;
pub mod params;
pub mod pitch;
pub mod reverb;
pub mod rhythm;

pub use chain::Chain;
pub use params::Params;
