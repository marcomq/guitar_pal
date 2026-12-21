//! Copy the open looper session in both directions. Each received revision
//! is a separate song so it can have its own grid and never replaces an open take.
use super::{
    Operation, Shared,
    pairing::nonce,
    transfer::{self, Header, Incoming},
    transport::Client,
};
use crate::song::{self, SavedLoop, Song};
use anyhow::{Result, anyhow, ensure};
use fx::looper::SLOTS;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

const READ_BLOCK: usize = 32 * 1024;

#[derive(Default)]
pub(super) struct Exchange {
    outgoing: Option<Vec<u8>>,
    incoming: Option<Copy>,
}

impl Exchange {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn handle(&mut self, shared: &Shared, op: Operation, bytes: &[u8]) -> Result<Vec<u8>> {
        match op {
            Operation::SyncExport(slot) => {
                self.outgoing = None;
                let (header, audio, _) = transfer::export(&*shared.desk()?, slot)?;
                self.outgoing = Some(audio);
                Ok(serde_json::to_vec(&header)?)
            }
            Operation::SyncRead(offset) => {
                let audio = self.outgoing.as_ref().ok_or_else(|| anyhow!("No part to read"))?;
                ensure!(offset < audio.len(), "Invalid part offset");
                let end = offset.saturating_add(READ_BLOCK).min(audio.len());
                let data = audio[offset..end].to_vec();
                if end == audio.len() {
                    self.outgoing = None;
                }
                Ok(data)
            }
            Operation::SyncStart => {
                self.incoming = Some(Copy::new(&shared.songs_dir, "Phone session")?);
                Ok(vec![])
            }
            Operation::SyncPart(header) => {
                self.incoming()?.begin(header)?;
                Ok(vec![])
            }
            Operation::SyncData(offset) => {
                self.incoming()?.append(offset, bytes)?;
                Ok(vec![])
            }
            Operation::SyncEndPart => {
                self.incoming()?.finish_part()?;
                Ok(vec![])
            }
            Operation::SyncSave => {
                self.incoming.take().ok_or_else(|| anyhow!("No incoming session"))?.save()?;
                shared.message("Phone session is available under Songs");
                Ok(vec![])
            }
            Operation::SyncCancel => {
                self.reset();
                Ok(vec![])
            }
            _ => unreachable!("session sync operation"),
        }
    }

    fn incoming(&mut self) -> Result<&mut Copy> {
        self.incoming.as_mut().ok_or_else(|| anyhow!("No incoming session"))
    }
}

struct Copy {
    dir: PathBuf,
    staging: PathBuf,
    label: &'static str,
    song: Option<Song>,
    part: Option<Incoming>,
    digest: Sha256,
}

impl Copy {
    fn new(dir: &Path, label: &'static str) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let staging = dir.join(format!(".sync-{}.saving", nonce()?));
        fs::create_dir(&staging)?;
        Ok(Self { dir: dir.into(), staging, label, song: None, part: None, digest: Sha256::new() })
    }

    fn begin(&mut self, header: Header) -> Result<()> {
        ensure!(self.part.is_none(), "Unfinished part");
        if let Some(song) = &self.song {
            ensure!(
                song.rate == header.rate && song.bpm == header.bpm && song.beats_per_bar == header.meter,
                "The session grid changed during sync"
            );
            ensure!(!song.loops.iter().any(|part| part.slot == header.slot), "Repeated part");
        }
        let slot = header.slot;
        let bytes = header.bytes;
        self.part = Some(Incoming::new(header)?);
        self.digest.update((slot as u32).to_le_bytes());
        self.digest.update((bytes as u64).to_le_bytes());
        Ok(())
    }

    fn append(&mut self, offset: usize, bytes: &[u8]) -> Result<()> {
        self.part.as_mut().ok_or_else(|| anyhow!("No incoming part"))?.append(offset, bytes)?;
        self.digest.update(bytes);
        Ok(())
    }

    fn finish_part(&mut self) -> Result<()> {
        let (header, pcm) = self.part.take().ok_or_else(|| anyhow!("No incoming part"))?.decode()?;
        let song = self.song.get_or_insert_with(|| Song {
            bpm: header.bpm,
            beats_per_bar: header.meter,
            rate: header.rate,
            names: vec![String::new(); SLOTS],
            loops: vec![],
        });
        ensure!(
            !song.names.iter().any(|name| name.to_lowercase() == header.name.trim().to_lowercase()),
            "Duplicate part name"
        );
        let file = song::file_name(header.slot, &header.name);
        song::write_wav(&self.staging.join(&file), header.rate, &pcm)?;
        song.names[header.slot] = header.name;
        song.loops.push(SavedLoop { slot: header.slot, bars: header.bars, file, gain: header.gain });
        Ok(())
    }

    fn save(mut self) -> Result<()> {
        ensure!(self.part.is_none(), "Incomplete session");
        let Some(mut song) = self.song.take() else { return Ok(()) };
        for slot in 0..SLOTS {
            if song.names[slot].is_empty() {
                let mut name = format!("Empty part {}", slot + 1);
                while song.names.iter().any(|other| other.eq_ignore_ascii_case(&name)) {
                    name.push('_');
                }
                song.names[slot] = name;
            }
        }
        let manifest = serde_json::to_vec_pretty(&song)?;
        self.digest.update(&manifest);
        let fingerprint = format!("{:x}", self.digest.clone().finalize());
        let target = self.dir.join(format!("{} {}", self.label, &fingerprint[..16]));
        if !target.try_exists()? {
            fs::write(self.staging.join("song.json"), manifest)?;
            fs::rename(&self.staging, target)?;
        }
        Ok(())
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.staging);
    }
}

pub(super) async fn exchange(shared: &Shared, client: &Client, remote_slots: [u32; SLOTS]) -> Result<()> {
    let desk = shared.desk()?;
    let local_slots = {
        let d = desk.lock().unwrap();
        let (_, state) = d.attached().ok_or_else(|| anyhow!("Start the looper before syncing"))?;
        let state = state.snapshot();
        ensure!(state.recording.is_none(), "Finish the take before syncing");
        state.slot_bars
    };

    let mut copy = Copy::new(&shared.songs_dir, "Mac session")?;
    for (slot, &bars) in remote_slots.iter().enumerate() {
        if bars == 0 {
            continue;
        }
        let header: Header = serde_json::from_slice(&client.call(Operation::SyncExport(slot), &[]).await?)?;
        let bytes = header.bytes;
        copy.begin(header)?;
        for offset in (0..bytes).step_by(READ_BLOCK) {
            let block = client.call(Operation::SyncRead(offset), &[]).await?;
            ensure!(block.len() == (bytes - offset).min(READ_BLOCK), "Incomplete part block");
            copy.append(offset, &block)?;
        }
        copy = tokio::task::spawn_blocking(move || {
            copy.finish_part()?;
            Ok::<_, anyhow::Error>(copy)
        })
        .await??;
    }
    tokio::task::spawn_blocking(move || copy.save()).await??;

    client.call(Operation::SyncStart, &[]).await?;
    for (slot, &bars) in local_slots.iter().enumerate() {
        if bars == 0 {
            continue;
        }
        let desk = desk.clone();
        let (header, audio, _) = tokio::task::spawn_blocking(move || transfer::export(&desk, slot)).await??;
        client.call(Operation::SyncPart(header), &[]).await?;
        for (i, chunk) in audio.chunks(transfer::CHUNK).enumerate() {
            client.call(Operation::SyncData(i * transfer::CHUNK), chunk).await?;
        }
        client.call(Operation::SyncEndPart, &[]).await?;
    }
    client.call(Operation::SyncSave, &[]).await?;
    Ok(())
}
