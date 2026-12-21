//! What happens to every block of microphone, whatever drives it: the clean `fx::Chain::front`, the looper
//! (it records that clean signal and adds the loops), then `fx::Chain::back` with the effects on both, and
//! a finished song to play along with on top, and (microphone, result) pairs in mono into the display tap: the microphone as the front left it, so the UI
//! shows the playing even while the speaker leaves it out. The cpal output callback (`duplex.rs`) and the emulated
//! device (`memory.rs`) both run it, so a test on the emulator runs the same code as the phone.

use std::sync::Arc;

use fx::backing::Backing;
use fx::looper::{LoopState, Looper};
use fx::{Chain, Params};

use crate::backing::BackingAudio;
use crate::looper::LoopAudio;

/// The largest block `run` takes at once.
pub const MAX_FRAMES: usize = 4096;

pub struct Process {
    chain: Chain,
    looping: Option<(Looper, LoopAudio)>,
    backing: Option<(Backing, BackingAudio)>,
    params: Arc<Params>,
    display: rtrb::Producer<f32>,
    pub left: Box<[f32]>,
    pub right: Box<[f32]>,
    mic: Box<[f32]>,
}

impl Process {
    pub fn new(
        rate: u32,
        params: Arc<Params>,
        display: rtrb::Producer<f32>,
        looper: Option<LoopAudio>,
        backing: Option<BackingAudio>,
    ) -> Self {
        Self {
            chain: Chain::new(rate as f32, params.clone()),
            looping: looper.map(|io| (Looper::new(rate as f32), io)),
            backing: backing.map(|io| (Backing::new(rate as f32, io.state.clone()), io)),
            params,
            display,
            left: vec![0.0; MAX_FRAMES].into_boxed_slice(),
            right: vec![0.0; MAX_FRAMES].into_boxed_slice(),
            mic: vec![0.0; MAX_FRAMES].into_boxed_slice(),
        }
    }

    pub fn loop_state(&self) -> Option<Arc<LoopState>> {
        self.looping.as_ref().map(|(l, _)| l.state())
    }

    /// Processes `mic` (at most `MAX_FRAMES`) into the first `mic.len()` frames of `left` and `right`.
    pub fn run(&mut self, mic: &[f32]) {
        let n = mic.len();
        let (left, right) = (&mut self.left[..n], &mut self.right[..n]);
        self.chain.front(mic, left, right);
        for ((m, l), r) in self.mic.iter_mut().zip(left.iter()).zip(right.iter()) {
            *m = 0.5 * (l + r);
        }
        let remote = self.params.remote_output.get() > 0.5;
        if let Some((l, io)) = self.looping.as_mut() {
            l.set_offset_ms(self.params.loop_offset_ms.get());
            let speaker = self.params.speaker.get() > 0.5;
            l.set_speaker(speaker && !remote);
            l.set_monitor(!speaker || self.params.monitor.get() > 0.5);
            while let Some((cmd, late)) = io.next_command() {
                l.command_late(cmd, late, io);
            }
            l.process(left, right, io);
        }
        self.chain.back(left, right);
        if remote {
            left.fill(0.0);
            right.fill(0.0);
        }
        // Past the remote's mute: the Mac plays the loops, never this song.
        if let Some((backing, io)) = self.backing.as_mut() {
            io.run(backing, left, right);
        }
        for ((m, l), r) in self.mic.iter().zip(left.iter()).zip(right.iter()) {
            if self.display.slots() < 2 {
                break;
            }
            let _ = self.display.push(*m);
            let _ = self.display.push(0.5 * (l + r));
        }
    }
}
