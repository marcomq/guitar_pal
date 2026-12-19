//! The Godot node: `main.gd` calls `GuitarNode.start`, sets knobs, and gets the guard's reports and what was
//! played (notes, chords, beats) as signals.
//! Kept apart from `guitar_pal` so that only this small crate compiles against Godot.

use godot::classes::{INode, Node};
use godot::prelude::*;
use guitar_pal::audio::AudioOptions;
use guitar_pal::{Guitar, KNOBS, Music, Status};

struct GuitarExtension;

#[gdextension]
unsafe impl ExtensionLibrary for GuitarExtension {
    fn on_stage_init(stage: godot::init::InitStage) {
        if stage == godot::init::InitStage::Scene {
            guitar_pal::init();
        }
    }
}

#[derive(GodotClass)]
#[class(base = Node)]
pub struct GuitarNode {
    guitar: Option<Guitar>,
    base: Base<Node>,
}

#[godot_api]
impl INode for GuitarNode {
    fn init(base: Base<Node>) -> Self {
        Self { guitar: None, base }
    }

    fn process(&mut self, _delta: f64) {
        if self.guitar.as_ref().is_some_and(Guitar::failed) {
            // A device went away or the routing changed (e.g. a headset): open the audio again, same knobs.
            let params = self.guitar.take().map(|g| g.params());
            self.open(params);
        }
        let Some(guitar) = &self.guitar else { return };
        let (statuses, heard) = (guitar.status(), guitar.music());
        for status in statuses {
            let mut s = self.signals();
            match status {
                Status::Guard { on } => s.guard().emit(on),
                Status::Notch { freq, depth_db } => s.notch().emit(freq as f64, depth_db as f64),
                Status::Released { freq } => s.released().emit(freq as f64),
                Status::Duck { db } => s.duck().emit(db as f64),
            }
        }
        for music in heard {
            let mut s = self.signals();
            match music {
                Music::Note { midi, name, cents, .. } => {
                    s.note().emit(&GString::from(&name), midi as i64, cents as f64)
                }
                Music::NoteOff { midi, .. } => s.note_off().emit(midi as i64),
                Music::Chord { name, .. } => s.chord().emit(&GString::from(&name.unwrap_or_default())),
                Music::Beat { bpm, .. } => s.beat().emit(bpm as f64),
                Music::BeatOff { .. } => s.beat_off().emit(),
                Music::Onset { .. } | Music::Frame { .. } => {}
            }
        }
    }
}

#[godot_api]
impl GuitarNode {
    #[signal]
    fn started(mic: GString, sample_rate: i64, bluetooth: bool);
    #[signal]
    fn failed(message: GString);
    /// The feedback guard is on (loudspeaker) or off (headphones).
    #[signal]
    fn guard(on: bool);
    #[signal]
    fn notch(freq: f64, depth_db: f64);
    #[signal]
    fn released(freq: f64);
    #[signal]
    fn duck(db: f64);
    /// A single note began: "E2", MIDI number, cents off.
    #[signal]
    fn note(name: GString, midi: i64, cents: f64);
    #[signal]
    fn note_off(midi: i64);
    /// Another chord: "Am", "G7", ...; empty when none sounds any more.
    #[signal]
    fn chord(name: GString);
    #[signal]
    fn beat(bpm: f64);
    /// No beat any more: nothing struck for 4 s.
    #[signal]
    fn beat_off();

    /// Starts microphone and output; `started` or `failed` follows.
    #[func]
    fn start(&mut self) {
        let params = self.guitar.take().map(|g| g.params());
        self.open(params);
    }

    #[func]
    fn stop(&mut self) {
        self.guitar = None;
    }

    #[func]
    fn is_running(&self) -> bool {
        self.guitar.is_some()
    }

    #[func]
    fn set_knob(&mut self, name: GString, value: f64) {
        if let Some(Err(e)) = self.guitar.as_ref().map(|g| g.set(&name.to_string(), value as f32)) {
            godot_error!("guitar_pal: {e}");
        }
    }

    #[func]
    fn get_knob(&self, name: GString) -> f64 {
        self.guitar.as_ref().and_then(|g| g.get(&name.to_string())).map_or(0.0, f64::from)
    }

    /// Names of the knobs, in the order the UI shows them.
    #[func]
    fn knob_names(&self) -> PackedStringArray {
        KNOBS.iter().map(|k| GString::from(k.0)).collect()
    }

    /// Minimum, maximum and default of a knob; empty for an unknown name.
    #[func]
    fn knob_range(&self, name: GString) -> PackedFloat32Array {
        let name = name.to_string();
        KNOBS.iter().find(|k| k.0 == name).map(|k| vec![k.1, k.2, k.3]).unwrap_or_default().into_iter().collect()
    }

    /// [rms, spectrum (`bins` levels 0..1, 40 Hz .. 16 kHz, log-spaced), wave (`points` samples -1..1, about
    /// 10 ms)] of the output; all zero while stopped.
    #[func]
    fn analyze(&mut self, bins: u32, points: u32) -> PackedFloat32Array {
        let mut v = vec![0.0; 1 + (bins + points) as usize];
        if let Some(g) = &mut self.guitar {
            let (rms, rest) = v.split_at_mut(1);
            let (spectrum, wave) = rest.split_at_mut(bins as usize);
            rms[0] = g.analyze(spectrum, wave);
        }
        PackedFloat32Array::from(v.as_slice())
    }

    /// The delay the app adds between microphone and output, in ms (the devices add their own).
    #[func]
    fn buffer_ms(&self) -> f64 {
        self.guitar.as_ref().map_or(0.0, |g| g.buffer_ms() as f64)
    }
}

impl GuitarNode {
    fn open(&mut self, params: Option<std::sync::Arc<guitar_pal::Params>>) {
        match Guitar::start(AudioOptions::default(), params) {
            Ok(g) => {
                let info = g.info();
                self.guitar = Some(g);
                let mic = format!("{} ({})", info.mic_name, info.mic_source.name());
                self.signals().started().emit(&GString::from(&mic), info.sample_rate as i64, info.bluetooth);
            }
            Err(e) => self.signals().failed().emit(&GString::from(&e.to_string())),
        }
    }
}
