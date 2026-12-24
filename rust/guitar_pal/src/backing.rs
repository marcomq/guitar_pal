//! The finished song beside the loops: commands to `fx::backing` on the audio thread, and the songs it is done
//! with back, to be freed here.

use fx::backing::{Backing, BackingCommand, Track};

use crate::song::err;
use crate::{Error, Result};

const COMMANDS: usize = 16;

/// The control side.
pub(crate) struct BackingDesk {
    commands: rtrb::Producer<BackingCommand>,
    freed: rtrb::Consumer<Box<Track>>,
}

/// The audio thread's side.
pub struct BackingAudio {
    commands: rtrb::Consumer<BackingCommand>,
    freed: rtrb::Producer<Box<Track>>,
}

impl BackingDesk {
    pub fn new() -> (Self, BackingAudio) {
        let (commands, commands_rx) = rtrb::RingBuffer::new(COMMANDS);
        let (freed_tx, freed) = rtrb::RingBuffer::new(COMMANDS);
        (Self { commands, freed }, BackingAudio { commands: commands_rx, freed: freed_tx })
    }

    /// Also frees the songs that came back: the audio takes no command while there is no room for another.
    pub fn send(&mut self, command: BackingCommand) -> Result<()> {
        while self.freed.pop().is_ok() {}
        self.commands.push(command).map_err(|_| -> Error { err("the audio does not answer") })
    }
}

impl BackingAudio {
    /// Does the commands that came in, then adds the song to `left` and `right`.
    pub(crate) fn run(&mut self, backing: &mut Backing, left: &mut [f32], right: &mut [f32]) {
        // A command is only taken while an old song could go back: it must not be freed here.
        while self.freed.slots() > 0
            && let Ok(command) = self.commands.pop()
        {
            if let Some(old) = backing.command(command) {
                let _ = self.freed.push(old);
            }
        }
        backing.process(left, right);
        for s in left.iter_mut().chain(right) {
            *s = s.clamp(-1.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_songs_in_a_row_do_not_block_the_commands() {
        let (mut desk, mut audio) = BackingDesk::new();
        let mut backing = Backing::new(48_000.0);
        for _ in 0..3 * COMMANDS {
            let track = Track { audio: vec![1000; 200].into(), sections: Box::new([]) };
            desk.send(BackingCommand::Load(Some(Box::new(track)))).unwrap();
            audio.run(&mut backing, &mut [0.0; 8], &mut [0.0; 8]);
        }
        desk.send(BackingCommand::Play(None)).unwrap();
        let mut left = [0.0; 8];
        audio.run(&mut backing, &mut left, &mut [0.0; 8]);
        assert!(left[7] > 0.0, "the song plays");
    }
}
