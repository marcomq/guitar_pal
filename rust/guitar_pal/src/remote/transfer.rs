//! Bounded, ordered transfers of the clean stereo loop, including its seam.
use crate::{Guitar, looper::Desk, song};
use anyhow::{Result, anyhow, ensure};
use fx::{
    clock::BarClock,
    looper::{LoopCommand, MAX_BARS, MAX_SLOT_S, SLOTS, seam_frames},
};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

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
}

pub(super) struct Received {
    pub source: usize,
    pub destination: usize,
    pub name: String,
}

impl Header {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.revision != 0
                && self.slot < SLOTS
                && (8000..=192000).contains(&self.rate)
                && (1..=16).contains(&self.meter)
                && (30.0..=300.0).contains(&self.bpm)
                && (1..=MAX_BARS).contains(&(self.bars as u64))
                && !self.name.trim().is_empty()
                && self.name.len() <= 256,
            "Invalid loop"
        );
        let frames = BarClock::new(self.rate as f32, self.bpm, self.meter).samples_per_bar() * self.bars as u64;
        ensure!(
            frames <= self.rate as u64 * MAX_SLOT_S as u64
                && (frames..=frames + seam_frames(self.rate as f32)).contains(&(self.bytes as u64 / 8))
                && self.bytes.is_multiple_of(8),
            "Invalid loop length"
        );
        Ok(())
    }
}

pub(super) fn export(desk: &Mutex<Desk>, slot: usize) -> Result<(Header, Vec<u8>)> {
    let (rate, state, name) = {
        let d = desk.lock().unwrap();
        let (rate, state) = d.attached().ok_or_else(|| anyhow!("Audio stopped"))?;
        ensure!(slot < SLOTS && state.snapshot().slot_bars[slot] > 0, "Empty slot");
        (rate, state.snapshot(), d.slots().names()[slot].clone())
    };
    let (pcm, frames) = Guitar::export(desk, slot)?;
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
    };
    header.validate()?;
    let data = pcm[..frames as usize * 2].iter().flat_map(|f| f.to_le_bytes()).collect();
    Ok((header, data))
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
    pub fn finish(self, desk: &Mutex<Desk>) -> Result<Received> {
        let (h, mut pcm) = self.decode()?;
        let (rate, state) = desk.lock().unwrap().attached().ok_or_else(|| anyhow!("Audio stopped"))?;
        if rate as u32 != h.rate {
            pcm = song::resample(&pcm, h.rate, rate as u32);
        }
        let frames = BarClock::new(rate, h.bpm, h.meter).samples_per_bar() * h.bars as u64;
        pcm.resize(2 * (frames + seam_frames(rate)) as usize, 0.);
        let destination = {
            let mut d = desk.lock().unwrap();
            let st = state.snapshot();
            ensure!(st.recording.is_none(), "Finish recording on the Mac before sending a loop");
            let destination = std::iter::once(h.slot)
                .chain(0..SLOTS)
                .find(|&slot| st.slot_bars[slot] == 0)
                .ok_or_else(|| anyhow!("All Mac parts are full. Free a slot, then resend the take"))?;
            ensure!(
                (!st.running && st.slot_bars.iter().all(|n| *n == 0))
                    || (st.bpm == h.bpm && st.beats_per_bar == h.meter),
                "Phone: {:.1} BPM, {}/4. Mac: {:.1} BPM, {}/4. Save the Mac song, then clear its parts and retry",
                h.bpm,
                h.meter,
                st.bpm,
                st.beats_per_bar
            );
            d.command(LoopCommand::Receive {
                revision: h.revision,
                slot: destination,
                audio: pcm.into_boxed_slice(),
                bars: h.bars,
                bpm: h.bpm,
                meter: h.meter,
            })
            .map_err(anyhow::Error::msg)?;
            destination
        };
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            if state.received.load(std::sync::atomic::Ordering::Relaxed) == h.revision
                && state.snapshot().slot_bars[destination] == h.bars
            {
                let mut d = desk.lock().unwrap();
                let name =
                    d.name_part(destination, &h.name, &state.snapshot().slot_bars).map_err(anyhow::Error::msg)?;
                return Ok(Received { source: h.slot, destination, name });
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
    };
    let mut broken = Incoming::new(header.clone())?;
    assert!(broken.append(8, &bytes[..8]).is_err());
    assert!(broken.finish(&desk).is_err());
    let receive = || -> Result<Received> {
        let mut incoming = Incoming::new(header.clone())?;
        for (i, b) in bytes.chunks(CHUNK).enumerate() {
            incoming.append(i * CHUNK, b)?;
        }
        incoming.finish(&desk)
    };
    std::thread::scope(|scope| {
        scope.spawn(move || {
            for _ in 0..200 {
                if let Some((cmd, _)) = io.next_command() {
                    looper.command(cmd, &mut io);
                    let mut l = [0.; 2048];
                    looper.process(&mut l, &mut [0.; 2048], &mut io);
                    assert!(l.iter().any(|s| s.abs() > 0.1));
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        });
        receive()
    })?;
    assert_eq!(state.snapshot().playing, Some(0));
    assert_eq!(desk.lock().unwrap().slots().find("Verse"), Some(0));
    Ok(())
}
