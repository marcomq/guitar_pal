//! `Guitar`: the effect as a whole. `start` deploys the control routes, opens the audio with the looper and
//! starts the listening thread, the looper's reporter and the headphones watcher; dropping it stops all of it, the
//! audio first.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use fx::Params;
use fx::backing::BackingCommand;
use fx::clock::BarClock;
use fx::display::Display;
use fx::looper::{LoopSnapshot, SLOTS};

use crate::audio::{Audio, AudioOptions, headphones_connected};
use crate::backing::BackingDesk;
use crate::control::{Command, Control};
use crate::export::{Export, LoopCopy, Recording};
use crate::headphones::Headphones;
use crate::latency::LatencyDesk;
use crate::listen::Listen;
use crate::looper::{Desk, LoopAction, LoopStatus, Reporter, TrimRange};
use crate::music::Music;
use crate::song::{self, SavedLoop, Song};
use crate::take::Taker;
use crate::{Error, Result};

/// One second of microphone for the listening thread, which reads it every few ms, so it never fills up.
const TAP_SECONDS: usize = 1;
/// A quarter second of (microphone, output) pairs for the display; the UI reads it every frame, and drops what
/// it missed.
const DISPLAY_SECONDS: f32 = 0.25;
/// The looper copies 300 times as fast as it plays: a part of 30 minutes takes 6 s, with all its layers 54 s.
const EXPORT_WAIT: Duration = Duration::from_secs(100);
// There is one export ring per running engine. Saving and exporting use the same ring.
static EXPORT: Mutex<()> = Mutex::new(());

/// What the audio side found when it started.
#[derive(Clone, Debug)]
pub struct Info {
    pub sample_rate: u32,
    pub mic_name: String,
    /// The microphone in use, one of `audio::mic_sources`.
    pub mic_source: String,
    /// Bluetooth output: far too late to play along.
    pub bluetooth: bool,
    /// What the sound comes out of, by name.
    pub output: String,
    /// The callback size asked for, see `AudioOptions`.
    pub buffer_frames: Option<u32>,
}

pub struct Guitar {
    // Dropped in this order: the sound stops first, the routes last.
    audio: Audio,
    _headphones: Option<Headphones>,
    _listen: Listen,
    _taker: Taker,
    _reporter: Reporter,
    control: Control,
    desk: Arc<Mutex<Desk>>,
    backing: Mutex<BackingDesk>,
    latency: Arc<Mutex<LatencyDesk>>,
    params: Arc<Params>,
    display_rx: rtrb::Consumer<f32>,
    mic_display: Display,
    out_display: Display,
    mic_buf: Vec<f32>,
    out_buf: Vec<f32>,
}

impl Guitar {
    /// Starts with the knobs of `params`, e.g. those of a `Guitar` stopped before; `None` for the defaults.
    /// Only one `Guitar` may run at a time: stop the old one first (they share the routes' names).
    pub fn start(opts: AudioOptions, params: Option<Arc<Params>>) -> Result<Self> {
        let params = params.unwrap_or_default();
        let (desk, loop_audio, loop_reports) = Desk::new();
        let desk = Arc::new(Mutex::new(desk));
        let control = Control::deploy_with_looper(params.clone(), Some(desk.clone()))?;
        let (listen_tap, listening) = rtrb::RingBuffer::new(opts.sample_rate as usize * TAP_SECONDS);
        let (display_tx, display_rx) = rtrb::RingBuffer::new(2 * (opts.sample_rate as f32 * DISPLAY_SECONDS) as usize);
        let (backing, backing_audio) = BackingDesk::new();
        let (latency, latency_audio) = LatencyDesk::new();
        if !opts.emulated {
            // Known before the first sound: the microphone must not reach the loudspeaker even for a moment.
            params.set_headphones(headphones_connected());
        }
        let emulated = opts.emulated;
        let audio =
            Audio::start(opts, params.clone(), listen_tap, display_tx, loop_audio, backing_audio, latency_audio)?;
        desk.lock().unwrap_or_else(|e| e.into_inner()).attach(audio.sample_rate as f32, audio.loop_state.clone());
        let reporter = Reporter::start(loop_reports, control.loop_publisher());
        let taker = Taker::start(desk.clone(), control.loop_publisher());
        let headphones = (!emulated).then(|| Headphones::watch(control.command_publisher()));
        let listen = Listen::start(audio.sample_rate, listening);
        let rate = audio.sample_rate as f32;
        Ok(Self {
            audio,
            _headphones: headphones,
            _listen: listen,
            _taker: taker,
            _reporter: reporter,
            control,
            desk,
            backing: Mutex::new(backing),
            latency: Arc::new(Mutex::new(latency)),
            params,
            display_rx,
            mic_display: Display::new(rate),
            out_display: Display::new(rate),
            mic_buf: Vec::new(),
            out_buf: Vec::new(),
        })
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

    /// Notes, chords and beats heard since the last call, from `[music.events]`.
    pub fn music(&self) -> Vec<Music> {
        self.control.drain_music()
    }

    /// Tells the looper what to do with a slot, by name, through `[fx.control]`.
    pub fn looper(&self, action: LoopAction, slot: Option<&str>) -> Result<()> {
        self.control.send(&Command::Loop { action, slot: slot.map(String::from) })
    }

    /// Any other command, e.g. `Command::Take`, through `[fx.control]`.
    pub fn send(&self, command: &Command) -> Result<()> {
        self.control.send(command)
    }

    /// Where the looper is now, for every UI frame.
    pub fn loop_state(&self) -> LoopSnapshot {
        self.audio.loop_state.snapshot()
    }

    /// What the looper did since the last call, from `[loop.status]`.
    pub fn loop_events(&self) -> Vec<LoopStatus> {
        self.control.drain_loop()
    }

    pub fn slot_names(&self) -> [String; SLOTS] {
        self.desk().slots().names().clone()
    }

    /// What the part in `slot` can be trimmed to with `Command::TrimTake`.
    pub fn trim_range(&self, slot: usize) -> TrimRange {
        self.desk().trim_range(slot)
    }

    pub fn name_part(&self, slot: usize, name: &str) -> Result<String> {
        let bars = self.loop_state().slot_bars;
        if bars.get(slot).is_none_or(|&bars| bars == 0) {
            return Err(Error::Song("Choose a recorded part".into()));
        }
        self.desk().name_part(slot, name, &bars).map_err(Error::Song)
    }

    /// The songs saved in `dir`.
    pub fn songs(&self, dir: &Path) -> Vec<String> {
        song::list(dir)
    }

    /// Saves the loops, their names and the tempo as the song `name` in `dir`, over one of that name.
    pub fn save_song(&self, dir: &Path, name: &str) -> Result<()> {
        let folder = song::folder(dir, name)?;
        let st = self.loop_state();
        if st.recording.is_some() || st.layering {
            return Err(Error::Song("stop the recording first".into()));
        }
        let full: Vec<usize> = (0..SLOTS).filter(|&s| st.slot_bars[s] > 0).collect();
        if full.is_empty() {
            return Err(Error::Song("nothing recorded yet".into()));
        }
        let names = self.slot_names();
        let (mut audio, mut loops) = (Vec::new(), Vec::new());
        for slot in full {
            let (pcm, frames, _) = Self::export(&self.desk, slot)?;
            audio.push((pcm, frames as usize));
            let file = song::file_name(slot, &names[slot]);
            loops.push(SavedLoop { slot, bars: st.slot_bars[slot], file, gain: st.slot_gain[slot] });
        }
        let song = Song {
            bpm: st.bpm,
            beats_per_bar: st.beats_per_bar,
            rate: self.audio.sample_rate,
            names: names.to_vec(),
            loops,
        };
        let pcm: Vec<&[f32]> = audio.iter().map(|(p, frames)| &p[..2 * frames]).collect();
        song::write(&folder, &song, &pcm)
    }

    /// The slots the song `name` in `dir` has loops for.
    pub fn song_slots(&self, dir: &Path, name: &str) -> Vec<usize> {
        let song = song::folder(dir, name).and_then(|folder| song::read(&folder));
        song.map(|s| s.loops.iter().map(|l| l.slot).collect()).unwrap_or_default()
    }

    /// Deletes the song `name` from `dir`; the loops in the looper stay.
    pub fn delete_song(&self, dir: &Path, name: &str) -> Result<()> {
        song::delete(dir, name)
    }

    /// Replaces the loops, names and tempo with the song `name` from `dir`; the looper stops.
    pub fn load_song(&self, dir: &Path, name: &str) -> Result<()> {
        let folder = song::folder(dir, name)?;
        let song = song::read(&folder)?;
        let rate = self.audio.sample_rate;
        let bar = BarClock::new(rate as f32, song.bpm, song.beats_per_bar).samples_per_bar() as usize;
        let names: [String; SLOTS] =
            song.names.clone().try_into().map_err(|_| Error::Song(format!("{name}: needs {SLOTS} names")))?;
        let mut loops = Vec::new();
        for l in &song.loops {
            let (from, mut pcm) = song::read_wav(&folder.join(&l.file))?;
            if from != rate {
                pcm = song::resample(&pcm, from, rate);
            }
            pcm.resize(pcm.len().max(2 * l.bars as usize * bar), 0.0);
            loops.push((l.slot, pcm.into_boxed_slice(), l.bars, l.gain));
        }
        let mut desk = self.desk();
        if !desk.set_names(names) {
            return Err(Error::Song(format!("{name}: the slot names must differ")));
        }
        desk.act(LoopAction::Reset, None).map_err(Error::Song)?;
        desk.tempo(song.bpm, song.beats_per_bar).map_err(Error::Song)?;
        for (slot, audio, bars, gain) in loops {
            desk.load(slot, audio, bars).map_err(Error::Song)?;
            desk.volume(slot, gain).map_err(Error::Song)?;
        }
        Ok(())
    }

    /// Writes a part or the song to `path` as WAV, on a thread of its own: the result comes when it is done.
    pub fn export_wav(&self, what: Export, path: PathBuf) -> mpsc::Receiver<Result<()>> {
        let (done, result) = mpsc::channel();
        let (desk, params, rate) = (self.desk.clone(), self.params(), self.audio.sample_rate);
        let state = self.audio.loop_state.clone();
        let revisions: [u64; SLOTS] = std::array::from_fn(|s| state.slot_revision[s].load(Ordering::Relaxed));
        let st = state.snapshot();
        std::thread::spawn(move || {
            let copy = |slot: usize| {
                let bars = st.slot_bars.get(slot).copied().unwrap_or(0);
                if bars == 0 {
                    return Err(Error::Song(format!("slot {} is empty", slot + 1)));
                }
                let (pcm, frames, revision) = Self::export(&desk, slot)?;
                let now = state.snapshot();
                let same_grid = (now.bpm, now.beats_per_bar) == (st.bpm, st.beats_per_bar);
                if revision != revisions[slot] || now.slot_bars[slot] != bars || !same_grid {
                    return Err(Error::Song("a part changed meanwhile, please export again".into()));
                }
                Ok(LoopCopy { slot, audio: pcm[..2 * frames as usize].into(), bars, gain: now.slot_gain[slot] })
            };
            let loops: Result<Vec<LoopCopy>> = what.slots().into_iter().map(copy).collect();
            let written = loops.and_then(|loops| {
                Recording { rate, bpm: st.bpm, beats_per_bar: st.beats_per_bar, loops }.write(&what, &params, &path)
            });
            let _ = done.send(written);
        });
        result
    }

    /// Plays a finished song beside the loops, see `fx::backing`.
    pub fn backing(&self, command: BackingCommand) -> Result<()> {
        self.backing.lock().unwrap_or_else(|e| e.into_inner()).send(command)
    }

    /// Plays test tones instead of everything else and finds out how many ms later the microphone hears them, `None`
    /// when it does not hear them clearly. The knob `latency_ms` stays as it is.
    pub fn measure_latency(&self) -> mpsc::Receiver<Result<Option<f32>>> {
        let (done, result) = mpsc::channel();
        let (desk, rate) = (self.latency.clone(), self.audio.sample_rate as f32);
        std::thread::spawn(move || {
            let measured = desk.lock().unwrap_or_else(|e| e.into_inner()).measure(rate);
            let _ = done.send(measured);
        });
        result
    }

    /// A copy of the loop, its frame count, and the slot revision of the copied audio.
    pub(crate) fn export(desk: &Mutex<Desk>, slot: usize) -> Result<(Box<[f32]>, u64, u64)> {
        let _guard = EXPORT.lock().unwrap_or_else(|e| e.into_inner());
        let lock = || desk.lock().unwrap_or_else(|e| e.into_inner());
        let generation = {
            let mut desk = lock();
            // The answer to one that was given up may still be there.
            while desk.take_export().is_some() {}
            desk.export(slot).map_err(Error::Song)?;
            desk.generation()
        };
        let start = Instant::now();
        while start.elapsed() < EXPORT_WAIT {
            if let Some((got, pcm, frames, revision)) = lock().take_export()
                && got == slot
            {
                return Ok((pcm, frames, revision));
            }
            if lock().generation() != generation {
                return Err(Error::Song("the parts were deleted meanwhile".into()));
            }
            if lock().is_silent() {
                return Err(Error::Song("the audio stopped meanwhile".into()));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(Error::Song(format!("the looper did not hand over slot {}", slot + 1)))
    }

    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.desk.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Microphone samples that arrived clipped since the start: the phone's input is too hot.
    pub fn input_clipped(&self) -> usize {
        self.audio.stats.input_clipped.load(Ordering::Relaxed)
    }

    /// How often the microphone was interrupted since the start: it ran dry, and too much had piled up.
    pub fn mic_breaks(&self) -> (usize, usize) {
        let b = &self.audio.stats.mic_breaks;
        (b.gaps.load(Ordering::Relaxed), b.skips.load(Ordering::Relaxed))
    }

    /// How often the output ran dry since the start.
    pub fn output_breaks(&self) -> usize {
        self.audio.stats.output_breaks.load(Ordering::Relaxed)
    }

    pub fn info(&self) -> Info {
        let a = &self.audio;
        Info {
            sample_rate: a.sample_rate,
            mic_name: a.mic_name.clone(),
            mic_source: a.mic_source.clone(),
            bluetooth: a.bluetooth,
            output: a.output.clone(),
            buffer_frames: a.buffer_frames,
        }
    }

    /// What the microphone sounds like now, for the UI (see `fx::display::Display::analyze`), even while the
    /// speaker leaves it out; returns its RMS and that of the output.
    pub fn analyze(&mut self, spectrum: &mut [f32], wave: &mut [f32]) -> (f32, f32) {
        if let Ok(chunk) = self.display_rx.read_chunk(self.display_rx.slots() & !1) {
            self.mic_buf.clear();
            self.out_buf.clear();
            let mut pairs = chunk.into_iter();
            while let (Some(m), Some(o)) = (pairs.next(), pairs.next()) {
                self.mic_buf.push(m);
                self.out_buf.push(o);
            }
            self.mic_display.push(&self.mic_buf);
            self.out_display.push(&self.out_buf);
        }
        (self.mic_display.analyze(spectrum, wave), self.out_display.rms())
    }

    /// A stream failed (device gone, routing changed): stop and start again.
    pub fn failed(&self) -> bool {
        self.audio.stats.failed.load(Ordering::Relaxed)
    }
}
