//! A finished song to play along with: played as it is, from any of its sections.
//!
//! ```text
//!   Play(section) ──► stopped: from there at once      playing: there on the next bar line, so the beat goes on
//!   every jump, start and stop blends over FADE_S: no clicks
//! ```
//!
//! `Backing::process` runs on the audio thread: it never allocates, and hands an old song back to be freed.

use std::sync::Arc;

const FADE_S: f32 = 0.01;
/// How fast the volume follows its fader.
const VOLUME_S: f32 = 0.02;

/// A section, in frames of the song.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub bars: u32,
}

pub struct Track {
    /// Interleaved stereo.
    pub audio: Arc<[i16]>,
    /// In order; the song may begin before the first and end after the last.
    pub sections: Box<[Span]>,
}

impl Track {
    fn frames(&self) -> usize {
        self.audio.len() / 2
    }

    fn section_at(&self, frame: usize) -> Option<usize> {
        self.sections.iter().position(|s| (s.start..s.end).contains(&frame))
    }

    /// The first bar line at or after `frame`; `frame` itself outside the sections.
    fn next_bar(&self, frame: usize) -> usize {
        let Some(s) = self.section_at(frame).map(|i| self.sections[i]).filter(|s| s.bars > 0) else { return frame };
        let bar = (s.end - s.start) as f64 / s.bars as f64;
        let bars = ((frame - s.start) as f64 / bar).ceil();
        ((s.start as f64 + bars * bar).round() as usize).clamp(frame, s.end)
    }
}

pub enum BackingCommand {
    /// Another song, or none: the one before stops.
    Load(Option<Box<Track>>),
    /// From a section, or from the very beginning.
    Play(Option<usize>),
    Stop,
    Volume(f32),
}

/// A place in the song being played, fading in or out.
#[derive(Clone, Copy)]
struct Voice {
    frame: usize,
    level: f32,
}

pub struct Backing {
    track: Option<Box<Track>>,
    playing: Option<Voice>,
    /// What played before the last jump or stop, until it has faded.
    leaving: Option<Voice>,
    /// The frame at which to leave, and the section to go to.
    jump: Option<(usize, usize)>,
    volume: f32,
    volume_now: f32,
    fade: f32,
    volume_step: f32,
}

impl Backing {
    pub fn new(rate: f32) -> Self {
        Self {
            track: None,
            playing: None,
            leaving: None,
            jump: None,
            volume: 1.0,
            volume_now: 1.0,
            fade: 1.0 / (FADE_S * rate),
            volume_step: 1.0 / (VOLUME_S * rate),
        }
    }

    /// Does `command`; returns the song it replaced, to be freed off the audio thread.
    pub fn command(&mut self, command: BackingCommand) -> Option<Box<Track>> {
        match command {
            BackingCommand::Load(track) => {
                (self.playing, self.leaving, self.jump) = (None, None, None);
                return std::mem::replace(&mut self.track, track);
            }
            BackingCommand::Play(section) => self.play(section),
            BackingCommand::Stop => {
                self.leaving = self.playing.take();
                self.jump = None;
            }
            BackingCommand::Volume(volume) if volume.is_finite() => self.volume = volume.clamp(0.0, 1.0),
            BackingCommand::Volume(_) => {}
        }
        None
    }

    fn play(&mut self, section: Option<usize>) {
        let Some(track) = &self.track else { return };
        match (section, self.playing) {
            (Some(s), _) if s >= track.sections.len() => {}
            (Some(s), Some(now)) => self.jump = Some((track.next_bar(now.frame), s)),
            (Some(s), None) => self.go_to(track.sections[s].start),
            (None, _) => self.go_to(0),
        }
    }

    fn go_to(&mut self, frame: usize) {
        self.leaving = self.playing.take().or(self.leaving);
        self.playing = Some(Voice { frame, level: 0.0 });
        self.jump = None;
    }

    /// Adds the song to `left` and `right`.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let mut done = 0;
        while done < left.len() && self.track.is_some() {
            self.turn();
            let until = self.next_turn().unwrap_or(usize::MAX);
            let run = (left.len() - done).min(until);
            self.mix(&mut left[done..done + run], &mut right[done..done + run]);
            done += run;
        }
    }

    /// At a jump or the end of the song: goes on where it should.
    fn turn(&mut self) {
        let (Some(track), Some(now)) = (&self.track, self.playing) else { return };
        if let Some((_, section)) = self.jump.filter(|&(at, _)| now.frame >= at) {
            self.go_to(track.sections[section].start);
        } else if now.frame >= track.frames() {
            self.playing = None;
            self.jump = None;
        }
    }

    /// Frames until `turn` has something to do; at least one.
    fn next_turn(&self) -> Option<usize> {
        let (track, now) = (self.track.as_ref()?, self.playing?.frame);
        let jump = self.jump.map(|(at, _)| at);
        [jump, Some(track.frames())].into_iter().flatten().filter(|&at| at > now).map(|at| at - now).min()
    }

    fn mix(&mut self, left: &mut [f32], right: &mut [f32]) {
        let Some(track) = &self.track else { return };
        for (l, r) in left.iter_mut().zip(right) {
            let (mut x, mut y) = (0.0, 0.0);
            let mut add = |v: &mut Voice, step: f32| {
                v.level = (v.level + step).clamp(0.0, 1.0);
                if let Some(&[a, b]) = track.audio.as_chunks::<2>().0.get(v.frame) {
                    x += v.level * a as f32 / 32_768.0;
                    y += v.level * b as f32 / 32_768.0;
                }
                v.frame += 1;
            };
            if let Some(v) = &mut self.playing {
                add(v, self.fade);
            }
            if let Some(v) = &mut self.leaving {
                add(v, -self.fade);
            }
            self.leaving = self.leaving.filter(|v| v.level > 0.0);
            self.volume_now += (self.volume - self.volume_now).clamp(-self.volume_step, self.volume_step);
            *l += self.volume_now * x;
            *r += self.volume_now * y;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 1_000.0;
    /// Ten frames at `RATE`.
    const FADE: usize = 10;

    /// 3000 frames that count up, on both channels; sections of two bars of 250 from 500 to 2500.
    fn track() -> Box<Track> {
        let section = |i: usize| Span { start: 500 + 500 * i, end: 1000 + 500 * i, bars: 2 };
        Box::new(Track {
            audio: (0..3000).flat_map(|i| [i as i16, -(i as i16)]).collect(),
            sections: (0..4).map(section).collect(),
        })
    }

    fn loaded() -> Backing {
        let mut b = Backing::new(RATE);
        assert!(b.command(BackingCommand::Load(Some(track()))).is_none());
        b
    }

    /// The frames of the song heard, in blocks of 64.
    fn play(b: &mut Backing, frames: usize) -> Vec<f32> {
        let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
        for (l, r) in left.chunks_mut(64).zip(right.chunks_mut(64)) {
            b.process(l, r);
        }
        assert!(left.iter().zip(&right).all(|(l, r)| (l + r).abs() < 1e-6));
        left.iter().map(|x| (x * 32_768.0).round()).collect()
    }

    #[test]
    fn the_whole_song_plays_once() {
        let mut b = loaded();
        assert!(play(&mut b, 100).iter().all(|&x| x == 0.0));
        b.command(BackingCommand::Play(None));
        let heard = play(&mut b, 3100);
        assert!((FADE..3000).all(|i| heard[i] == i as f32));
        assert!(heard[3000..].iter().all(|&x| x == 0.0));
        assert!(b.playing.is_none());
    }

    #[test]
    fn a_section_starts_at_once_when_stopped_and_on_the_bar_line_when_playing() {
        let mut b = loaded();
        b.command(BackingCommand::Play(Some(1)));
        assert_eq!(play(&mut b, 100)[99], 1099.0);
        b.command(BackingCommand::Play(Some(3)));
        let heard = play(&mut b, 300);
        assert_eq!((b.playing.map(|v| v.frame), b.jump), (Some(2150), None));
        assert_eq!(heard[149], 1249.0);
        assert_eq!(heard[150 + FADE], (2000 + FADE) as f32);
        // Only the blend lies between the two places.
        assert!(heard[150..150 + FADE].iter().all(|&x| (1249.0..2011.0).contains(&x)));
    }

    #[test]
    fn stop_fades_and_the_old_song_comes_back() {
        let mut b = loaded();
        b.command(BackingCommand::Play(Some(3)));
        play(&mut b, 100);
        b.command(BackingCommand::Stop);
        let heard = play(&mut b, 100);
        assert!(heard[0] > 1500.0 && heard[FADE..].iter().all(|&x| x == 0.0), "{:?}", &heard[..12]);
        b.command(BackingCommand::Volume(0.5));
        b.command(BackingCommand::Play(Some(0)));
        assert_eq!(play(&mut b, 101)[100], 300.0);
        assert!(b.command(BackingCommand::Load(None)).is_some());
        assert!(play(&mut b, 100).iter().all(|&x| x == 0.0));
        b.command(BackingCommand::Play(Some(0)));
        assert!(b.playing.is_none());
    }
}
