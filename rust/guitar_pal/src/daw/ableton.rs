//! Only the local Mac talks UDP. AbletonOSC replies to port 11001.
use super::{Command, Status};
use anyhow::{Result, bail, ensure};
use rosc::{OscMessage, OscPacket, OscType, decoder, encoder};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

pub(crate) struct Ableton {
    socket: UdpSocket,
    pending: Option<(i32, i32, String, Instant)>,
    stop_requested: bool,
    active_clip: Option<(i32, i32)>,
    clip: String,
}

fn number(arg: OscType) -> Result<f32> {
    match arg {
        OscType::Int(i) => Ok(i as f32),
        OscType::Float(f) if f.is_finite() => Ok(f),
        OscType::Bool(b) => Ok(u8::from(b) as f32),
        _ => bail!("Unexpected AbletonOSC value"),
    }
}

impl Ableton {
    pub fn open() -> Result<Self> {
        Self::bind("127.0.0.1:11001", "127.0.0.1:11000")
    }

    fn bind(local: &str, peer: &str) -> Result<Self> {
        let socket = UdpSocket::bind(local)?;
        socket.connect(peer)?;
        Ok(Self { socket, pending: None, stop_requested: false, active_clip: None, clip: String::new() })
    }

    fn send(&self, addr: &str, args: Vec<OscType>) -> Result<()> {
        self.socket.send(&encoder::encode(&OscPacket::Message(OscMessage { addr: addr.into(), args }))?)?;
        Ok(())
    }

    fn get(&self, addr: &str, indices: &[i32]) -> Result<OscType> {
        let args: Vec<_> = indices.iter().copied().map(OscType::Int).collect();
        self.send(addr, args.clone())?;
        let until = Instant::now() + Duration::from_millis(450);
        let mut buf = [0; 8192];
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            self.socket.set_read_timeout(Some(left))?;
            let n = self.socket.recv(&mut buf)?;
            if let Ok((_, OscPacket::Message(mut m))) = decoder::decode_udp(&buf[..n])
                && m.addr == addr
                && m.args.len() == args.len() + 1
                && m.args.starts_with(&args)
            {
                return Ok(m.args.pop().unwrap());
            }
        }
        bail!("No matching AbletonOSC response")
    }

    fn flag(&self, addr: &str, indices: &[i32]) -> Result<bool> {
        Ok(number(self.get(addr, indices)?)? != 0.0)
    }

    pub fn command(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Play => self.send("/live/song/start_playing", vec![]),
            Command::Stop => {
                self.send("/live/song/stop_playing", vec![])?;
                self.stop_requested = self.pending.is_some();
                Ok(())
            }
            Command::Tempo(bpm) => {
                ensure!((30.0..=300.0).contains(&bpm), "Tempo must be 30–300 BPM");
                self.send("/live/song/set/tempo", vec![bpm.into()])
            }
            Command::Metronome(on) => self.send("/live/song/set/metronome", vec![i32::from(on).into()]),
            Command::Take { song, track } => self.take(song.trim(), track),
        }
    }

    fn take(&mut self, song: &str, track: i32) -> Result<()> {
        ensure!(self.pending.is_none(), "Wait for Live to confirm the previous take");
        ensure!(!song.is_empty() && song.len() <= 120 && !song.chars().any(char::is_control), "Invalid song name");
        ensure!(
            (0..128).contains(&track) && self.flag("/live/track/get/arm", &[track])?,
            "Arm the selected track in Live"
        );
        let scenes = number(self.get("/live/song/get/num_scenes", &[])?)? as i32;
        ensure!((1..=1024).contains(&scenes), "Invalid scene count");
        let prefix = format!("{song} – Take ");
        let mut last = 0;
        let mut free = None;
        for slot in 0..scenes {
            if !self.flag("/live/clip_slot/get/has_clip", &[track, slot])? {
                free.get_or_insert(slot);
            } else {
                ensure!(!self.flag("/live/clip/get/is_recording", &[track, slot])?, "Stop recording first");
                let OscType::String(name) = self.get("/live/clip/get/name", &[track, slot])? else {
                    bail!("Invalid clip name")
                };
                if let Some(n) = name.strip_prefix(&prefix).and_then(|v| v.parse::<u32>().ok()) {
                    last = last.max(n);
                }
            }
        }
        let Some(slot) = free else { bail!("No free clip slot on this track") };
        ensure!(!self.flag("/live/clip_slot/get/has_clip", &[track, slot])?, "Slot is now occupied");
        let name = format!("{prefix}{:02}", u64::from(last) + 1);
        self.send("/live/clip_slot/fire", vec![track.into(), slot.into()])?;
        self.pending = Some((track, slot, name, Instant::now()));
        self.stop_requested = false;
        Ok(())
    }

    pub fn status(&mut self) -> Result<Status> {
        let playing = self.flag("/live/song/get/is_playing", &[])?;
        let mut recording =
            self.flag("/live/song/get/record_mode", &[])? || self.flag("/live/song/get/session_record", &[])?;
        if let Some((track, slot)) = self.active_clip {
            if self.flag("/live/clip_slot/get/has_clip", &[track, slot])?
                && self.flag("/live/clip/get/is_recording", &[track, slot])?
            {
                recording = true;
            } else {
                self.active_clip = None;
            }
        }
        if let Some((track, slot, name, when)) = self.pending.clone() {
            if when.elapsed() > Duration::from_secs(15) {
                self.pending = None;
                bail!("Take not confirmed by Live");
            }
            if self.flag("/live/clip_slot/get/has_clip", &[track, slot])? {
                let clip_recording = self.flag("/live/clip/get/is_recording", &[track, slot])?;
                recording |= clip_recording;
                if clip_recording || self.stop_requested {
                    self.send("/live/clip/set/name", vec![track.into(), slot.into(), name.clone().into()])?;
                    if self.get("/live/clip/get/name", &[track, slot])? == OscType::String(name.clone()) {
                        self.clip = name;
                        if clip_recording {
                            self.active_clip = Some((track, slot));
                        }
                        self.pending = None;
                    }
                }
            } else if self.stop_requested {
                self.pending = None;
            }
        }
        Ok(Status {
            playing,
            recording,
            tempo: number(self.get("/live/song/get/tempo", &[])?)?,
            metronome: self.flag("/live/song/get/metronome", &[])?,
            clip: self.clip.clone(),
        })
    }
}

#[test]
fn takes_skip_occupied_clips_and_are_numbered_in_live() -> Result<()> {
    let mock = UdpSocket::bind("127.0.0.1:0")?;
    mock.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut live = Ableton::bind("127.0.0.1:0", &mock.local_addr()?.to_string())?;
    let worker = std::thread::spawn(move || -> Result<()> {
        let mut clips = vec!["Blues – Take 01".to_string()];
        let mut buf = [0; 1024];
        let mut recording = false;
        loop {
            let (n, from) = mock.recv_from(&mut buf)?;
            let OscPacket::Message(mut m) = decoder::decode_udp(&buf[..n])?.1 else { bail!("Expected OSC message") };
            let index = match m.args.get(1) {
                Some(OscType::Int(i)) => *i as usize,
                _ => 0,
            };
            let value: OscType = match m.addr.as_str() {
                "/live/track/get/arm" | "/live/song/get/is_playing" => 1.into(),
                "/live/song/get/num_scenes" => 3.into(),
                "/live/clip_slot/get/has_clip" => i32::from(index < clips.len()).into(),
                "/live/clip/get/is_recording" => i32::from(recording && index + 1 == clips.len()).into(),
                "/live/clip/get/name" => clips[index].clone().into(),
                "/live/clip_slot/fire" => {
                    assert_eq!(index, clips.len());
                    clips.push(String::new());
                    recording = true;
                    continue;
                }
                "/live/clip/set/name" => {
                    let OscType::String(name) = &m.args[2] else { bail!("Expected name") };
                    clips[index] = name.clone();
                    continue;
                }
                "/live/song/stop_playing" => {
                    recording = false;
                    continue;
                }
                "/test/done" => break,
                "/live/song/get/tempo" => 120_f32.into(),
                "/live/song/get/metronome" | "/live/song/get/record_mode" | "/live/song/get/session_record" => 0.into(),
                _ => bail!("Unexpected request {}", m.addr),
            };
            m.args.push(value);
            mock.send_to(&encoder::encode(&OscPacket::Message(m))?, from)?;
        }
        assert_eq!(clips, ["Blues – Take 01", "Blues – Take 02", "Blues – Take 03"]);
        Ok(())
    });
    live.command(Command::Take { song: "Blues".into(), track: 0 })?;
    assert!(live.take("Blues", 0).is_err());
    assert_eq!(live.status()?.clip, "Blues – Take 02");
    assert!(live.status()?.recording);
    live.command(Command::Stop)?;
    assert!(!live.status()?.recording);
    live.command(Command::Take { song: "Blues".into(), track: 0 })?;
    live.command(Command::Stop)?;
    let status = live.status()?;
    assert_eq!(status.clip, "Blues – Take 03");
    assert!(!status.recording);
    live.send("/test/done", vec![])?;
    worker.join().unwrap()
}
