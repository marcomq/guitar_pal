//! How the parts talk, apart from the sound itself. `[name]` is an in-process mq-bridge topic, `route` a
//! handler on its own thread.
//!
//! ```text
//!   Guitar::set ──► [fx.control] ──► route fx_control ──► fx::Params (atomics) ──► audio callback
//!                     Command                                                       mic → Chain → out
//!                                                                                        │ tap (ring)
//!   Guitar::status ◄── [fx.status] ◄── guard thread: howl::Detector → Suppressor ◄───────┤
//!                        Status          notches and duck also go into fx::Params        │ dry tap (ring)
//!                                                                                        │
//!   Guitar::music  ◄── [music.events] ◄── route music ◄── [audio.mic] ◄── listen thread ◄─┤
//!                        Music            middleware       16 kHz chunks    resample      │
//!                                         `music`          (float32 PCM)                  │
//!                                                                                        │
//!   Command::Loop ──► route fx_control ──► looper::Desk ──► ring ──► fx::looper::Looper ──┘ after Chain
//!   Guitar::loop_events ◄── [loop.status] ◄── looper::Reporter ◄── ring ◄── LoopEvent
//!                             LoopStatus
//! ```
//!
//! The `music` middleware (`crate::music`) turns the audio into notes, chords and beats; a looper or a model can
//! listen to `[music.events]`, or to `[audio.mic]` itself. The sound path stays as it is.

use std::sync::{Arc, Mutex};

use fx::Params;
use mq_bridge::blocking_handler::{HandlerContext, ThreadedHandler};
use mq_bridge::get_or_create_channel;
use mq_bridge::models::{Endpoint, MemoryConfig, Middleware};
use mq_bridge::{CanonicalMessage, DeployedTopology, Handled, HandlerError, Publisher, Route, Topology};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::runtime::Runtime;

use crate::looper::{Desk, LoopAction, LoopStatus};
use crate::music::{self, Music};
use crate::take::{Job, TakeSettings};
use crate::{Error, Result};

pub(crate) const CAPACITY: usize = 256;
pub const CONTROL: &str = "fx.control";
pub const STATUS: &str = "fx.status";
/// The dry microphone at 16 kHz, in chunks of 64 ms (`music::pcm_message`).
pub const AUDIO: &str = "audio.mic";
pub const MUSIC: &str = "music.events";
pub const LOOP: &str = "loop.status";
pub const VOICE: &str = "voice.status";
const ROUTE_CONTROL: &str = "fx_control";
const ROUTE_MUSIC: &str = "music";

/// What travels on `[voice.status]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VoiceStatus {
    /// The models are coming; `Guitar::voice_progress` tells how far.
    Downloading,
    Ready,
    /// `understood` is false when the words held no command.
    Heard {
        text: String,
        understood: bool,
    },
    Failed {
        message: String,
    },
}

impl VoiceStatus {
    pub(crate) fn to_message(&self) -> CanonicalMessage {
        CanonicalMessage::from(serde_json::to_string(self).unwrap_or_default())
    }
}

/// What travels on `[fx.control]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Command {
    /// A knob from `fx::params::KNOBS`.
    Set {
        knob: String,
        value: f32,
    },
    /// A looper slot by name (`looper::Slots`); `Stop` and `Reset` need none.
    Loop {
        action: LoopAction,
        #[serde(default)]
        slot: Option<String>,
        /// How long ago it was said: the looper then cuts on the bar line nearest to that moment.
        #[serde(default)]
        late_ms: u32,
    },
    /// Only while no slot holds a loop and the looper is stopped.
    LoopTempo {
        bpm: f32,
        beats_per_bar: u32,
    },
    Metronome {
        on: bool,
    },
    /// A queued slot takes over once the playing loop is through, instead of on the next bar line.
    LoopSwitch {
        at_loop_end: bool,
    },
    /// The volume of the part in `slot`: 1 as recorded, up to `fx::looper::MAX_GAIN`.
    PartVolume {
        slot: usize,
        gain: f32,
    },
    /// A playing loop fades out over this long on `LoopAction::Stop`; 0 stops at once.
    StopFade {
        seconds: f32,
    },
    RenameSlot {
        slot: String,
        name: String,
    },
    /// The record button: listen, then cut the loop out of what was played (`crate::take`).
    Take,
    /// Records the part in `slot` again, as `Take` does; it keeps its name, and the old loop stays until then.
    Retake {
        slot: usize,
    },
    /// Takes back the last deleted part, retake or trim (`LoopSnapshot::undo` has its slot); again, and the newer
    /// loop returns.
    Undo,
    /// The other length the last take offered (`LoopStatus::Took::choices`).
    TakeLength {
        bars: u32,
    },
    TrimTake {
        slot: usize,
        start: u32,
        end: u32,
    },
    TakeSettings {
        settings: TakeSettings,
    },
    /// Names a part by slot; when another part has the name: "Verse 2", ...
    NamePart {
        slot: usize,
        name: String,
    },
    /// Plays the parts (slot, times) in turn, over and over; `endless` repeats them without the intro.
    Song {
        parts: Vec<(usize, u32)>,
        endless: bool,
    },
}

/// What travels on `[fx.status]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Status {
    /// The feedback guard is on (loudspeaker) or off (headphones).
    Guard { on: bool },
    /// A notch against feedback was set or changed.
    Notch { freq: f32, depth_db: f32 },
    /// A notch was released.
    Released { freq: f32 },
    /// The output is pulled down because feedback went on despite the notches; 0 = back to normal.
    Duck { db: f32 },
}

impl Status {
    pub fn to_message(&self) -> CanonicalMessage {
        CanonicalMessage::from(serde_json::to_string(self).unwrap_or_default())
    }
}

/// The deployed routes and the runtime they run on. Dropping it stops them.
pub struct Control {
    rt: Runtime,
    topology: Option<DeployedTopology>,
    commands: Publisher,
    status: Publisher,
    loop_status: Publisher,
    voice_status: Publisher,
}

impl Control {
    pub fn deploy(params: Arc<Params>) -> Result<Self> {
        Self::deploy_with_looper(params, None)
    }

    /// As `deploy`, and `Command::Loop` and its kin go to `desk`; without one they are refused.
    pub fn deploy_with_looper(params: Arc<Params>, desk: Option<Arc<Mutex<Desk>>>) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("guitar-control")
            .enable_all()
            .build()
            .map_err(routes_error)?;
        for topic in [CONTROL, STATUS, AUDIO, MUSIC, LOOP, VOICE] {
            get_or_create_channel(&MemoryConfig::new(topic, Some(CAPACITY))).drain_messages();
        }
        music::register();
        let listener = Middleware::Custom { name: music::NAME.into(), config: serde_json::json!({}) };
        let handler = ThreadedHandler::new(move |msg: CanonicalMessage, _: &HandlerContext| {
            apply(&params, desk.as_deref(), &msg)?;
            Ok(Handled::Ack)
        });
        let topology = Topology::new("guitar")
            .route(ROUTE_CONTROL, Route::handled_by(Endpoint::new_memory(CONTROL, CAPACITY), handler))
            .route(
                ROUTE_MUSIC,
                Route::new(
                    Endpoint::new_memory(AUDIO, CAPACITY),
                    Endpoint::new_memory(MUSIC, CAPACITY).add_middleware(listener),
                ),
            );
        let (topology, commands, status, loop_status, voice_status) = rt.block_on(async {
            let topology = topology.deploy().await.map_err(|e| routes_error(format!("{:#}", e.source)))?;
            let commands = publisher(CONTROL).await?;
            let status = publisher(STATUS).await?;
            let loop_status = publisher(LOOP).await?;
            let voice_status = publisher(VOICE).await?;
            Ok::<_, Error>((topology, commands, status, loop_status, voice_status))
        })?;
        Ok(Self { rt, topology: Some(topology), commands, status, loop_status, voice_status })
    }

    pub fn send(&self, command: &Command) -> Result<()> {
        let msg = CanonicalMessage::from(serde_json::to_string(command).map_err(routes_error)?);
        self.commands.blocking_send(msg).map(|_| ()).map_err(routes_error)
    }

    /// A way into `[fx.status]`, for threads outside the runtime.
    pub fn status_publisher(&self) -> Publisher {
        self.status.clone()
    }

    /// Everything published on `[fx.status]` since the last call.
    pub fn drain_status(&self) -> Vec<Status> {
        drain(STATUS)
    }

    /// A way into `[loop.status]`, for the looper's reporter.
    pub fn loop_publisher(&self) -> Publisher {
        self.loop_status.clone()
    }

    /// A way into `[fx.control]`, for threads outside the runtime.
    pub fn command_publisher(&self) -> Publisher {
        self.commands.clone()
    }

    pub fn voice_publisher(&self) -> Publisher {
        self.voice_status.clone()
    }

    /// Everything published on `[voice.status]` since the last call.
    pub fn drain_voice(&self) -> Vec<VoiceStatus> {
        drain(VOICE)
    }

    /// Everything published on `[loop.status]` since the last call.
    pub fn drain_loop(&self) -> Vec<LoopStatus> {
        drain(LOOP)
    }

    /// Everything published on `[music.events]` since the last call.
    pub fn drain_music(&self) -> Vec<Music> {
        drain(MUSIC)
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if let Some(topology) = self.topology.take() {
            self.rt.block_on(topology.stop());
        }
    }
}

async fn publisher(topic: &str) -> Result<Publisher> {
    Publisher::new(Endpoint::new_memory(topic, CAPACITY)).await.map_err(routes_error)
}

/// Everything published on `topic` since the last call; what doesn't parse is left out.
fn drain<T: DeserializeOwned>(topic: &str) -> Vec<T> {
    get_or_create_channel(&MemoryConfig::new(topic, Some(CAPACITY)))
        .drain_messages()
        .iter()
        .filter_map(|m| serde_json::from_slice(&m.payload).ok())
        .collect()
}

fn apply(params: &Params, desk: Option<&Mutex<Desk>>, msg: &CanonicalMessage) -> std::result::Result<(), HandlerError> {
    let command: Command = serde_json::from_slice(&msg.payload).map_err(non_retryable)?;
    if let Command::Set { knob, value } = command {
        if !params.set(&knob, value) {
            return Err(non_retryable(format!("unknown knob or bad value: {knob} = {value}")));
        }
        return Ok(());
    }
    let desk = desk.ok_or_else(|| non_retryable("no looper"))?;
    let mut desk = desk.lock().unwrap_or_else(|e| e.into_inner());
    match command {
        Command::Set { .. } => Ok(()),
        Command::Loop { action, slot, late_ms } => desk.act_late(action, slot.as_deref(), late_ms),
        Command::LoopTempo { bpm, beats_per_bar } => desk.tempo(bpm, beats_per_bar),
        Command::Metronome { on } => desk.metronome(on),
        Command::LoopSwitch { at_loop_end } => {
            desk.set_switch_at_loop_end(at_loop_end);
            Ok(())
        }
        Command::PartVolume { slot, gain } => desk.volume(slot, gain),
        Command::StopFade { seconds } => {
            desk.set_stop_fade(seconds);
            Ok(())
        }
        Command::RenameSlot { slot, name } => desk.rename(&slot, &name),
        Command::Take => desk.job(Job::Tap),
        Command::Retake { slot } => desk.job(Job::Retake(slot)),
        Command::Undo => desk.undo(),
        Command::TakeLength { bars } => desk.job(Job::Choose(bars)),
        Command::TrimTake { slot, start, end } => desk.job(Job::Trim { slot, start, end }),
        Command::TakeSettings { settings } => desk.job(Job::Settings(settings)),
        Command::NamePart { slot, name } => {
            let bars = desk.attached().map(|(_, s)| s.snapshot().slot_bars).unwrap_or_default();
            desk.name_part(slot, &name, &bars).map(|_| ())
        }
        Command::Song { parts, endless } => desk.song(&parts, endless),
    }
    .map_err(non_retryable)
}

fn non_retryable(e: impl std::fmt::Display) -> HandlerError {
    HandlerError::NonRetryable(mq_bridge::anyhow::anyhow!("{e}"))
}

fn routes_error(e: impl std::fmt::Display) -> Error {
    Error::Routes(e.to_string())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// The topics are the process's: one `Control` at a time.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn a_command_reaches_the_params() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let params = Arc::new(Params::default());
        let control = Control::deploy(params.clone()).unwrap();
        control.send(&Command::Set { knob: "room".into(), value: 0.9 }).unwrap();
        let start = Instant::now();
        while params.get("room") != Some(0.9) && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(params.get("room"), Some(0.9));

        control.status_publisher().blocking_send(Status::Duck { db: -9.0 }.to_message()).unwrap();
        assert_eq!(control.drain_status(), [Status::Duck { db: -9.0 }]);
    }

    #[test]
    fn a_loop_command_reaches_the_looper_queue() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let (mut desk, mut audio, _) = Desk::new();
        desk.attach(8_000.0, Arc::new(fx::looper::LoopState::default()));
        let control =
            Control::deploy_with_looper(Arc::new(Params::default()), Some(Arc::new(Mutex::new(desk)))).unwrap();
        let json = r#"{"kind":"loop","action":"select","slot":"Refrain"}"#;
        control.commands.blocking_send(CanonicalMessage::from(json)).unwrap();
        let start = Instant::now();
        let mut got = None;
        while got.is_none() && start.elapsed() < Duration::from_secs(2) {
            got = audio.next_command();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(got, Some((fx::looper::LoopCommand::Record { slot: 2, .. }, 0))));

        control.loop_publisher().blocking_send(LoopStatus::Recorded { slot: 2, bars: 4 }.to_message()).unwrap();
        assert_eq!(control.drain_loop(), [LoopStatus::Recorded { slot: 2, bars: 4 }]);
    }

    #[test]
    fn audio_on_the_topic_becomes_notes() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let control = Control::deploy(Arc::new(Params::default())).unwrap();
        let audio = get_or_create_channel(&MemoryConfig::new(AUDIO, Some(CAPACITY)));
        let rate = fx::listen::RATE;
        let a4: Vec<f32> =
            (0..rate as usize).map(|i| 0.3 * (std::f32::consts::TAU * 440.0 * i as f32 / rate).sin()).collect();
        for chunk in a4.chunks(1024) {
            audio.sender.try_send(vec![music::pcm_message(chunk)]).unwrap();
        }
        let start = Instant::now();
        let mut heard = Vec::new();
        while !heard.iter().any(|m| matches!(m, Music::Note { midi: 69, .. }))
            && start.elapsed() < Duration::from_secs(2)
        {
            heard.extend(control.drain_music());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(heard.iter().any(|m| matches!(m, Music::Note { midi: 69, name, .. } if name == "A4")), "{heard:?}");
    }
}
