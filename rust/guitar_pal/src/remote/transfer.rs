//! Bounded, ordered transfers of the clean stereo loop, including its seam.
use crate::{Guitar, looper::Desk, song};
use anyhow::{Result, anyhow, ensure};
use fx::{
    clock::BarClock,
    looper::{LoopCommand, LoopState, MAX_GAIN, MAX_LOADED_S, SLOTS, seam_frames},
};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, Weak, atomic::Ordering::Relaxed};

pub(super) const CHUNK: usize = 256 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Header {
    pub revision: u64,
    pub slot: usize,
    pub name: String,
    pub rate: u32,
    pub bars: u32,
    pub bpm: f32,
    pub meter: u32,
    pub bytes: usize,
    /// The part's volume; older versions send none.
    #[serde(default = "song::as_recorded")]
    pub gain: f32,
}

#[derive(Clone)]
pub(super) struct Received {
    pub source: usize,
    pub destination: usize,
    pub name: String,
    pub version: PartVersion,
}

impl Received {
    pub fn matches(&self, desk: &Desk) -> bool {
        self.version.matches(desk, self.destination) && desk.slots().names()[self.destination] == self.name
    }

    pub fn revision(&self) -> u64 {
        self.version.revision
    }
}

#[derive(Clone)]
pub(super) struct PartVersion {
    state: Weak<LoopState>,
    generation: u64,
    edits: u64,
    revision: u64,
    gain: f32,
}

impl PartVersion {
    fn new(desk: &Desk, state: &Arc<LoopState>, slot: usize) -> Self {
        Self {
            state: Arc::downgrade(state),
            generation: desk.generation(),
            edits: desk.slot_edits(slot),
            revision: state.slot_revision[slot].load(Relaxed),
            gain: state.slot_gain[slot].get(),
        }
    }

    /// As `matches`, and at the same volume: the other device has the part exactly as it is now.
    pub fn is_current(&self, desk: &Desk, slot: usize) -> bool {
        self.matches(desk, slot) && desk.attached().is_some_and(|(_, state)| state.slot_gain[slot].get() == self.gain)
    }

    pub fn matches(&self, desk: &Desk, slot: usize) -> bool {
        desk.attached().is_some_and(|(_, state)| {
            self.state.as_ptr() == Arc::as_ptr(&state)
                && self.generation == desk.generation()
                && self.edits == desk.slot_edits(slot)
                && self.revision == state.slot_revision[slot].load(Relaxed)
        })
    }
}

impl Header {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.revision != 0
                && self.slot < SLOTS
                && (8000..=192000).contains(&self.rate)
                && (1..=16).contains(&self.meter)
                && (30.0..=300.0).contains(&self.bpm)
                && (0.0..=MAX_GAIN).contains(&self.gain)
                && self.bars > 0
                && !self.name.trim().is_empty()
                && self.name.len() <= 256,
            "Invalid loop"
        );
        let frames = BarClock::new(self.rate as f32, self.bpm, self.meter).samples_per_bar() * self.bars as u64;
        ensure!(
            frames <= self.rate as u64 * MAX_LOADED_S as u64
                && (frames..=frames + seam_frames(self.rate as f32)).contains(&(self.bytes as u64 / 8))
                && self.bytes.is_multiple_of(8),
            "Invalid loop length"
        );
        Ok(())
    }
}

pub(super) fn export(desk: &Mutex<Desk>, slot: usize) -> Result<(Header, Vec<u8>, PartVersion)> {
    let (rate, state, name, version) = {
        let d = desk.lock().unwrap();
        let (rate, state) = d.attached().ok_or_else(|| anyhow!("Audio stopped"))?;
        ensure!(slot < SLOTS, "Invalid slot");
        let version = PartVersion::new(&d, &state, slot);
        let snapshot = state.snapshot();
        ensure!(snapshot.slot_bars[slot] > 0, "Empty slot");
        (rate, snapshot, d.slots().names()[slot].clone(), version)
    };
    let (pcm, frames, revision) = Guitar::export(desk, slot)?;
    {
        let d = desk.lock().unwrap();
        let current = d.attached().ok_or_else(|| anyhow!("Audio stopped"))?.1.snapshot();
        ensure!(
            revision == version.revision
                && d.slots().names()[slot] == name
                && current.slot_bars[slot] == state.slot_bars[slot]
                && current.bpm == state.bpm
                && current.beats_per_bar == state.beats_per_bar
                && version.matches(&d, slot),
            "Part changed during export"
        );
    }
    let revision = getrandom::u64().map_err(|e| anyhow!("{e}"))?.max(1);
    let header = Header {
        revision,
        slot,
        name,
        rate: rate as u32,
        bars: state.slot_bars[slot],
        bpm: state.bpm,
        meter: state.beats_per_bar,
        bytes: frames as usize * 8,
        gain: version.gain,
    };
    header.validate()?;
    let data = pcm[..frames as usize * 2].iter().flat_map(|f| f.to_le_bytes()).collect();
    Ok((header, data, version))
}

pub(super) struct Incoming {
    header: Header,
    data: Vec<u8>,
}
impl Incoming {
    pub fn new(header: Header) -> Result<Self> {
        header.validate()?;
        Ok(Self { header, data: Vec::new() })
    }
    pub fn append(&mut self, offset: usize, bytes: &[u8]) -> Result<()> {
        ensure!(
            offset == self.data.len() && bytes.len() <= CHUNK && offset + bytes.len() <= self.header.bytes,
            "Out-of-order loop data"
        );
        self.data.extend_from_slice(bytes);
        Ok(())
    }
    pub fn source(&self) -> usize {
        self.header.slot
    }

    pub fn finish(self, desk: &Mutex<Desk>, previous: Option<&Received>) -> Result<Received> {
        let (h, mut pcm) = self.decode()?;
        let (rate, state) = desk.lock().unwrap().attached().ok_or_else(|| anyhow!("Audio stopped"))?;
        if rate as u32 != h.rate {
            pcm = song::resample(&pcm, h.rate, rate as u32);
        }
        let frames = BarClock::new(rate, h.bpm, h.meter).samples_per_bar() * h.bars as u64;
        pcm.resize(2 * (frames + seam_frames(rate)) as usize, 0.);
        let (destination, generation, edits, before) = {
            let mut d = desk.lock().unwrap();
            let st = state.snapshot();
            ensure!(st.recording.is_none(), "Finish recording on the Mac before sending a loop");
            let previous = previous.filter(|part| part.matches(&d));
            let destination = if let Some(part) = previous {
                part.destination
            } else {
                std::iter::once(h.slot)
                    .chain(0..SLOTS)
                    .find(|&slot| st.slot_bars[slot] == 0)
                    .ok_or_else(|| anyhow!("All Mac parts are full. Free a slot, then resend the take"))?
            };
            ensure!(
                (!st.running && st.slot_bars.iter().all(|n| *n == 0))
                    || (st.bpm == h.bpm && st.beats_per_bar == h.meter),
                "Phone: {:.1} BPM, {}/4. Mac: {:.1} BPM, {}/4. Save the Mac song, then clear its parts and retry",
                h.bpm,
                h.meter,
                st.bpm,
                st.beats_per_bar
            );
            let before = state.slot_revision[destination].load(Relaxed);
            d.command(LoopCommand::Receive {
                revision: h.revision,
                replace: previous.map(|part| part.version.revision),
                slot: destination,
                audio: pcm.into_boxed_slice(),
                bars: h.bars,
                bpm: h.bpm,
                meter: h.meter,
                gain: h.gain,
            })
            .map_err(anyhow::Error::msg)?;
            (destination, d.generation(), d.slot_edits(destination), before)
        };
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            let mut d = desk.lock().unwrap();
            ensure!(d.generation() == generation && d.slot_edits(destination) == edits, "Mac slot changed");
            let version = PartVersion::new(&d, &state, destination);
            let bars = state.snapshot().slot_bars;
            if bars[destination] == h.bars
                && state.received[destination].load(Relaxed) == h.revision
                && version.revision != before
                && version.matches(&d, destination)
            {
                let name = d.name_part(destination, &h.name, &bars).map_err(anyhow::Error::msg)?;
                return Ok(Received { source: h.slot, destination, name, version });
            }
        }
        anyhow::bail!("Mac did not confirm the loop")
    }

    pub fn decode(self) -> Result<(Header, Vec<f32>)> {
        ensure!(self.data.len() == self.header.bytes, "Incomplete loop");
        let pcm: Vec<_> = self.data.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect();
        ensure!(pcm.iter().all(|f| f.is_finite()), "Invalid samples");
        Ok((self.header, pcm))
    }
}

#[test]
fn transfer_resamples_checks_chunks_and_preserves_existing_loops() -> Result<()> {
    use fx::looper::Looper;
    let (mut desk, mut io, _reports) = Desk::new();
    let mut looper = Looper::new(44100.);
    let state = looper.state();
    desk.attach(44100., state.clone());
    let desk = Mutex::new(desk);
    let bytes: Vec<_> = (0..96000 * 2).flat_map(|_| 0.15f32.to_le_bytes()).collect();
    let header = Header {
        revision: 1,
        slot: 0,
        name: "Verse".into(),
        rate: 48000,
        bpm: 120.,
        meter: 4,
        bars: 1,
        bytes: bytes.len(),
        gain: 0.5,
    };
    let mut broken = Incoming::new(header.clone())?;
    assert!(broken.append(8, &bytes[..8]).is_err());
    assert!(broken.finish(&desk, None).is_err());
    let receive = || -> Result<Received> {
        let mut incoming = Incoming::new(header.clone())?;
        for (i, b) in bytes.chunks(CHUNK).enumerate() {
            incoming.append(i * CHUNK, b)?;
        }
        incoming.finish(&desk, None)
    };
    std::thread::scope(|scope| {
        scope.spawn(move || {
            for _ in 0..200 {
                if let Some((cmd, _)) = io.next_command() {
                    looper.command(cmd, &mut io);
                    let mut l = [0.; 2048];
                    looper.process(&mut l, &mut [0.; 2048], &mut io);
                    assert!(l.iter().any(|s| s.abs() > 0.05));
                    assert_eq!(looper.state().snapshot().slot_gain[0], 0.5, "from its first note");
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        });
        receive()
    })?;
    assert_eq!((state.snapshot().playing, state.snapshot().slot_gain[0]), (Some(0), 0.5));
    assert_eq!(desk.lock().unwrap().slots().find("Verse"), Some(0));
    Ok(())
}

#[test]
fn a_part_with_another_volume_is_sent_again_but_stays_the_same_part() -> Result<()> {
    use fx::looper::Looper;

    let (mut desk, mut io, _reports) = Desk::new();
    let mut looper = Looper::new(8000.);
    let state = looper.state();
    desk.attach(8000., state.clone());
    let sent = PartVersion::new(&desk, &state, 0);
    assert!(sent.is_current(&desk, 0));
    desk.volume(0, 0.5).map_err(anyhow::Error::msg)?;
    looper.command(io.next_command().unwrap().0, &mut io);
    looper.process(&mut [0.; 128], &mut [0.; 128], &mut io);
    assert!(!sent.is_current(&desk, 0));
    assert!(sent.matches(&desk, 0));
    Ok(())
}

#[test]
fn a_replacement_song_keeps_its_names_when_the_transfer_finishes() -> Result<()> {
    use crate::looper::LoopAction;
    use fx::looper::Looper;

    let (mut desk, mut io, _reports) = Desk::new();
    let mut looper = Looper::new(8000.);
    desk.attach(8000., looper.state());
    let desk = Mutex::new(desk);
    let frames = 4000;
    let mut incoming = Incoming::new(Header {
        revision: 1,
        slot: 0,
        name: "Phone part".into(),
        rate: 8000,
        bars: 1,
        bpm: 120.,
        meter: 1,
        bytes: frames * 8,
        gain: 1.0,
    })?;
    incoming.append(0, &vec![0; frames * 8])?;
    std::thread::scope(|scope| -> Result<()> {
        let desk = &desk;
        let worker = scope.spawn(move || -> Result<()> {
            for _ in 0..200 {
                if let Some((command, _)) = io.next_command() {
                    let mut d = desk.lock().unwrap();
                    looper.command(command, &mut io);
                    d.act(LoopAction::Reset, None).map_err(anyhow::Error::msg)?;
                    d.tempo(120., 1).map_err(anyhow::Error::msg)?;
                    d.load(0, vec![0.5; frames * 2].into_boxed_slice(), 1).map_err(anyhow::Error::msg)?;
                    while let Some((command, _)) = io.next_command() {
                        looper.command(command, &mut io);
                    }
                    looper.process(&mut [0.; 128], &mut [0.; 128], &mut io);
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            anyhow::bail!("Receive command never arrived")
        });
        assert!(incoming.finish(desk, None).err().unwrap().to_string().contains("Mac slot changed"));
        worker.join().unwrap()
    })?;
    assert_eq!(desk.lock().unwrap().slots().names()[0], "Intro");
    Ok(())
}

#[test]
fn export_rejects_replacement_audio_with_the_same_length() -> Result<()> {
    use fx::looper::Looper;

    let (mut desk, mut io, _reports) = Desk::new();
    let mut looper = Looper::new(8000.);
    desk.attach(8000., looper.state());
    let frames = 16000;
    desk.load(0, vec![0.1; frames * 2].into_boxed_slice(), 1).map_err(anyhow::Error::msg)?;
    let (initial, _) = io.next_command().unwrap();
    looper.command(initial, &mut io);
    looper.process(&mut [0.; 128], &mut [0.; 128], &mut io);
    desk.load(0, vec![0.5; frames * 2].into_boxed_slice(), 1).map_err(anyhow::Error::msg)?;
    let (replacement, _) = io.next_command().unwrap();
    let desk = Mutex::new(desk);
    std::thread::scope(|scope| -> Result<()> {
        let worker = scope.spawn(move || -> Result<()> {
            for _ in 0..200 {
                if let Some((command, _)) = io.next_command() {
                    looper.command(replacement, &mut io);
                    looper.command(command, &mut io);
                    for _ in 0..4 {
                        looper.process(&mut [0.; 128], &mut [0.; 128], &mut io);
                    }
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            anyhow::bail!("Export command never arrived")
        });
        assert!(export(&desk, 0).err().unwrap().to_string().contains("Part changed during export"));
        worker.join().unwrap()
    })
}
