//! Listening to what is played: notes (`pitch`), chords (`chord`), onsets and the beat (`rhythm`), from a mono
//! signal at `RATE`, as `Event`s. Runs beside the audio thread; allocates nothing once it runs.
//!
//! ```text
//! every hop (16 ms):   level, onset flux → Onset, Beat;  YIN → Note, NoteOff
//! every 4 hops:        chromagram → Chord (only while no single note sounds);  Frame (the numbers)
//! ```

use crate::chord::{Chord, Chromagram, best_chord};
use crate::filter::OnePole;
use crate::pitch::{Yin, level_at, midi_of};
use crate::rhythm::{Onsets, Tempo};

pub const RATE: f32 = 16_000.0;
const HOP: usize = 256;
const PITCH_LEN: usize = 1024;
const FLUX_LEN: usize = 1024;
const CHROMA_LEN: usize = 4096;
const CHROMA_EVERY: u64 = 4;
const F_LO: f32 = 70.0;
const F_HI: f32 = 1500.0;
/// YIN hears the signal through two one-pole low-passes here: a bright attack whose period falls between
/// samples matches itself better at twice the period, an octave too low.
const PITCH_LOWPASS: f32 = 1200.0;
/// Quieter than this is silence.
const GATE_DB: f32 = -50.0;
/// YIN clarity of a single note.
const VOICED: f32 = 0.8;
/// A single note has its fundamental, at least this much of its octave. Chords can look like one note to YIN:
/// D3 A3 D4 F#4 are harmonics 2 to 5 of D2, but without D2 itself.
const FUNDAMENTAL: f32 = 0.2;
/// Hops a pitch must hold to count as a note, and hops without one that end it.
const NOTE_HOPS: usize = 3;
const OFF_HOPS: usize = 4;
/// Chroma frames a chord must hold, and its score at least.
const CHORD_FRAMES: usize = 2;
const CHORD_SCORE: f32 = 0.8;
/// Silent chroma frames that end a chord.
const QUIET_FRAMES: usize = 4;
/// After an onset, notes and chords wait until this much of their frame is new: what sounded before, and the
/// noise of the attack, are no note or chord.
const PITCH_SETTLE: usize = PITCH_LEN / HOP;
const CHORD_SETTLE: usize = CHROMA_LEN / HOP;
/// Beats are given while the last onset is at most this old.
const ACTIVE_S: f32 = 4.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A note or chord was struck.
    Onset {
        at: f32,
    },
    /// A single note began, or the pitch moved to another note. `cents` off the tempered pitch of `midi`.
    Note {
        at: f32,
        midi: u8,
        freq: f32,
        cents: f32,
    },
    NoteOff {
        at: f32,
        midi: u8,
    },
    /// Another chord sounds; `None`: no chord any more.
    Chord {
        at: f32,
        chord: Option<Chord>,
        score: f32,
    },
    Beat {
        at: f32,
        bpm: f32,
    },
    /// The beat is lost: no onset for `ACTIVE_S`, or no steady tempo any more.
    BeatOff {
        at: f32,
    },
    Frame(Frame),
}

/// The numbers behind the events, every 64 ms.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub at: f32,
    pub level_db: f32,
    /// YIN's pitch and clarity; `None` in silence.
    pub freq: Option<f32>,
    pub clarity: f32,
    /// Pitch-class strengths, C first, scaled to a maximum of 1.
    pub chroma: [f32; 12],
    /// The onset flux, summed over the frame.
    pub flux: f32,
    /// `None` once the beat is lost.
    pub bpm: Option<f32>,
}

pub struct Analyzer {
    /// The last `CHROMA_LEN` samples, oldest first, and the last `PITCH_LEN` through the low-passes.
    history: Vec<f32>,
    low: Vec<f32>,
    lowpass: [OnePole; 2],
    pending: usize,
    samples: u64,
    hops: u64,
    yin: Yin,
    chromagram: Chromagram,
    onsets: Onsets,
    tempo: Tempo,
    last_onset: Option<f32>,
    beating: bool,
    /// Hops since the last onset.
    since_onset: usize,
    note: Option<u8>,
    /// A pitch that may become a note: (midi, hops held, when it began).
    candidate: Option<(u8, usize, f32)>,
    unvoiced: usize,
    /// One bit per hop, the latest lowest: was a single note heard.
    voiced_bits: u8,
    chord: Option<Chord>,
    chord_candidate: Option<(Chord, usize)>,
    /// A chord changes only after an onset: as it rings, its higher strings fade first and take the third along.
    chord_open: bool,
    quiet: usize,
    flux_sum: f32,
    chroma: [f32; 12],
    bass: [f32; 12],
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        Self {
            history: vec![0.0; CHROMA_LEN],
            low: vec![0.0; PITCH_LEN],
            lowpass: [(); 2].map(|_| {
                let mut f = OnePole::new();
                f.set_cutoff(RATE, PITCH_LOWPASS);
                f
            }),
            pending: 0,
            samples: 0,
            hops: 0,
            yin: Yin::new(RATE, F_LO, F_HI),
            chromagram: Chromagram::new(RATE, CHROMA_LEN),
            onsets: Onsets::new(FLUX_LEN),
            tempo: Tempo::new(HOP as f32 / RATE),
            last_onset: None,
            beating: false,
            since_onset: usize::MAX,
            note: None,
            candidate: None,
            unvoiced: 0,
            voiced_bits: 0,
            chord: None,
            chord_candidate: None,
            chord_open: true,
            quiet: 0,
            flux_sum: 0.0,
            chroma: [0.0; 12],
            bass: [0.0; 12],
        }
    }

    /// Feeds samples at `RATE`, any number at a time; `emit` gets what they show. `at` in the events is in
    /// seconds since the first sample.
    pub fn push(&mut self, samples: &[f32], mut emit: impl FnMut(Event)) {
        for &s in samples {
            self.history[CHROMA_LEN - HOP + self.pending] = s;
            let low = self.lowpass.iter_mut().fold(s, |x, f| f.lowpass(x));
            self.low[PITCH_LEN - HOP + self.pending] = low;
            self.pending += 1;
            self.samples += 1;
            if self.pending == HOP {
                self.hop(&mut emit);
                self.history.copy_within(HOP.., 0);
                self.low.copy_within(HOP.., 0);
                self.pending = 0;
            }
        }
    }

    fn hop(&mut self, emit: &mut impl FnMut(Event)) {
        self.hops += 1;
        let at = self.samples as f32 / RATE;
        let frame = &self.history[CHROMA_LEN - PITCH_LEN..];
        let power = frame.iter().map(|x| x * x).sum::<f32>() / PITCH_LEN as f32;
        let level_db = 10.0 * power.max(1e-12).log10();
        let loud = level_db > GATE_DB;

        let (flux, onset) = self.onsets.push(&self.history[CHROMA_LEN - FLUX_LEN..]);
        let onset = onset && loud;
        self.flux_sum += flux;
        // The flux peaked a hop ago.
        self.since_onset = self.since_onset.saturating_add(1);
        if onset {
            let onset_at = at - HOP as f32 / RATE;
            self.last_onset = Some(onset_at);
            self.since_onset = 1;
            self.chord_open = true;
            emit(Event::Onset { at: onset_at });
        }
        let beat = self.tempo.push(flux);
        let active = self.last_onset.is_some_and(|t| at - t < ACTIVE_S) && self.tempo.bpm().is_some();
        if let Some(bpm) = beat.filter(|_| active) {
            self.beating = true;
            emit(Event::Beat { at, bpm });
        } else if self.beating && !active {
            self.beating = false;
            emit(Event::BeatOff { at });
        }
        let bpm = self.tempo.bpm().filter(|_| active);

        let pitch = if loud { self.yin.detect(&self.low) } else { None };
        let voiced = pitch.filter(|p| {
            p.clarity >= VOICED
                && level_at(&self.low, RATE, p.freq) >= FUNDAMENTAL * level_at(&self.low, RATE, 2.0 * p.freq)
        });
        self.voiced_bits = (self.voiced_bits << 1) | voiced.is_some() as u8;
        if self.since_onset > PITCH_SETTLE {
            self.track_note(at, voiced.map(|p| p.freq), emit);
        } else if onset {
            self.candidate = None;
            if let Some(midi) = self.note.take() {
                emit(Event::NoteOff { at, midi });
            }
        }

        if self.hops.is_multiple_of(CHROMA_EVERY) {
            self.chromagram.compute(&self.history, &mut self.chroma, &mut self.bass);
            self.track_chord(at, loud, emit);
            emit(Event::Frame(Frame {
                at,
                level_db,
                freq: pitch.map(|p| p.freq),
                clarity: pitch.map_or(0.0, |p| p.clarity),
                chroma: self.chroma,
                flux: self.flux_sum,
                bpm,
            }));
            self.flux_sum = 0.0;
        }
    }

    fn track_note(&mut self, at: f32, freq: Option<f32>, emit: &mut impl FnMut(Event)) {
        let Some(freq) = freq else {
            self.candidate = None;
            self.unvoiced += 1;
            if self.unvoiced >= OFF_HOPS
                && let Some(midi) = self.note.take()
            {
                emit(Event::NoteOff { at, midi });
            }
            return;
        };
        self.unvoiced = 0;
        let exact = midi_of(freq);
        let midi = exact.round().clamp(0.0, 127.0) as u8;
        let cents = (exact - midi as f32) * 100.0;
        if self.note == Some(midi) {
            self.candidate = None;
            return;
        }
        let (held, since) = match self.candidate {
            Some((m, held, since)) if m == midi => (held + 1, since),
            // A note struck begins at its onset.
            _ if self.note.is_none() && self.since_onset <= PITCH_SETTLE + NOTE_HOPS => {
                (1, self.last_onset.unwrap_or(at))
            }
            _ => (1, at),
        };
        self.candidate = Some((midi, held, since));
        if held < NOTE_HOPS {
            return;
        }
        if let Some(old) = self.note.replace(midi) {
            emit(Event::NoteOff { at: since, midi: old });
        }
        emit(Event::Note { at: since, midi, freq, cents });
        self.candidate = None;
    }

    fn track_chord(&mut self, at: f32, loud: bool, emit: &mut impl FnMut(Event)) {
        if !loud {
            self.chord_candidate = None;
            self.quiet += 1;
            if self.quiet >= QUIET_FRAMES && self.chord.take().is_some() {
                emit(Event::Chord { at, chord: None, score: 0.0 });
            }
            return;
        }
        self.quiet = 0;
        if !self.chord_open || self.since_onset <= CHORD_SETTLE {
            self.chord_candidate = None;
            return;
        }
        // A single note's overtones look like a chord (E: E, B, G#): no chords while one sounds.
        let single_note = (self.voiced_bits & 0b1111).count_ones() >= 3;
        let found = best_chord(&self.chroma, &self.bass).filter(|&(_, s)| s >= CHORD_SCORE && !single_note);
        let Some((chord, score)) = found else {
            self.chord_candidate = None;
            return;
        };
        let held = match self.chord_candidate {
            Some((c, held)) if c == chord => held + 1,
            _ => 1,
        };
        self.chord_candidate = Some((chord, held));
        if held < CHORD_FRAMES {
            return;
        }
        self.chord_open = false;
        if self.chord != Some(chord) {
            self.chord = Some(chord);
            emit(Event::Chord { at, chord: Some(chord), score });
        }
    }
}
