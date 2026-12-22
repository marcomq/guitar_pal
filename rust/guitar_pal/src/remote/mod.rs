//! Optional device connection, owned by the UI independently of the audio engine.
mod pairing;
mod protocol;
mod session;
mod sync;
mod transfer;
mod transport;

use crate::{Guitar, LoopAction, LoopStatus, daw, looper::Desk};
use anyhow::{Result, anyhow, ensure};
use fx::looper::{LoopCommand, SLOTS};
use pairing::{Invitation, nonce};
pub use pairing::{qr, scan};
use serde::{Deserialize, Serialize};
use session::{connect, host};
use std::{
    collections::VecDeque,
    net::Ipv4Addr,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{runtime::Runtime, sync::mpsc, task::JoinHandle};
use transfer::{Header, Incoming, PartVersion, Received};

#[derive(Serialize, Deserialize)]
enum Operation {
    Hello,
    Status,
    Daw(daw::Command),
    Begin(Header),
    Data(usize),
    Commit,
    Play(usize),
    PlayPhonePart(usize),
    RenamePhonePart { slot: usize, name: String },
    DeletePhonePart(usize),
    Stop,
    SyncExport(usize),
    SyncRead(usize),
    SyncStart,
    SyncPart(Header),
    SyncData(usize),
    SyncEndPart,
    SyncSave,
    SyncCancel,
}

impl Operation {
    fn introduced(&self) -> protocol::Version {
        match self {
            Self::Hello
            | Self::Status
            | Self::Daw(
                daw::Command::Play
                | daw::Command::Stop
                | daw::Command::Metronome(_)
                | daw::Command::Tempo(_)
                | daw::Command::Take { .. },
            )
            | Self::Begin(_)
            | Self::Data(_)
            | Self::Commit
            | Self::Play(_)
            | Self::PlayPhonePart(_)
            | Self::RenamePhonePart { .. }
            | Self::DeletePhonePart(_)
            | Self::Stop => protocol::V1_0,
            Self::SyncExport(_)
            | Self::SyncRead(_)
            | Self::SyncStart
            | Self::SyncPart(_)
            | Self::SyncData(_)
            | Self::SyncEndPart
            | Self::SyncSave
            | Self::SyncCancel => protocol::V1_0,
        }
    }
}

#[derive(Default, Serialize, Deserialize, Clone)]
struct Snapshot {
    #[serde(default)]
    session_sync: bool,
    #[serde(default)]
    delete_phone_part: bool,
    #[serde(default)]
    audio_ready: bool,
    daw: Option<daw::Status>,
    error: String,
    grid: Option<(f32, u32, f32)>,
    playing: Option<usize>,
    slots: [u32; SLOTS],
}

#[derive(Default, Serialize)]
struct View {
    connection: String,
    invitation: String,
    message: String,
    connected: bool,
    shared: bool,
    host: bool,
    live: bool,
    status: Snapshot,
}

#[derive(Default)]
struct Shared {
    songs_dir: PathBuf,
    exchange: Mutex<sync::Exchange>,
    desk: Mutex<Weak<Mutex<Desk>>>,
    view: Mutex<View>,
    incoming: Mutex<Option<Incoming>>,
    received: Mutex<(u64, [Option<Received>; SLOTS])>,
    uploaded: Mutex<(Option<String>, [Option<PartVersion>; SLOTS])>,
    /// Parts deleted here whose copies the Mac has not confirmed to be gone: asked again after a reconnect.
    deletes: Mutex<[bool; SLOTS]>,
    recent: Mutex<VecDeque<String>>,
    ableton: Mutex<Option<daw::Ableton>>,
}

impl Shared {
    fn clear_received(&self) {
        let mut received = self.received.lock().unwrap();
        received.0 += 1;
        received.1 = Default::default();
    }

    fn desk(&self) -> Result<Arc<Mutex<Desk>>> {
        self.desk.lock().unwrap().upgrade().ok_or_else(|| anyhow!("Start the looper first"))
    }
    fn message(&self, text: impl ToString) {
        self.view.lock().unwrap().message = text.to_string();
    }
    fn snapshot(&self) -> Snapshot {
        let mut status = self.view.lock().unwrap().status.clone();
        status.session_sync = true;
        status.delete_phone_part = true;
        status.audio_ready = false;
        if let Ok(d) = self.desk()
            && let Some((_, s)) = d.lock().unwrap().attached()
        {
            let st = s.snapshot();
            status.audio_ready = st.recording.is_none();
            status.playing = st.playing;
            status.slots = st.slot_bars;
            status.grid = (st.running || st.slot_bars.iter().any(|&bars| bars > 0)).then_some((
                st.bpm,
                st.beats_per_bar,
                if st.running { st.beat as f32 + st.beat_phase } else { -1. },
            ));
        }
        status
    }
    fn poll_live(&self) {
        let mut live = self.ableton.lock().unwrap();
        let Some(live) = live.as_mut() else { return };
        let result = live.status();
        let mut v = self.view.lock().unwrap();
        v.status.error = result.as_ref().err().map(|e| format!("AbletonOSC: {e}")).unwrap_or_default();
        v.status.daw = result.ok();
    }
    fn handle(&self, id: String, op: Operation, bytes: &[u8], peer_epoch: Option<u64>) -> Result<Vec<u8>> {
        if matches!(op, Operation::Hello) {
            return Ok(serde_json::to_vec(&protocol::VERSION)?);
        }
        if matches!(op, Operation::Status) {
            return Ok(serde_json::to_vec(&self.snapshot())?);
        }
        {
            let mut ids = self.recent.lock().unwrap();
            ensure!(id.len() == 32 && !ids.contains(&id), "Duplicate or invalid command");
            if ids.len() == 256 {
                ids.pop_front();
            }
            ids.push_back(id);
        }
        match op {
            Operation::Hello | Operation::Status => unreachable!(),
            Operation::SyncExport(_)
            | Operation::SyncRead(_)
            | Operation::SyncStart
            | Operation::SyncPart(_)
            | Operation::SyncData(_)
            | Operation::SyncEndPart
            | Operation::SyncSave
            | Operation::SyncCancel => return self.exchange.lock().unwrap().handle(self, op, bytes),
            Operation::Daw(c) => {
                self.ableton
                    .lock()
                    .unwrap()
                    .as_mut()
                    .ok_or_else(|| anyhow!("Enable Ableton on the Mac"))?
                    .command(c)?;
            }
            Operation::Begin(h) => *self.incoming.lock().unwrap() = Some(Incoming::new(h)?),
            Operation::Data(offset) => {
                self.incoming.lock().unwrap().as_mut().ok_or_else(|| anyhow!("No transfer"))?.append(offset, bytes)?
            }
            Operation::Commit => return self.commit(peer_epoch),
            Operation::DeletePhonePart(slot) => {
                return Ok(serde_json::to_vec(&self.delete_phone_part(slot, peer_epoch)?)?);
            }
            Operation::Play(slot) => self.play_slot(slot)?,
            Operation::PlayPhonePart(slot) => {
                return Ok(serde_json::to_vec(&self.play_phone_part(slot, peer_epoch)?)?);
            }
            Operation::RenamePhonePart { slot, name } => self.rename_phone_part(slot, &name, peer_epoch)?,
            Operation::Stop => {
                // A late Commit must not start playback again after a stop.
                self.incoming.lock().unwrap().take();
                self.desk()?.lock().unwrap().act(LoopAction::Stop, None).map_err(anyhow::Error::msg)?;
            }
        }
        Ok(vec![])
    }
    /// The whole part is here: hands it to the looper; the reply is the slot it went to.
    fn commit(&self, peer_epoch: Option<u64>) -> Result<Vec<u8>> {
        let incoming = self.incoming.lock().unwrap().take().ok_or_else(|| anyhow!("No transfer"))?;
        let previous = {
            let received = self.received.lock().unwrap();
            ensure!(peer_epoch == Some(received.0), "Pairing changed during transfer");
            received.1[incoming.source()].clone()
        };
        let part = incoming.finish(&*self.desk()?, previous.as_ref())?;
        let (source, destination) = (part.source, part.destination);
        let mut received = self.received.lock().unwrap();
        ensure!(peer_epoch == Some(received.0), "Pairing changed during transfer");
        received.1[source] = Some(part);
        Ok(serde_json::to_vec(&destination)?)
    }
    fn play_slot(&self, slot: usize) -> Result<()> {
        let desk = self.desk()?;
        let mut desk = desk.lock().unwrap();
        ensure!(slot < SLOTS, "Invalid slot");
        let (_, state) = desk.attached().ok_or_else(|| anyhow!("Start the Mac looper first"))?;
        ensure!(state.snapshot().slot_bars[slot] > 0, "Mac slot {} is empty", slot + 1);
        let name = desk.slots().names()[slot].clone();
        desk.act(LoopAction::Play, Some(&name)).map_err(anyhow::Error::msg)?;
        Ok(())
    }
    /// Clears the copy of the phone's part; the slot it stays in when it was changed here since.
    fn delete_phone_part(&self, slot: usize, peer_epoch: Option<u64>) -> Result<Option<usize>> {
        let desk = self.desk()?;
        let mut desk = desk.lock().unwrap();
        let mut received = self.received.lock().unwrap();
        ensure!(slot < SLOTS, "Invalid phone slot");
        ensure!(peer_epoch == Some(received.0), "Pairing changed");
        let Some(part) = &received.1[slot] else { return Ok(None) };
        let destination = part.destination;
        let mut kept = None;
        if part.matches(&desk) {
            desk.command(LoopCommand::ClearReceived { slot: destination, revision: part.revision() })
                .map_err(anyhow::Error::msg)?;
        } else if desk.attached().is_some_and(|(_, state)| state.snapshot().slot_bars[destination] > 0) {
            kept = Some(destination);
        }
        received.1[slot] = None;
        Ok(kept)
    }
    /// `false` when the phone's part is no longer in the looper as it was sent.
    fn play_phone_part(&self, slot: usize, peer_epoch: Option<u64>) -> Result<bool> {
        self.with_phone_part(slot, peer_epoch, |desk, part, _| {
            desk.act(LoopAction::Play, Some(&part.name)).map_err(anyhow::Error::msg)?;
            Ok(())
        })
    }
    fn rename_phone_part(&self, slot: usize, name: &str, peer_epoch: Option<u64>) -> Result<()> {
        self.with_phone_part(slot, peer_epoch, |desk, part, bars| {
            ensure!(name.len() <= 256, "Part name is too long");
            part.name = desk.name_part(part.destination, name, bars).map_err(anyhow::Error::msg)?;
            Ok(())
        })?;
        Ok(())
    }
    /// Runs `f` on the part the phone sent from its `slot`; `false` when it is gone or changed since.
    fn with_phone_part(
        &self,
        slot: usize,
        peer_epoch: Option<u64>,
        f: impl FnOnce(&mut Desk, &mut Received, &[u32; SLOTS]) -> Result<()>,
    ) -> Result<bool> {
        let desk = self.desk()?;
        let mut desk = desk.lock().unwrap();
        let mut received = self.received.lock().unwrap();
        ensure!(slot < SLOTS, "Invalid phone slot");
        ensure!(peer_epoch == Some(received.0), "Pairing changed");
        let bars = desk.attached().ok_or_else(|| anyhow!("Audio stopped"))?.1.snapshot().slot_bars;
        let part = received.1[slot].as_mut().filter(|part| bars[part.destination] > 0 && part.matches(&desk));
        let Some(part) = part else { return Ok(false) };
        f(&mut desk, part, &bars)?;
        Ok(true)
    }
    fn align(&self, status: &Snapshot, rtt: Duration) {
        let Some((bpm, meter, beat)) = status.grid else {
            if let Ok(d) = self.desk() {
                d.lock().unwrap().remote_grid = None;
            }
            return;
        };
        if rtt.as_millis() > 150 || !(30.0..=300.).contains(&bpm) || !(1..=16).contains(&meter) {
            return;
        }
        let Ok(d) = self.desk() else { return };
        let mut d = d.lock().unwrap();
        let Some((rate, s)) = d.attached() else { return };
        let st = s.snapshot();
        let bar = fx::clock::BarClock::new(rate, bpm, meter).samples_per_bar();
        let elapsed = (beat.is_finite() && beat >= 0.)
            .then(|| ((beat * 60. / bpm + rtt.as_secs_f32() / 2.) * rate).round() as u64 % bar);
        d.remote_grid = Some((bpm, meter, elapsed.map(|frames| st.frame + (bar - frames) % bar)));
        if let Some(elapsed) = elapsed
            && st.bpm == bpm
            && st.beats_per_bar == meter
            && st.running
            && st.recording.is_none()
        {
            let downbeat = st.frame.saturating_sub(elapsed);
            let _ = d.command(LoopCommand::Align { downbeat });
        }
    }
}

enum Action {
    SyncSession,
    Send(usize),
    PlayPhonePart(usize),
    Rename { slot: usize, name: String },
    Delete(usize),
    Command(Operation),
}

enum Session {
    Host(Option<Ipv4Addr>),
    Client(Option<Invitation>),
}

pub struct Remote {
    dir: PathBuf,
    state: Arc<Shared>,
    runtime: Runtime,
    network: Option<JoinHandle<()>>,
    sender: Option<mpsc::Sender<Action>>,
    daw_commands: mpsc::Sender<(String, Operation)>,
}

impl Remote {
    pub fn new(dir: PathBuf) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
        let songs_dir = dir.with_file_name("songs");
        let state = Arc::new(Shared { songs_dir, ..Shared::default() });
        let s = state.clone();
        runtime.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(750)).await;
                if s.view.lock().unwrap().live {
                    let s = s.clone();
                    let _ = tokio::task::spawn_blocking(move || s.poll_live()).await;
                }
            }
        });
        let (daw_commands, mut commands) = mpsc::channel(16);
        let s = state.clone();
        runtime.spawn(async move {
            while let Some((id, op)) = commands.recv().await {
                let s = s.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(e) = s.handle(id, op, &[], None) {
                        s.message(e);
                    }
                })
                .await;
            }
        });
        let mut r = Self { dir, state, runtime, network: None, sender: None, daw_commands };
        if r.dir.join("phone.json").exists() && r.dir.join("sharing").exists() {
            r.start(Session::Host(None));
        } else if r.dir.join("mac.json").exists() && r.dir.join("connecting").exists() {
            r.start(Session::Client(None));
        }
        Ok(r)
    }
    pub fn attach(&self, g: &Guitar) {
        *self.state.desk.lock().unwrap() = Arc::downgrade(&g.desk);
        let muted = self.muted();
        let mut desk = g.desk.lock().unwrap();
        desk.remote_output = muted;
        if !muted {
            desk.remote_grid = None;
        }
        g.params().remote_output.set(if muted { 1.0 } else { 0.0 });
    }
    pub fn status(&self) -> String {
        serde_json::to_string(&*self.state.view.lock().unwrap()).unwrap_or_default()
    }
    pub fn muted(&self) -> bool {
        self.sender.is_some() && self.state.view.lock().unwrap().shared
    }
    fn stop(&mut self) {
        if let Some(task) = self.network.take() {
            task.abort();
        }
        self.sender = None;
        self.state.incoming.lock().unwrap().take();
        self.state.exchange.lock().unwrap().reset();
        let mut v = self.state.view.lock().unwrap();
        let live = v.live;
        *v = View { live, ..Default::default() };
    }
    fn start(&mut self, session: Session) {
        self.stop();
        let s = self.state.clone();
        let dir = self.dir.clone();
        let is_host = matches!(session, Session::Host(_));
        let (tx, rx) = mpsc::channel(16);
        if !is_host {
            self.sender = Some(tx);
        }
        {
            let mut v = s.view.lock().unwrap();
            v.connection = if is_host { "Pairing / starting host" } else { "Connecting" }.into();
            v.host = is_host;
        }
        self.network = Some(self.runtime.spawn(async move {
            let result = match session {
                Session::Host(address) => host(s.clone(), &dir, address).await,
                Session::Client(invite) => connect(&s, &dir, invite, rx).await,
            };
            if let Err(e) = result {
                let mut v = s.view.lock().unwrap();
                v.connection = format!("{e:#}");
                v.invitation.clear();
                v.host = false;
            }
        }));
    }
    fn send(&self, action: Action) -> Result<()> {
        ensure!(self.state.view.lock().unwrap().connected, "Mac offline. Loop kept locally");
        self.sender.as_ref().ok_or_else(|| anyhow!("No Mac"))?.try_send(action).map_err(|_| anyhow!("Connection busy"))
    }
    pub fn event(&self, event: &LoopStatus) {
        match *event {
            LoopStatus::Deleted { slot } if self.muted() => self.state.deletes.lock().unwrap()[slot] = true,
            // The slot is in use again: what is sent from it next replaces the old copy.
            LoopStatus::Recorded { slot, .. }
            | LoopStatus::Took { slot, .. }
            | LoopStatus::Loaded { slot, .. }
            | LoopStatus::Restored { slot, .. } => self.state.deletes.lock().unwrap()[slot] = false,
            _ => {}
        }
        if !self.muted() {
            return;
        }
        let action = match *event {
            LoopStatus::Recorded { slot, .. } | LoopStatus::Took { slot, .. } => Action::Send(slot),
            LoopStatus::Deleted { slot } => Action::Delete(slot),
            LoopStatus::Stopped => Action::Command(Operation::Stop),
            LoopStatus::Queued { slot } | LoopStatus::Playing { slot } => Action::PlayPhonePart(slot),
            _ => return,
        };
        if let Err(e) = self.send(action) {
            self.state.message(e);
        }
    }

    pub fn rename_part(&self, slot: usize, name: String) {
        if self.muted()
            && let Err(e) = self.send(Action::Rename { slot, name })
        {
            self.state.message(e);
        }
    }
    pub fn action(&mut self, name: &str, arg: &str, n: i32) -> Result<()> {
        // A failed pairing drops the receiver. Keep the error visible but release local controls.
        if self.sender.as_ref().is_some_and(mpsc::Sender::is_closed) {
            self.sender = None;
        }
        self.state.message("");
        match name {
            "host" | "pair" => {
                ensure!(cfg!(target_os = "macos"), "Host on macOS");
                let address = if name == "pair" {
                    Some(arg.parse().map_err(|_| anyhow!("Enter the Mac Wi-Fi IPv4 address"))?)
                } else {
                    ensure!(self.dir.join("phone.json").exists(), "Pair a phone first");
                    None
                };
                self.start(Session::Host(address));
            }
            "connect" => {
                let invite = if arg.is_empty() {
                    ensure!(self.dir.join("mac.json").exists(), "Scan or paste a Mac invitation first");
                    None
                } else {
                    Some(Invitation::parse(arg)?)
                };
                self.start(Session::Client(invite));
            }
            "disconnect" | "forget" => {
                self.stop();
                if name == "forget" {
                    self.state.clear_received();
                    *self.state.uploaded.lock().unwrap() = Default::default();
                    *self.state.deletes.lock().unwrap() = Default::default();
                }
                for file in ["sharing", "connecting", "phone.json", "mac.json", "identity.key"] {
                    let p = self.dir.join(file);
                    if p.exists() && (name == "forget" || matches!(file, "sharing" | "connecting")) {
                        std::fs::remove_file(p)?;
                    }
                }
            }
            "share" => {
                let mut v = self.state.view.lock().unwrap();
                ensure!(n == 0 || v.connected, "Connect to a Mac first");
                v.shared = n != 0;
            }
            "send" => self.send(Action::Send(n as usize))?,
            "sync_session" => self.send(Action::SyncSession)?,
            "loop_play" => self.send(Action::Command(Operation::Play(n as usize)))?,
            "loop_stop" => self.send(Action::Command(Operation::Stop))?,
            "live" => {
                ensure!(self.sender.is_none(), "Enable Ableton on the host");
                let live = if n != 0 { Some(daw::Ableton::open()?) } else { None };
                *self.state.ableton.try_lock().map_err(|_| anyhow!("Live busy"))? = live;
                let mut v = self.state.view.lock().unwrap();
                v.live = n != 0;
                v.status = Snapshot::default();
            }
            _ => {
                let cmd = match name {
                    "play" => daw::Command::Play,
                    "stop" => daw::Command::Stop,
                    "tempo" => daw::Command::Tempo(n as f32),
                    "click" => daw::Command::Metronome(n != 0),
                    "take" => daw::Command::Take { song: arg.into(), track: n },
                    _ => anyhow::bail!("Unknown command"),
                };
                let op = Operation::Daw(cmd);
                if self.sender.is_some() {
                    self.send(Action::Command(op))?;
                } else {
                    self.daw_commands.try_send((nonce()?, op)).map_err(|_| anyhow!("DAW command queue busy"))?;
                }
            }
        }
        Ok(())
    }
}

#[test]
fn failed_pairing_releases_local_daw_controls() -> Result<()> {
    let dir = std::env::temp_dir().join(nonce()?);
    std::fs::create_dir(&dir)?;
    std::fs::write(dir.join("mac.json"), b"invalid pairing")?;
    let mut remote = Remote::new(dir.clone())?;
    remote.action("connect", "", 0)?;
    remote.runtime.block_on(remote.network.take().unwrap())?;
    std::fs::remove_dir_all(dir)?;
    remote.action("live", "", 0)
}
