//! For `godot/tests/app_test.gd`: the node on the emulated device, with somebody who plays into its microphone
//! and listens to its output. Only with the feature `emulated`, which no build for a release has.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use godot::prelude::*;
use guitar_pal::audio::{IN, OUT, memory};
use mq_bridge::models::MemoryConfig;
use mq_bridge::{CanonicalMessage, get_or_create_channel};

use crate::GuitarNode;

const RATE: f32 = 48_000.0;
/// Frames on their way through the engine at most: how late what is heard may be.
const UNDERWAY: u64 = 4800;
const TICK: Duration = Duration::from_millis(2);

/// What goes in and comes out, in frames since the start.
#[derive(Default)]
struct Room {
    /// Seconds of sound per second, at most.
    speed: f32,
    /// Goes into the microphone from `played` on; then silence.
    input: Vec<f32>,
    played: usize,
    fed: u64,
    got: u64,
    /// The left channel from frame `tape_from` on.
    tape: Vec<f32>,
    tape_from: Option<u64>,
    /// How loud and how many frames later the microphone hears the output, at least `UNDERWAY` frames.
    echo: (f32, u64),
    /// The left channel's last second, up to frame `got`.
    recent: VecDeque<f32>,
    /// The peak of the output, dying away within half a second.
    loudness: f32,
}

/// A thread of its own, as a device has: saving waits for the audio while Godot stands still.
pub struct Player {
    room: Arc<Mutex<Room>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn topic(name: &str) -> MemoryConfig {
    MemoryConfig::new(name, Some(memory::CAPACITY))
}

fn lock(room: &Mutex<Room>) -> MutexGuard<'_, Room> {
    room.lock().unwrap_or_else(|e| e.into_inner())
}

impl Player {
    fn start() -> Self {
        let room = Arc::new(Mutex::new(Room { speed: 1.0, ..Room::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (playing, stopped) = (room.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let (mic, out) = (get_or_create_channel(&topic(IN)), get_or_create_channel(&topic(OUT)));
            let mut last = Instant::now();
            while !stopped.load(Ordering::Relaxed) {
                std::thread::sleep(TICK);
                let mut room = lock(&playing);
                let due = (last.elapsed().as_secs_f32() * room.speed * RATE) as u64;
                last = Instant::now();
                if let Some(block) = room.next_block(due) {
                    let _ = mic.sender.try_send(vec![memory::pcm(&block)]);
                }
                for message in out.drain_messages() {
                    room.hear(&memory::samples(&message));
                }
            }
        });
        Self { room, stop, thread: Some(thread) }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Room {
    fn next_block(&mut self, due: u64) -> Option<Vec<f32>> {
        let n = due.min(UNDERWAY.saturating_sub(self.fed.saturating_sub(self.got))) as usize;
        if n == 0 {
            return None;
        }
        let end = (self.played + n).min(self.input.len());
        let mut block = self.input[self.played..end].to_vec();
        block.resize(n, 0.0);
        let (gain, delay) = self.echo;
        if gain != 0.0 {
            for (i, s) in block.iter_mut().enumerate() {
                let ago = (self.got + delay).saturating_sub(self.fed + i as u64) as usize;
                *s += gain * self.recent.len().checked_sub(ago).and_then(|at| self.recent.get(at)).unwrap_or(&0.0);
            }
        }
        self.played = end;
        self.fed += n as u64;
        Some(block)
    }

    fn hear(&mut self, stereo: &[f32]) {
        for frame in stereo.as_chunks::<2>().0 {
            self.loudness = (self.loudness * 0.9998).max(frame[0].abs());
            if self.tape_from.is_some_and(|from| self.got >= from) {
                self.tape.push(frame[0]);
            }
            self.recent.push_back(frame[0]);
            if self.recent.len() > RATE as usize {
                self.recent.pop_front();
            }
            self.got += 1;
        }
    }
}

#[godot_api(secondary)]
impl GuitarNode {
    /// From the next `start` on there are no devices: the player of this file is at both ends.
    #[func]
    fn emulate(&mut self) {
        self.options.emulated = true;
        self.player = Some(Player::start());
    }

    #[func]
    fn player_speed(&self, speed: f64) {
        self.with_room(|room| room.speed = speed as f32);
    }

    /// Plays `input` into the microphone and tapes from its first frame on what comes out; that frame.
    #[func]
    fn player_play(&self, input: PackedFloat32Array) -> i64 {
        self.with_room(|room| {
            (room.input, room.played) = (input.to_vec(), 0);
            room.tape = Vec::new();
            room.tape_from = Some(room.fed);
            room.fed as i64
        })
    }

    /// Whether the input is played to its end and has come out.
    #[func]
    fn player_done(&self) -> bool {
        self.with_room(|room| room.tape.len() >= room.input.len())
    }

    /// Frames on the tape.
    #[func]
    fn player_heard(&self) -> i64 {
        self.with_room(|room| room.tape.len() as i64)
    }

    #[func]
    fn player_tape(&self) -> PackedFloat32Array {
        self.with_room(|room| room.tape.as_slice().into())
    }

    /// The peak of what comes out now.
    #[func]
    fn player_loudness(&self) -> f64 {
        self.with_room(|room| f64::from(room.loudness))
    }

    /// From now on the microphone hears the output `ms` later, at least 100, and `gain` as loud; 0: not at all.
    #[func]
    fn player_echo(&self, gain: f64, ms: f64) {
        self.with_room(|room| room.echo = (gain as f32, (ms / 1000.0 * RATE as f64) as u64));
    }

    /// The audio started again: what was underway is lost.
    #[func]
    fn player_restarted(&self) {
        self.with_room(|room| {
            (room.fed, room.got, room.tape_from) = (0, 0, None);
            room.recent.clear();
        });
    }

    /// Puts `text` on the memory topic `name`; `false` when it is full.
    #[func]
    fn publish(&self, name: GString, text: GString) -> bool {
        let message = CanonicalMessage::new(text.to_string().into_bytes(), None);
        get_or_create_channel(&topic(&name.to_string())).sender.try_send(vec![message]).is_ok()
    }
}

impl GuitarNode {
    fn with_room<T: Default>(&self, f: impl FnOnce(&mut Room) -> T) -> T {
        self.player.as_ref().map(|p| f(&mut lock(&p.room))).unwrap_or_default()
    }
}
