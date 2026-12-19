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
//!   Guitar::music  ◄── [music.events] ◄── route music ◄── [audio.mic] ◄── listen thread ◄─┘
//!                        Music            middleware       16 kHz chunks    resample
//!                                         `music`          (float32 PCM)
//! ```
//!
//! The `music` middleware (`crate::music`) turns the audio into notes, chords and beats; a looper or a model can
//! listen to `[music.events]`, or to `[audio.mic]` itself. The sound path stays as it is.

use std::sync::Arc;

use fx::Params;
use mq_bridge::blocking_handler::{HandlerContext, ThreadedHandler};
use mq_bridge::get_or_create_channel;
use mq_bridge::models::{Endpoint, MemoryConfig, Middleware};
use mq_bridge::{CanonicalMessage, DeployedTopology, Handled, HandlerError, Publisher, Route, Topology};
use serde::{Deserialize, Serialize};
use tokio::runtime::Runtime;

use crate::music::{self, Music};
use crate::{Error, Result};

pub(crate) const CAPACITY: usize = 256;
pub const CONTROL: &str = "fx.control";
pub const STATUS: &str = "fx.status";
/// The dry microphone at 16 kHz, in chunks of 64 ms (`music::pcm_message`).
pub const AUDIO: &str = "audio.mic";
pub const MUSIC: &str = "music.events";
const ROUTE_CONTROL: &str = "fx_control";
const ROUTE_MUSIC: &str = "music";

/// What travels on `[fx.control]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Command {
    /// A knob from `fx::params::KNOBS`.
    Set { knob: String, value: f32 },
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
}

impl Control {
    pub fn deploy(params: Arc<Params>) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("guitar-control")
            .enable_all()
            .build()
            .map_err(routes_error)?;
        for topic in [CONTROL, STATUS, AUDIO, MUSIC] {
            get_or_create_channel(&MemoryConfig::new(topic, Some(CAPACITY))).drain_messages();
        }
        music::register();
        let listener = Middleware::Custom { name: music::NAME.into(), config: serde_json::json!({}) };
        let handler = ThreadedHandler::new(move |msg: CanonicalMessage, _: &HandlerContext| {
            apply(&params, &msg)?;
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
        let (topology, commands, status) = rt.block_on(async {
            let topology = topology.deploy().await.map_err(|e| routes_error(format!("{:#}", e.source)))?;
            let commands = Publisher::new(Endpoint::new_memory(CONTROL, CAPACITY)).await.map_err(routes_error)?;
            let status = Publisher::new(Endpoint::new_memory(STATUS, CAPACITY)).await.map_err(routes_error)?;
            Ok::<_, Error>((topology, commands, status))
        })?;
        Ok(Self { rt, topology: Some(topology), commands, status })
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
        get_or_create_channel(&MemoryConfig::new(STATUS, Some(CAPACITY)))
            .drain_messages()
            .iter()
            .filter_map(|m| serde_json::from_slice(&m.payload).ok())
            .collect()
    }

    /// Everything published on `[music.events]` since the last call.
    pub fn drain_music(&self) -> Vec<Music> {
        get_or_create_channel(&MemoryConfig::new(MUSIC, Some(CAPACITY)))
            .drain_messages()
            .iter()
            .filter_map(|m| serde_json::from_slice(&m.payload).ok())
            .collect()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if let Some(topology) = self.topology.take() {
            self.rt.block_on(topology.stop());
        }
    }
}

fn apply(params: &Params, msg: &CanonicalMessage) -> std::result::Result<(), HandlerError> {
    let command: Command = serde_json::from_slice(&msg.payload).map_err(non_retryable)?;
    match command {
        Command::Set { knob, value } => {
            if !params.set(&knob, value) {
                return Err(non_retryable(format!("unknown knob or bad value: {knob} = {value}")));
            }
        }
    }
    Ok(())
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
