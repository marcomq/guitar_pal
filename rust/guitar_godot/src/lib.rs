//! The Godot node: `main.gd` calls `GuitarNode.start`, sets knobs, and gets the guard's reports and what was
//! played (notes, chords, beats), the looper's and the voice's reports as signals.
//! Kept apart from `guitar_pal` so that only this small crate compiles against Godot.
#![allow(clippy::too_many_arguments, reason = "the signal take_event hands GDScript all of a take at once")]

use godot::classes::{INode, Node};
use godot::prelude::*;
use guitar_pal::audio::AudioOptions;
use guitar_pal::looper::PART_NAMES;
use guitar_pal::remote::{self, Remote};
use guitar_pal::{Command, Guitar, KNOBS, LoopAction, LoopStatus, Music, Status, TakeSettings, VoiceStatus};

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
    remote: Option<Remote>,
    guitar: Option<Guitar>,
    /// The models' folder while the voice is on; it comes back when the audio is opened again.
    voice: Option<std::path::PathBuf>,
    wake: bool,
    base: Base<Node>,
}

#[godot_api]
impl INode for GuitarNode {
    fn init(base: Base<Node>) -> Self {
        Self { remote: None, guitar: None, voice: None, wake: false, base }
    }

    fn process(&mut self, _delta: f64) {
        if self.guitar.as_ref().is_some_and(Guitar::failed) {
            // A device went away or the routing changed (e.g. a headset): open the audio again, same knobs.
            let params = self.guitar.take().map(|g| g.params());
            self.open(params);
        }
        let Some(guitar) = &self.guitar else { return };
        let (statuses, heard, looped, voiced) =
            (guitar.status(), guitar.music(), guitar.loop_events(), guitar.voice_events());
        for v in voiced {
            let (kind, text, understood) = match v {
                VoiceStatus::Downloading => ("downloading", String::new(), false),
                VoiceStatus::Ready => ("ready", String::new(), false),
                VoiceStatus::Heard { text, understood } => ("heard", text, understood),
                VoiceStatus::Failed { message } => ("failed", message, false),
            };
            self.signals().voice_event().emit(&GString::from(kind), &GString::from(&text), understood);
        }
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
        for e in looped {
            if let Some(remote) = &self.remote {
                remote.event(&e);
            }
            let mut s = self.signals();
            let (kind, slot, bars, why) = match e {
                LoopStatus::CountIn { slot } => ("count_in", slot as i64, 0, ""),
                LoopStatus::Recording { slot } => ("recording", slot as i64, 0, ""),
                LoopStatus::Recorded { slot, bars } => ("recorded", slot as i64, bars as i64, ""),
                LoopStatus::Playing { slot } => ("playing", slot as i64, 0, ""),
                LoopStatus::Queued { slot } => ("queued", slot as i64, 0, ""),
                LoopStatus::Stopped => ("stopped", -1, 0, ""),
                LoopStatus::Cleared { slot } => ("cleared", slot as i64, 0, ""),
                LoopStatus::Deleted { .. } => continue,
                LoopStatus::Loaded { slot, bars } => ("loaded", slot as i64, bars as i64, ""),
                LoopStatus::Tempo { bpm, beats_per_bar } => {
                    s.tempo_changed().emit(bpm as f64, beats_per_bar as i64);
                    continue;
                }
                LoopStatus::Refused { slot, ref why } => {
                    s.loop_event().emit(
                        &GString::from("refused"),
                        slot.map_or(-1, |s| s as i64),
                        0,
                        &GString::from(why),
                    );
                    continue;
                }
                LoopStatus::Listening | LoopStatus::Cutting => {
                    let kind = if e == LoopStatus::Listening { "listening" } else { "cutting" };
                    s.take_event().emit(
                        &GString::from(kind),
                        -1,
                        0,
                        0.0,
                        0,
                        &PackedInt32Array::new(),
                        &GString::new(),
                        0,
                        0,
                    );
                    continue;
                }
                LoopStatus::Hearing { bars, passes, bpm } => {
                    let none = PackedInt32Array::new();
                    s.take_event().emit(
                        &GString::from("hearing"),
                        -1,
                        bars as i64,
                        bpm as f64,
                        passes as i64,
                        &none,
                        &GString::new(),
                        0,
                        0,
                    );
                    continue;
                }
                LoopStatus::Took { slot, bars, bpm, passes, ref choices, start, available } => {
                    let choices: PackedInt32Array = choices.iter().map(|&c| c as i32).collect();
                    let (kind, slot) = (GString::from("took"), slot as i64);
                    s.take_event().emit(
                        &kind,
                        slot,
                        bars as i64,
                        bpm as f64,
                        passes as i64,
                        &choices,
                        &GString::new(),
                        start as i64,
                        available as i64,
                    );
                    continue;
                }
                LoopStatus::Missed { ref why } => {
                    let none = PackedInt32Array::new();
                    s.take_event().emit(&GString::from("missed"), -1, 0, 0.0, 0, &none, &GString::from(why), 0, 0);
                    continue;
                }
            };
            s.loop_event().emit(&GString::from(kind), slot, bars, &GString::from(why));
        }
    }
}

#[godot_api]
impl GuitarNode {
    #[func]
    fn remote_init(&mut self, path: GString) -> GString {
        match Remote::new(path.to_string().into()) {
            Ok(r) => {
                if let Some(g) = &self.guitar {
                    r.attach(g);
                }
                self.remote = Some(r);
                GString::new()
            }
            Err(e) => GString::from(&e.to_string()),
        }
    }

    #[func]
    fn remote_action(&mut self, action: GString, arg: GString, value: i32) -> GString {
        let Some(remote) = self.remote.as_mut() else { return "Remote unavailable".into() };
        let action = action.to_string();
        let result = remote.action(&action, &arg.to_string(), value);
        if let Some(g) = &self.guitar {
            remote.attach(g);
            if result.is_ok()
                && action == "share"
                && value != 0
                && let Some(slot) = g.loop_state().playing
            {
                remote.event(&LoopStatus::Playing { slot });
            }
        }
        result.err().map(|e| GString::from(&e.to_string())).unwrap_or_default()
    }

    #[func]
    fn replay_shared_part(&self, slot: i64) {
        if let Some(remote) = &self.remote
            && let Ok(slot) = usize::try_from(slot)
        {
            remote.event(&LoopStatus::Playing { slot });
        }
    }

    #[func]
    fn remote_status(&self) -> GString {
        self.remote.as_ref().map(|r| GString::from(&r.status())).unwrap_or_default()
    }

    #[func]
    fn pairing_qr(&self, code: GString) -> PackedByteArray {
        remote::qr(&code.to_string()).as_slice().into()
    }

    #[func]
    fn pairing_scan(&self, width: i32, pixels: PackedByteArray) -> GString {
        GString::from(&remote::scan(width as usize, pixels.as_slice()).unwrap_or_default())
    }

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
    /// The looper: count_in, recording, recorded (with `bars`), playing, queued, stopped, cleared or refused
    /// (with `why`: empty, busy, tempo, slot); `slot` is an index into `slot_names`, -1 for none.
    #[signal]
    fn loop_event(kind: GString, slot: i64, bars: i64, why: GString);
    #[signal]
    fn tempo_changed(bpm: f64, beats_per_bar: i64);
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
    /// The voice: downloading, ready, heard (`text`, and whether it held a command) or failed (`text` says why).
    #[signal]
    fn voice_event(kind: GString, text: GString, understood: bool);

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

    /// `action`: select (record when empty, end the take, else play), record, play, clear, stop, reset; `slot`
    /// by name, "" for stop and reset.
    #[func]
    fn loop_command(&mut self, action: GString, slot: GString) {
        let action = match action.to_string().as_str() {
            "select" => LoopAction::Select,
            "record" => LoopAction::Record,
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

    /// Only while no slot holds a loop and the looper is stopped; else `loop_event` says refused / tempo.
    #[func]
    fn loop_tempo(&mut self, bpm: f64, beats_per_bar: i64) {
        let cmd = Command::LoopTempo { bpm: bpm as f32, beats_per_bar: beats_per_bar.clamp(1, 16) as u32 };
        self.send(cmd);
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

    /// The other length the last take offered, in bars.
    #[func]
    fn take_length(&mut self, bars: i64) {
        self.send(Command::TakeLength { bars: bars.max(1) as u32 });
    }

    #[func]
    fn trim_take(&mut self, slot: i64, start: i64, end: i64) {
        self.send(Command::TrimTake { slot: slot.max(0) as usize, start: start.max(0) as u32, end: end.max(1) as u32 });
    }

    /// quantize, repeats, beats_per_bar, min_bpm, max_bpm, fallback, bpm; missing keys keep their default.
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
            Ok(actual) => {
                if let Some(remote) = &self.remote {
                    remote.rename_part(slot as usize, actual);
                }
                GString::new()
            }
            Err(error) => GString::from(&error.to_string()),
        }
    }

    /// Plays the song: `parts` as slot, times, slot, times, ...; at the end again from the start, or `endless`
    /// without the intro.
    #[func]
    fn song(&mut self, parts: PackedInt32Array, endless: bool) {
        let parts =
            parts.as_slice().as_chunks::<2>().0.iter().map(|&[s, n]| (s.max(0) as usize, n.max(1) as u32)).collect();
        self.send(Command::Song { parts, endless });
    }

    /// Whether this build understands voice commands.
    #[func]
    fn has_voice(&self) -> bool {
        Guitar::has_voice()
    }

    /// Microphone samples that arrived clipped since the start: the phone's input is too hot.
    #[func]
    fn input_clipped(&self) -> i64 {
        self.guitar.as_ref().map_or(0, |g| g.input_clipped() as i64)
    }

    #[func]
    fn metronome(&mut self, on: bool) {
        self.send(Command::Metronome { on });
    }

    /// A queued slot takes over at the end of the playing loop instead of on the next bar line.
    #[func]
    fn loop_switch(&mut self, at_loop_end: bool) {
        self.send(Command::LoopSwitch { at_loop_end });
    }

    #[func]
    fn rename_slot(&mut self, slot: GString, name: GString) {
        self.send(Command::RenameSlot { slot: slot.to_string(), name: name.to_string() });
    }

    #[func]
    fn slot_names(&self) -> PackedStringArray {
        self.guitar.as_ref().map(|g| g.slot_names().iter().map(GString::from).collect()).unwrap_or_default()
    }

    /// running, counting_in, recording / playing / queued (slot or -1), bar, bars, beat, beat_phase,
    /// switch_in_beats (-1 for none), bpm, beats_per_bar, metronome, slot_bars (bars per slot, 0 = empty).
    #[func]
    fn loop_state(&self) -> VarDictionary {
        let st = self.guitar.as_ref().map(Guitar::loop_state).unwrap_or_default();
        let slot = |s: Option<usize>| s.map_or(-1, |s| s as i64);
        let slot_bars: PackedInt32Array = st.slot_bars.iter().map(|&b| b as i32).collect();
        vdict! {
            "running" => st.running,
            "counting_in" => st.counting_in,
            "recording" => slot(st.recording),
            "playing" => slot(st.playing),
            "queued" => slot(st.queued),
            "bar" => st.bar as i64,
            "bars" => st.bars as i64,
            "beat" => st.beat as i64,
            "beat_phase" => st.beat_phase as f64,
            "switch_in_beats" => st.switch_in_beats.map_or(-1, |b| b as i64),
            "bpm" => st.bpm as f64,
            "beats_per_bar" => st.beats_per_bar as i64,
            "metronome" => st.metronome,
            "slot_bars" => &slot_bars,
            "song_part" => slot(st.song_part),
        }
    }

    /// Listens for voice commands; downloads the models into `models_dir` first (about 700 MB) if needed.
    #[func]
    fn start_voice(&mut self, models_dir: GString) {
        self.voice = Some(models_dir.to_string().into());
        self.open_voice();
    }

    #[func]
    fn stop_voice(&mut self) {
        self.voice = None;
        if let Some(g) = &mut self.guitar {
            g.stop_voice();
        }
    }

    /// With `on`, only words after "Pal" count.
    #[func]
    fn voice_wake(&mut self, on: bool) {
        self.wake = on;
        if let Some(g) = &self.guitar {
            g.set_voice_wake(on);
        }
    }

    /// The running download: done and total bytes, both 0 without one.
    #[func]
    fn voice_progress(&self) -> VarDictionary {
        let (done, total) = self.guitar.as_ref().map_or((0, 0), Guitar::voice_progress);
        vdict! { "done" => done as i64, "total" => total as i64 }
    }

    /// The songs saved in `dir`, by name.
    #[func]
    fn songs(&self, dir: GString) -> PackedStringArray {
        let dir = std::path::PathBuf::from(dir.to_string());
        self.guitar.as_ref().map(|g| g.songs(&dir).iter().map(GString::from).collect()).unwrap_or_default()
    }

    /// Saves the loops, names and tempo as the song `name` in `dir`, over one of that name; the error or "".
    #[func]
    fn save_song(&self, dir: GString, name: GString) -> GString {
        let dir = std::path::PathBuf::from(dir.to_string());
        self.song_result(self.guitar.as_ref().map(|g| g.save_song(&dir, &name.to_string())))
    }

    /// Replaces the loops, names and tempo with the song `name` from `dir`; the error or "".
    #[func]
    fn load_song(&self, dir: GString, name: GString) -> GString {
        let dir = std::path::PathBuf::from(dir.to_string());
        self.song_result(self.guitar.as_ref().map(|g| g.load_song(&dir, &name.to_string())))
    }

    /// The delay the app adds between microphone and output, in ms (the devices add their own).
    #[func]
    fn buffer_ms(&self) -> f64 {
        self.guitar.as_ref().map_or(0.0, |g| g.buffer_ms() as f64)
    }
}

impl GuitarNode {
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

    fn open_voice(&mut self) {
        if let (Some(g), Some(models)) = (&mut self.guitar, &self.voice) {
            g.set_voice_wake(self.wake);
            g.start_voice(models.clone());
        }
    }

    fn open(&mut self, params: Option<std::sync::Arc<guitar_pal::Params>>) {
        match Guitar::start(AudioOptions::default(), params) {
            Ok(g) => {
                let info = g.info();
                if let Some(r) = &self.remote {
                    r.attach(&g);
                }
                self.guitar = Some(g);
                self.open_voice();
                let mic = format!("{} ({})", info.mic_name, info.mic_source.name());
                self.signals().started().emit(&GString::from(&mic), info.sample_rate as i64, info.bluetooth);
            }
            Err(e) => self.signals().failed().emit(&GString::from(&e.to_string())),
        }
    }
}
