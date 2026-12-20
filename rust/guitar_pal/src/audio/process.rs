//! What happens to every block of microphone, whatever drives it: the clean `fx::Chain::front`, the looper
//! (it records that clean signal and adds the loops), then `fx::Chain::back` with the effects on both, and a
//! mono copy of the result into the display tap. The cpal output callback (`duplex.rs`) and the emulated
//! device (`memory.rs`) both run it, so a test on the emulator runs the same code as the phone.

use std::sync::Arc;

use fx::looper::{LoopState, Looper};
use fx::{Chain, Params};

use crate::looper::LoopAudio;

/// The largest block `run` takes at once.
pub const MAX_FRAMES: usize = 4096;

pub struct Process {
    chain: Chain,
    looping: Option<(Looper, LoopAudio)>,
    params: Arc<Params>,
    display: rtrb::Producer<f32>,
    pub left: Box<[f32]>,
    pub right: Box<[f32]>,
}

impl Process {
    pub fn new(rate: u32, params: Arc<Params>, display: rtrb::Producer<f32>, looper: Option<LoopAudio>) -> Self {
        Self {
            chain: Chain::new(rate as f32, params.clone()),
            looping: looper.map(|io| (Looper::new(rate as f32), io)),
            params,
            display,
            left: vec![0.0; MAX_FRAMES].into_boxed_slice(),
            right: vec![0.0; MAX_FRAMES].into_boxed_slice(),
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
        if let Some((l, io)) = self.looping.as_mut() {
            l.set_offset_ms(self.params.loop_offset_ms.get());
            let speaker = self.params.speaker.get() > 0.5;
            l.set_speaker(speaker);
            l.set_monitor(!speaker || self.params.monitor.get() > 0.5);
            while let Some((cmd, late)) = io.next_command() {
                l.command_late(cmd, late, io);
            }
            l.process(left, right, io);
        }
        self.chain.back(left, right);
        for (l, r) in left.iter().zip(right.iter()) {
            let _ = self.display.push(0.5 * (l + r));
        }
    }
}
