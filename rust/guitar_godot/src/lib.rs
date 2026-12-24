//! The Godot node: `main.gd` calls `GuitarNode.start`, sets knobs, and gets what was played (notes,
//! chords, beats) and the looper's reports as signals.
//! Kept apart from `guitar_pal` so that only this small crate compiles against Godot.
#![allow(clippy::too_many_arguments, reason = "the signal take_event hands GDScript all of a take at once")]

#[cfg(feature = "emulated")]
mod emulated;
mod import;
mod reports;

use std::sync::mpsc::{Receiver, TryRecvError};

use godot::classes::{INode, Node};
use godot::prelude::*;
use guitar_pal::audio::{ANDROID_MICS, AudioOptions, mic_sources};
use guitar_pal::looper::PART_NAMES;
use guitar_pal::{Command, Export, Guitar, KNOBS, LoopAction, TakeSettings};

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
    /// The WAV file being written, until its result comes.
    exporting: Option<Receiver<guitar_pal::Result<()>>>,
    /// The latency being measured, until its result comes.
    measuring: Option<Receiver<guitar_pal::Result<Option<f32>>>>,
    imports: import::Imports,
    options: AudioOptions,
    #[cfg(feature = "emulated")]
    player: Option<emulated::Player>,
    base: Base<Node>,
}

#[godot_api]
impl INode for GuitarNode {
    fn init(base: Base<Node>) -> Self {
        Self {
            guitar: None,
            exporting: None,
            measuring: None,
            imports: Default::default(),
            options: AudioOptions::default(),
            #[cfg(feature = "emulated")]
            player: None,
            base,
        }
    }

    fn process(&mut self, _delta: f64) {
        if self.guitar.as_ref().is_some_and(Guitar::failed) {
            // A device went away or the routing changed (e.g. a headset): open the audio again, same knobs.
            let params = self.guitar.take().map(|g| g.params());
            self.open(params);
        }
        self.report_export();
        self.report_latency();
        self.report_import();
        let Some(guitar) = &self.guitar else { return };
        let (heard, looped) = (guitar.music(), guitar.loop_events());
        for music in heard {
            self.emit_music(music);
        }
        for event in looped {
            self.emit_loop_status(event);
        }
    }
}

#[godot_api]
impl GuitarNode {
    #[signal]
    fn started(mic: GString, sample_rate: i64, bluetooth: bool, output: GString);
    #[signal]
    fn failed(message: GString);
    /// A single note began: "E2", MIDI number, cents off.
    #[signal]
    fn note(name: GString, midi: i64, cents: f64);
    /// The pitch in Hz heard now, about 16 times a second, and how clear it is, 0 to 1.
    #[signal]
    fn pitch(freq: f64, clarity: f64);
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
    /// The looper: count_in, recording, recorded (with `bars`), playing, queued, stopped, cleared, restored
    /// (by `undo`, with `bars`), retiming, retimed (BPM as `bars`) or refused (with `why`: empty, busy, tempo, slot, range); `slot` is an index into `slot_names`, -1 for none.
    #[signal]
    fn loop_event(kind: GString, slot: i64, bars: i64, why: GString);
    /// The record button: listening, hearing (`bars`, `bpm`, `passes` so far), cutting, took (`slot`, `bars`,
    /// `bpm`, `passes`, and the bar counts `take_length` may still pick) or missed (`why`: silence, full, busy).
    #[signal]
    fn take_event(
        kind: GString,
        slot: i64,
        bars: i64,
        bpm: f64,
        passes: i64,
        choices: PackedInt32Array,
        why: GString,
        start: i64,
        available: i64,
    );
    /// The WAV file of `export_part` or `export_song` is written, or `error` says why not.
    #[signal]
    fn exported(error: GString);

    /// What `measure_latency` found: ms, or below 0 when the tones were not heard clearly; or `error` says what went
    /// wrong.
    #[signal]
    fn latency_measured(ms: f64, error: GString);

    /// The song of `import_open` is open: `song` holds bpm (0: no beat found), seconds and
    /// sections, each with name, group, start and end (s) and bars; or `error` says why not.
    #[signal]
    fn imported(song: VarDictionary, error: GString);

    /// Starts microphone and output; `started` or `failed` follows.
    #[func]
    fn start(&mut self) {
        let params = self.guitar.take().map(|g| g.params());
        self.open(params);
    }

    #[func]
    fn is_running(&self) -> bool {
        self.guitar.is_some()
    }

    /// The connected microphones to choose from: builtin, back, usb, headset; on desktop builtin, for the system's
    /// choice, and the device names.
    #[func]
    fn mic_sources(&self) -> PackedStringArray {
        let sources = if self.options.emulated { ANDROID_MICS.map(String::from).to_vec() } else { mic_sources() };
        sources.iter().map(GString::from).collect()
    }

    /// The microphone in use; empty while stopped.
    #[func]
    fn mic_source(&self) -> GString {
        self.guitar.as_ref().map(|g| GString::from(&g.info().mic_source)).unwrap_or_default()
    }

    /// The microphone to use from the next `start` on, the built-in one while it is not connected.
    #[func]
    fn set_mic_source(&mut self, name: GString) {
        self.options.mic_source = name.to_string();
    }

    /// Whether headphones are known to be connected.
    #[func]
    fn headphones(&self) -> bool {
        self.guitar.as_ref().is_some_and(|g| g.params().headphones() == Some(true))
    }

    /// Plays test tones and finds out how late the microphone hears them; `latency_measured` follows.
    #[func]
    fn measure_latency(&mut self) {
        match &self.guitar {
            Some(g) if self.measuring.is_none() => self.measuring = Some(g.measure_latency()),
            Some(_) => {}
            None => self.signals().latency_measured().emit(-1.0, &GString::from("the audio is not running")),
        }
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

    /// Minimum, maximum and default of a knob; empty for an unknown name.
    #[func]
    fn knob_range(&self, name: GString) -> PackedFloat32Array {
        let name = name.to_string();
        KNOBS.iter().find(|k| k.0 == name).map(|k| vec![k.1, k.2, k.3]).unwrap_or_default().into_iter().collect()
    }

    /// [rms, spectrum (`bins` levels 0..1, 40 Hz .. 16 kHz, log-spaced), wave (`points` samples -1..1, about
    /// 10 ms)] of the microphone, then the rms of the output; all zero while stopped.
    #[func]
    fn analyze(&mut self, bins: u32, points: u32) -> PackedFloat32Array {
        let mut v = vec![0.0; 2 + (bins + points) as usize];
        if let Some(g) = &mut self.guitar {
            let (rms, rest) = v.split_at_mut(1);
            let (spectrum, rest) = rest.split_at_mut(bins as usize);
            let (wave, out) = rest.split_at_mut(points as usize);
            (rms[0], out[0]) = g.analyze(spectrum, wave);
        }
        PackedFloat32Array::from(v.as_slice())
    }

    /// `action`: play, clear, stop, reset; `slot` by name, "" for stop and reset.
    #[func]
    fn loop_command(&mut self, action: GString, slot: GString) {
        let action = match action.to_string().as_str() {
            "play" => LoopAction::Play,
            "clear" => LoopAction::Clear,
            "stop" => LoopAction::Stop,
            "reset" => LoopAction::Reset,
            other => return godot_error!("guitar_pal: no loop action {other}"),
        };
        let slot = slot.to_string();
        let slot = (!slot.is_empty()).then_some(slot.as_str());
        self.report(self.guitar.as_ref().map(|g| g.looper(action, slot)));
    }

    /// The record button: the first tap listens, the second cuts the loop out of what was played.
    #[func]
    fn take(&mut self) {
        self.send(Command::Take);
    }

    /// Records the part in `slot` again: listens as `take` does; the new loop keeps the name.
    #[func]
    fn retake(&mut self, slot: i64) {
        self.send(Command::Retake { slot: slot.max(0) as usize });
    }

    /// Takes back the last deleted part, retake or trim, as long as `loop_state().undo` names a slot; again, and
    /// the newer loop returns. Else takes the newest layer off the part that plays.
    #[func]
    fn undo(&mut self) {
        self.send(Command::Undo);
    }

    /// Puts the layer back that `undo` took off, as long as `loop_state().redo` names a slot.
    #[func]
    fn redo(&mut self) {
        self.send(Command::Redo);
    }

    /// Records a layer over the part that plays; again, and it is done.
    #[func]
    fn layer(&mut self) {
        self.send(Command::Layer);
    }

    /// The other length the last take offered, in bars.
    #[func]
    fn take_length(&mut self, bars: i64) {
        self.send(Command::TakeLength { bars: bars.max(1) as u32 });
    }

    #[func]
    fn trim_take(&mut self, slot: i64, start: i64, end: i64) {
        self.send(Command::TrimTake { slot: slot.max(0) as usize, start: start.max(0) as u32, end: end.max(1) as u32 });
    }

    /// What `trim_take` can choose from in `slot`: x the bar the loop starts at, y how many bars there are, z the
    /// length `take_length` suggests, 0 once the take itself is gone.
    #[func]
    fn trim_range(&self, slot: i64) -> Vector3i {
        self.guitar.as_ref().map_or(Vector3i::ZERO, |g| {
            let r = g.trim_range(slot.max(0) as usize);
            Vector3i::new(r.start as i32, r.available as i32, r.suggested.unwrap_or(0) as i32)
        })
    }

    /// quantize, repeats, beats_per_bar, min_bpm, max_bpm, fallback, bpm, take_minutes; missing keys keep their default.
    #[func]
    fn take_settings(&mut self, s: VarDictionary) {
        let d = TakeSettings::default();
        let get = |k: &str| s.get(k);
        let settings = TakeSettings {
            quantize: get("quantize").map_or(d.quantize, |v| v.to::<bool>()),
            repeats: get("repeats").map_or(d.repeats, |v| v.to::<bool>()),
            beats_per_bar: get("beats_per_bar").map_or(d.beats_per_bar, |v| v.to::<i64>().clamp(1, 16) as u32),
            min_bpm: get("min_bpm").map_or(d.min_bpm, |v| v.to::<f64>() as f32),
            max_bpm: get("max_bpm").map_or(d.max_bpm, |v| v.to::<f64>() as f32),
            fallback: get("fallback").map_or(d.fallback, |v| v.to::<bool>()),
            bpm: get("bpm").map_or(d.bpm, |v| v.to::<f64>() as f32),
            take_minutes: get("take_minutes").map_or(d.take_minutes, |v| v.to::<f64>() as f32),
        };
        self.send(Command::TakeSettings { settings });
    }

    /// The names offered for a part: Intro, Verse, Chorus, Bridge, Solo.
    #[func]
    fn part_names(&self) -> PackedStringArray {
        PART_NAMES.iter().map(|n| GString::from(*n)).collect()
    }

    /// Names the part in `slot`; when another part has the name, "Verse 2", ...
    #[func]
    fn name_part(&mut self, slot: i64, name: GString) -> GString {
        let Some(guitar) = &self.guitar else { return "Start the looper first".into() };
        match guitar.name_part(slot as usize, &name.to_string()) {
            Ok(_) => GString::new(),
            Err(error) => GString::from(&error.to_string()),
        }
    }

    /// Plays the song: `parts` as slot, times, slot, times, ...; at the end again from the start, or `endless`
    /// without the intro.
    #[func]
    fn song(&mut self, parts: PackedInt32Array, endless: bool) {
        self.send(Command::Song { parts: song_parts(&parts), endless });
    }

    /// The volume of the part in `slot`: 1 as recorded, at most 2; `loop_state().slot_gain` has it.
    #[func]
    fn part_volume(&mut self, slot: i64, gain: f64) {
        self.send(Command::PartVolume { slot: slot.max(0) as usize, gain: gain as f32 });
    }

    /// A playing loop fades out over `seconds` on stop; 0 stops at once.
    #[func]
    fn stop_fade(&mut self, seconds: f64) {
        self.send(Command::StopFade { seconds: seconds as f32 });
    }

    /// Microphone samples that arrived clipped since the start: the phone's input is too hot.
    #[func]
    fn input_clipped(&self) -> i64 {
        self.guitar.as_ref().map_or(0, |g| g.input_clipped() as i64)
    }

    /// How often the microphone was interrupted since the start: x times it ran dry, y times too much piled up.
    #[func]
    fn mic_breaks(&self) -> Vector2i {
        self.guitar.as_ref().map_or(Vector2i::ZERO, |g| {
            let (gaps, skips) = g.mic_breaks();
            Vector2i::new(gaps as i32, skips as i32)
        })
    }

    /// How often the output ran dry since the start.
    #[func]
    fn output_breaks(&self) -> i64 {
        self.guitar.as_ref().map_or(0, |g| g.output_breaks() as i64)
    }

    /// The frames per audio callback asked for; 0 where the platform chooses: on desktop, and over Bluetooth.
    #[func]
    fn buffer_frames(&self) -> i64 {
        self.guitar.as_ref().and_then(|g| g.info().buffer_frames).unwrap_or(0).into()
    }

    /// Frames per audio callback on Android, from the next `start` on.
    #[func]
    fn set_buffer_frames(&mut self, frames: i64) {
        if cfg!(target_os = "android") {
            self.options.buffer_frames = Some(frames.clamp(96, 960) as u32);
        }
    }

    /// Clicks on every beat, also without a loop.
    #[func]
    fn metronome(&mut self, on: bool) {
        self.send(Command::Metronome { on });
    }

    /// The metronome's tempo while there are no parts.
    #[func]
    fn tempo(&mut self, bpm: f64, beats_per_bar: i64) {
        self.send(Command::Tempo { bpm: bpm as f32, beats_per_bar: beats_per_bar.clamp(1, 16) as u32 });
    }

    /// All parts at another tempo and the same pitch; `loop_event` says "retiming", then "retimed" or "refused".
    #[func]
    fn retime(&mut self, bpm: f64) {
        self.send(Command::Retime { bpm: bpm as f32 });
    }

    #[func]
    fn slot_names(&self) -> PackedStringArray {
        self.guitar.as_ref().map(|g| g.slot_names().iter().map(GString::from).collect()).unwrap_or_default()
    }

    /// running, counting_in, recording / playing / queued / undo / redo (slot or -1), fading (a loop on its way
    /// out), layering, bar, bars, beat, beat_phase, bpm, beats_per_bar, metronome, song_part (or -1), slot_bars
    /// (bars per slot, 0 = empty), slot_gain (volume per slot), slot_layers (layers heard per slot),
    /// strikes on a beat of the metronome so far, strike_beat and strike_ms (after the beat; below 0 before) of the last.
    #[func]
    fn loop_state(&self) -> VarDictionary {
        let st = self.guitar.as_ref().map(Guitar::loop_state).unwrap_or_default();
        let slot = |s: Option<usize>| s.map_or(-1, |s| s as i64);
        let slot_bars: PackedInt32Array = st.slot_bars.iter().map(|&b| b as i32).collect();
        let slot_gain = PackedFloat32Array::from(st.slot_gain);
        let slot_layers: PackedInt32Array = st.slot_layers.iter().map(|&n| n as i32).collect();
        vdict! {
            "running" => st.running,
            "counting_in" => st.counting_in,
            "recording" => slot(st.recording),
            "playing" => slot(st.playing),
            "fading" => st.fading,
            "queued" => slot(st.queued),
            "bar" => st.bar as i64,
            "bars" => st.bars as i64,
            "beat" => st.beat as i64,
            "beat_phase" => st.beat_phase as f64,
            "bpm" => st.bpm as f64,
            "click_bpm" => st.click_bpm as f64,
            "beats_per_bar" => st.beats_per_bar as i64,
            "metronome" => st.metronome,
            "slot_bars" => &slot_bars,
            "slot_gain" => &slot_gain,
            "song_part" => slot(st.song_part),
            "undo" => slot(st.undo),
            "redo" => slot(st.redo),
            "layering" => st.layering,
            "slot_layers" => &slot_layers,
            "strikes" => st.strikes as i64,
            "strike_beat" => st.strike_beat as i64,
            "strike_ms" => st.strike_ms as f64,
        }
    }

    /// The songs saved in `dir`, by name.
    #[func]
    fn songs(&self, dir: GString) -> PackedStringArray {
        let dir = std::path::PathBuf::from(dir.to_string());
        self.guitar.as_ref().map(|g| g.songs(&dir).iter().map(GString::from).collect()).unwrap_or_default()
    }

    /// The slots the song `name` in `dir` has loops for.
    #[func]
    fn song_slots(&self, dir: GString, name: GString) -> PackedInt32Array {
        let dir = std::path::PathBuf::from(dir.to_string());
        let slots = self.guitar.as_ref().map(|g| g.song_slots(&dir, &name.to_string())).unwrap_or_default();
        slots.into_iter().map(|s| s as i32).collect()
    }

    /// Saves the loops, names and tempo as the song `name` in `dir`, over one of that name; the error or "".
    #[func]
    fn save_song(&self, dir: GString, name: GString) -> GString {
        let dir = std::path::PathBuf::from(dir.to_string());
        self.song_result(self.guitar.as_ref().map(|g| g.save_song(&dir, &name.to_string())))
    }

    /// Deletes the song `name` from `dir`; the error or "".
    #[func]
    fn delete_song(&self, dir: GString, name: GString) -> GString {
        let dir = std::path::PathBuf::from(dir.to_string());
        self.song_result(self.guitar.as_ref().map(|g| g.delete_song(&dir, &name.to_string())))
    }

    /// Replaces the loops, names and tempo with the song `name` from `dir`; the error or "".
    #[func]
    fn load_song(&self, dir: GString, name: GString) -> GString {
        let dir = std::path::PathBuf::from(dir.to_string());
        self.song_result(self.guitar.as_ref().map(|g| g.load_song(&dir, &name.to_string())))
    }

    /// Writes the part in `slot` to `path` as WAV, dry and exactly its bars; `exported` follows.
    #[func]
    fn export_part(&mut self, slot: i64, path: GString) {
        self.export(Export::Part(slot.max(0) as usize), path);
    }

    /// Writes `parts` (slot, times, slot, times, ...) with the effects to `path` as WAV; `exported` follows.
    #[func]
    fn export_song(&mut self, parts: PackedInt32Array, path: GString) {
        self.export(Export::Song(song_parts(&parts)), path);
    }
}

/// What the thread behind `pending` came to, once; an error when it ended without a word.
pub(crate) fn take_result<T>(pending: &mut Option<Receiver<guitar_pal::Result<T>>>) -> Option<guitar_pal::Result<T>> {
    let result = match pending.as_ref()?.try_recv() {
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err(guitar_pal::Error::Song("something went wrong with this file".into())),
        Ok(result) => result,
    };
    *pending = None;
    Some(result)
}

/// (slot, times) of slot, times, slot, times, ...
fn song_parts(flat: &PackedInt32Array) -> Vec<(usize, u32)> {
    flat.as_slice().as_chunks::<2>().0.iter().map(|&[s, n]| (s.max(0) as usize, n.max(1) as u32)).collect()
}

impl GuitarNode {
    fn export(&mut self, what: Export, path: GString) {
        let error = match &self.guitar {
            None => "the audio is not running",
            Some(_) if self.exporting.is_some() => "another file is still being written",
            Some(g) => {
                self.exporting = Some(g.export_wav(what, path.to_string().into()));
                return;
            }
        };
        self.signals().exported().emit(&GString::from(error));
    }

    fn report_export(&mut self) {
        let Some(result) = take_result(&mut self.exporting) else { return };
        let error = result.err().map(|e| GString::from(&e.to_string())).unwrap_or_default();
        self.signals().exported().emit(&error);
    }

    fn report_latency(&mut self) {
        let Some(result) = take_result(&mut self.measuring) else { return };
        let (ms, error) = match result {
            Ok(ms) => (ms.map_or(-1.0, f64::from), GString::new()),
            Err(e) => (-1.0, GString::from(&e.to_string())),
        };
        self.signals().latency_measured().emit(ms, &error);
    }

    fn send(&self, cmd: Command) {
        self.report(self.guitar.as_ref().map(|g| g.send(&cmd)));
    }

    fn song_result(&self, r: Option<guitar_pal::Result<()>>) -> GString {
        match r {
            None => GString::from("the audio is not running"),
            Some(Err(e)) => GString::from(&e.to_string()),
            Some(Ok(())) => GString::new(),
        }
    }

    fn report(&self, r: Option<guitar_pal::Result<()>>) {
        if let Some(Err(e)) = r {
            godot_error!("guitar_pal: {e}");
        }
    }

    fn open(&mut self, params: Option<std::sync::Arc<guitar_pal::Params>>) {
        if self.measuring.take().is_some() {
            // It was measured on the devices used until now.
            let error = GString::from("the audio started again, please measure again");
            self.signals().latency_measured().emit(-1.0, &error);
        }
        match Guitar::start(self.options.clone(), params) {
            Ok(g) => {
                let info = g.info();
                self.guitar = Some(g);
                let mic = format!("{} ({})", info.mic_name, info.mic_source);
                let output = GString::from(&info.output);
                self.signals().started().emit(&GString::from(&mic), info.sample_rate as i64, info.bluetooth, &output);
            }
            Err(e) => self.signals().failed().emit(&GString::from(&e.to_string())),
        }
    }
}
