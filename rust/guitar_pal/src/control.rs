//! How the parts talk, apart from the sound itself. `[name]` is an in-process mq-bridge topic, `route` a
//! handler on its own thread.
//!
//! ```text
//!   Guitar::set ──► [fx.control] ──► route fx_control ──► fx::Params (atomics) ──► audio callback
//!                     Command                                                       mic → Chain → out
//!                                                                                        │ tap (ring)
//!   Guitar::status ◄── [fx.status] ◄── guard thread: howl::Detector → Suppressor ◄───────┘
//!                        Status          notches and duck also go into fx::Params
//! ```
//!
//! Later, pitch and beat detection will publish their events beside the guard's, and a looper will listen to
//! them; the sound path stays as it is.

use std::sync::Arc;

use fx::Params;
use mq_bridge::blocking_handler::{HandlerContext, ThreadedHandler};
use mq_bridge::get_or_create_channel;
use mq_bridge::models::{Endpoint, MemoryConfig};
use mq_bridge::{CanonicalMessage, DeployedTopology, Handled, HandlerError, Publisher, Route, Topology};
use serde::{Deserialize, Serialize};
use tokio::runtime::Runtime;

use crate::{Error, Result};

const CAPACITY: usize = 256;
pub const CONTROL: &str = "fx.control";
pub const STATUS: &str = "fx.status";
const ROUTE_CONTROL: &str = "fx_control";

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
        for topic in [CONTROL, STATUS] {
            get_or_create_channel(&MemoryConfig::new(topic, Some(CAPACITY))).drain_messages();
        }
        let handler = ThreadedHandler::new(move |msg: CanonicalMessage, _: &HandlerContext| {
            apply(&params, &msg)?;
            Ok(Handled::Ack)
        });
        let topology = Topology::new("guitar")
            .route(ROUTE_CONTROL, Route::handled_by(Endpoint::new_memory(CONTROL, CAPACITY), handler));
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

    #[test]
    fn a_command_reaches_the_params() {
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
}
