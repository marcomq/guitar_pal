//! `Guitar`: the effect as a whole. `start` deploys the control routes, opens the audio and starts the
//! feedback guard and the listening thread; dropping it stops all of it, the audio first.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use fx::Params;
use fx::display::Display;

use crate::Result;
use crate::audio::{Audio, AudioOptions, MicSource};
use crate::control::{Command, Control, Status};
use crate::guard::Guard;
use crate::listen::Listen;
use crate::music::Music;

/// One second of microphone for the analysis: the guard and the listening thread read it every few ms, so it
/// never fills up.
const TAP_SECONDS: usize = 1;
/// A quarter second of output for the display; the UI reads it every frame, and drops what it missed.
const DISPLAY_SECONDS: f32 = 0.25;

/// What the audio side found when it started.
#[derive(Clone, Debug)]
pub struct Info {
    pub sample_rate: u32,
    pub mic_name: String,
    pub mic_source: MicSource,
    /// Bluetooth output: far too late to play along.
    pub bluetooth: bool,
}

pub struct Guitar {
    // Dropped in this order: the sound stops first, the routes last.
    audio: Audio,
    _guard: Guard,
    _listen: Listen,
    control: Control,
    params: Arc<Params>,
    display_rx: rtrb::Consumer<f32>,
    display: Display,
}

impl Guitar {
    /// Starts with the knobs of `params`, e.g. those of a `Guitar` stopped before; `None` for the defaults.
    /// Only one `Guitar` may run at a time: stop the old one first (they share the routes' names).
    pub fn start(opts: AudioOptions, params: Option<Arc<Params>>) -> Result<Self> {
        let params = params.unwrap_or_default();
        let control = Control::deploy(params.clone())?;
        let (tap, analysis) = rtrb::RingBuffer::new(opts.sample_rate as usize * TAP_SECONDS);
        let (listen_tap, listening) = rtrb::RingBuffer::new(opts.sample_rate as usize * TAP_SECONDS);
        let (display_tx, display_rx) = rtrb::RingBuffer::new((opts.sample_rate as f32 * DISPLAY_SECONDS) as usize);
        let audio = Audio::start(opts, params.clone(), tap, listen_tap, display_tx)?;
        let guard = Guard::start(audio.sample_rate, params.clone(), analysis, control.status_publisher());
        let listen = Listen::start(audio.sample_rate, listening);
        let display = Display::new(audio.sample_rate as f32);
        Ok(Self { audio, _guard: guard, _listen: listen, control, params, display_rx, display })
    }

    pub fn params(&self) -> Arc<Params> {
        self.params.clone()
    }

    /// Sets a knob from `fx::params::KNOBS`, through `[fx.control]`.
    pub fn set(&self, knob: &str, value: f32) -> Result<()> {
        self.control.send(&Command::Set { knob: knob.into(), value })
    }

    pub fn get(&self, knob: &str) -> Option<f32> {
        self.params.get(knob)
    }

    /// Reports since the last call.
    pub fn status(&self) -> Vec<Status> {
        self.control.drain_status()
    }

    /// Notes, chords and beats heard since the last call, from `[music.events]`.
    pub fn music(&self) -> Vec<Music> {
        self.control.drain_music()
    }

    pub fn info(&self) -> Info {
        let a = &self.audio;
        Info {
            sample_rate: a.sample_rate,
            mic_name: a.mic_name.clone(),
            mic_source: a.mic_source,
            bluetooth: a.bluetooth,
        }
    }

    /// The delay the app adds between microphone and output, in ms.
    pub fn buffer_ms(&self) -> f32 {
        self.audio.stats.buffer_ms(self.audio.sample_rate)
    }

    /// What the output sounds like now, for the UI: see `fx::display::Display::analyze`.
    pub fn analyze(&mut self, spectrum: &mut [f32], wave: &mut [f32]) -> f32 {
        if let Ok(chunk) = self.display_rx.read_chunk(self.display_rx.slots()) {
            let (a, b) = chunk.as_slices();
            self.display.push(a);
            self.display.push(b);
            chunk.commit_all();
        }
        self.display.analyze(spectrum, wave)
    }

    /// A stream failed (device gone, routing changed): stop and start again.
    pub fn failed(&self) -> bool {
        self.audio.stats.failed.load(Ordering::Relaxed)
    }
}
