//! A single paired peer. Reconnect for status only, never replay a stale command.
use super::{
    Action, Operation, Shared, Snapshot,
    pairing::{Invitation, Keys, nonce, save},
    protocol::VERSION,
    transfer::{self, CHUNK, PartVersion},
    transport::{self, Client, PeerRejected},
};
use anyhow::Result;
use fx::looper::SLOTS;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

async fn upload(
    s: &Shared,
    client: &Client,
    slot: usize,
    generation: u64,
    stopped: &AtomicU64,
) -> Result<Option<PartVersion>> {
    let desk = s.desk()?;
    let (header, data, version) = tokio::task::spawn_blocking(move || transfer::export(&desk, slot)).await??;
    if generation != stopped.load(Relaxed) {
        return Ok(None);
    }
    client.call(Operation::Begin(header), &[]).await?;
    for (i, chunk) in data.chunks(CHUNK).enumerate() {
        if generation != stopped.load(Relaxed) {
            return Ok(None);
        }
        client.call(Operation::Data(i * CHUNK), chunk).await?;
    }
    if generation == stopped.load(Relaxed) {
        let reply = client.call(Operation::Commit, &[]).await?;
        let destination = serde_json::from_slice::<usize>(&reply).unwrap_or(slot);
        s.message(format!("Phone part {} received in Mac slot {}", slot + 1, destination + 1));
        return Ok(Some(version));
    }
    Ok(None)
}

fn uploaded_part(s: &Shared, peer: &str, slot: usize) -> bool {
    let Ok(desk) = s.desk() else { return false };
    let desk = desk.lock().unwrap();
    let uploaded = s.uploaded.lock().unwrap();
    uploaded.0.as_deref() == Some(peer)
        && uploaded.1.get(slot).and_then(Option::as_ref).is_some_and(|version| version.matches(&desk, slot))
}

async fn session(s: &Shared, client: &Client, rx: &mut mpsc::Receiver<Action>, peer: &str) -> Result<()> {
    let (tx, mut uploads) = mpsc::channel(SLOTS);
    let stopped = AtomicU64::new(0);
    // Keep measuring the Mac grid while other requests upload a long loop.
    let poll = async {
        let mut tick = tokio::time::interval(Duration::from_millis(350));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut sync_pending = true;
        loop {
            tick.tick().await;
            let start = Instant::now();
            let status: Snapshot = serde_json::from_slice(&client.call(Operation::Status, &[]).await?)?;
            if s.view.lock().unwrap().shared {
                s.align(&status, start.elapsed());
            }
            if sync_pending
                && status.session_sync
                && status.audio_ready
                && s.snapshot().audio_ready
                && tx.try_send((Action::SyncSession, stopped.load(Relaxed))).is_ok()
            {
                sync_pending = false;
            }
            let mut v = s.view.lock().unwrap();
            v.status = status;
            v.connected = true;
            v.connection = "Connected to Mac".into();
        }
    };
    // Keep a single ordered upload. Commands share the REQ socket between blocks.
    let actions = async {
        while let Some(action) = rx.recv().await {
            match action {
                Action::SyncSession
                | Action::Send(_)
                | Action::PlayPhonePart(_)
                | Action::Rename { .. }
                | Action::Delete(_) => {
                    if tx.try_send((action, stopped.load(Relaxed))).is_err() {
                        s.message("Transfer queue full. Loop kept locally");
                    }
                }
                Action::Command(op) => {
                    if matches!(op, Operation::Stop) {
                        stopped.fetch_add(1, Relaxed);
                    }
                    if let Err(e) = client.call(op, &[]).await {
                        s.message(e);
                    }
                }
            }
        }
    };
    let transfers = async {
        while let Some((action, generation)) = uploads.recv().await {
            let result = match action {
                Action::SyncSession => {
                    if s.view.lock().unwrap().status.session_sync {
                        s.message("Syncing current sessions…");
                        let slots = s.view.lock().unwrap().status.slots;
                        match super::sync::exchange(s, client, slots).await {
                            Ok(()) => {
                                s.message("Session copies are available under Songs");
                                Ok(())
                            }
                            Err(error) => {
                                let _ = client.call(Operation::SyncCancel, &[]).await;
                                Err(error.context("Session sync incomplete"))
                            }
                        }
                    } else {
                        Err(anyhow::anyhow!("Update Guitar Pal on the Mac to enable session sync"))
                    }
                }
                Action::Send(slot) | Action::PlayPhonePart(slot) if generation == stopped.load(Relaxed) => {
                    async {
                        if matches!(action, Action::PlayPhonePart(_)) && uploaded_part(s, peer, slot) {
                            let reply = client.call(Operation::PlayPhonePart(slot), &[]).await?;
                            if reply.is_empty() {
                                anyhow::bail!("Restart the Mac with the updated Guitar Pal to play this phone part");
                            }
                            if serde_json::from_slice::<bool>(&reply)? {
                                return Ok(());
                            }
                        }
                        if let Some(version) = upload(s, client, slot, generation, &stopped).await? {
                            let mut uploaded = s.uploaded.lock().unwrap();
                            if uploaded.0.as_deref() == Some(peer) {
                                uploaded.1[slot] = Some(version);
                            }
                        }
                        Ok(())
                    }
                    .await
                }
                Action::Rename { slot, name } if uploaded_part(s, peer, slot) => {
                    client.call(Operation::RenamePhonePart { slot, name }, &[]).await.map(|_| ())
                }
                Action::Delete(slot) => {
                    async {
                        anyhow::ensure!(
                            s.view.lock().unwrap().status.delete_phone_part,
                            "Update Guitar Pal on the Mac to sync deleted parts"
                        );
                        client.call(Operation::DeletePhonePart(slot), &[]).await?;
                        let mut uploaded = s.uploaded.lock().unwrap();
                        if uploaded.0.as_deref() == Some(peer) {
                            uploaded.1[slot] = None;
                        }
                        Ok(())
                    }
                    .await
                }
                _ => continue,
            };
            if let Err(e) = result {
                s.message(e);
            }
        }
    };
    tokio::select! {
        result = poll => result,
        _ = actions => Ok(()),
        _ = transfers => Ok(()),
    }
}

pub(super) async fn connect(
    s: &Shared,
    dir: &Path,
    invite: Option<Invitation>,
    mut rx: mpsc::Receiver<Action>,
) -> Result<()> {
    let keys = Keys::load(dir)?;
    let path = dir.join("mac.json");
    let invite = if let Some(mut i) = invite {
        Client::pair(&keys, &i).await?;
        i.token.clear();
        save(&path, &i)?;
        i
    } else {
        serde_json::from_slice(&std::fs::read(path)?)?
    };
    if let Some(version) = invite.version {
        version.check_peer()?;
    }
    std::fs::write(dir.join("connecting"), b"")?;
    {
        let mut uploaded = s.uploaded.lock().unwrap();
        if uploaded.0.as_ref() != Some(&invite.server_key) {
            *uploaded = (Some(invite.server_key.clone()), Default::default());
        }
    }
    loop {
        let result = match Client::connect(&keys, &invite).await {
            Ok(mut c) => match c.negotiate().await {
                Ok(()) => session(s, &c, &mut rx, &invite.server_key).await,
                Err(error) if error.is::<PeerRejected>() => {
                    return Err(error.context("Incompatible Guitar Pal on the Mac. Update both devices"));
                }
                Err(error) => Err(error),
            },
            Err(e) => Err(e),
        };
        {
            let mut v = s.view.lock().unwrap();
            v.connected = false;
            v.status = Snapshot::default();
            v.connection = format!("Reconnecting: {}", result.err().map(|e| e.to_string()).unwrap_or_default());
        }
        if let Ok(d) = s.desk() {
            d.lock().unwrap().remote_grid = None;
        }
        while rx.try_recv().is_ok() {}
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

pub(super) async fn host(s: Arc<Shared>, dir: &Path, address: Option<std::net::Ipv4Addr>) -> Result<()> {
    let keys = Keys::load(dir)?;
    let path = dir.join("phone.json");
    let peer = if let Some(address) = address {
        let invite = Invitation {
            version: Some(VERSION),
            address: std::net::SocketAddrV4::new(address, 50051),
            server_key: keys.public(),
            token: nonce()?,
        };
        s.view.lock().unwrap().invitation = serde_json::to_string(&invite)?;
        let phone = transport::enroll(&keys, invite.token).await?;
        let previous = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<String>(&bytes).ok());
        save(&path, &phone)?;
        if previous.as_ref() != Some(&phone) {
            s.clear_received();
        }
        phone
    } else {
        serde_json::from_slice(&std::fs::read(path)?)?
    };
    {
        let mut v = s.view.lock().unwrap();
        v.invitation.clear();
        v.connection = "Sharing with paired device".into();
    }
    std::fs::write(dir.join("sharing"), b"")?;
    transport::serve(s, &keys, &peer).await
}
