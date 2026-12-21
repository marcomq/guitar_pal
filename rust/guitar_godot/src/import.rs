//! Finished songs to play along with: opened on a thread of their own, shown with their sections, played whole
//! beside the loops or handed to the looper as parts.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use godot::prelude::*;
use guitar_pal::import::{self, Import, Part};
use guitar_pal::{BackingCommand, Guitar};

use crate::{GuitarNode, take_result};

type Opening = Receiver<guitar_pal::Result<Import>>;

/// The song being opened and the one that is open.
#[derive(Default)]
pub struct Imports {
    opening: Option<Opening>,
    open: Option<Import>,
}

#[godot_api(secondary)]
impl GuitarNode {
    /// Opens the WAV or MP3 file at `path` and finds its sections; `imported` follows after some seconds.
    #[func]
    fn import_open(&mut self, path: GString, beats_per_bar: i64) {
        let path = PathBuf::from(path.to_string());
        self.open_import(move |rate| Import::open(&path, rate, beats_per_bar.clamp(1, 16) as u32));
    }

    /// Opens the song `import_keep` stored as `name` in `dir`; `imported` follows.
    #[func]
    fn import_reopen(&mut self, dir: GString, name: GString) {
        let (dir, name) = (PathBuf::from(dir.to_string()), name.to_string());
        self.open_import(move |rate| Import::reopen(&dir, &name, rate));
    }

    /// Forgets the open song, and one still being opened; it stops playing.
    #[func]
    fn import_close(&mut self) {
        self.imports = Imports::default();
        self.backing(BackingCommand::Load(None));
    }

    /// Takes over the sections as the player changed them.
    #[func]
    fn import_sections(&mut self, sections: Array<VarDictionary>) {
        if let Some(song) = &mut self.imports.open {
            song.sheet.sections = sections.iter_shared().map(|s| part(&s)).collect();
        }
    }

    /// Why the open song can't become parts; "" when it can.
    #[func]
    fn import_parts_problem(&self) -> GString {
        let problem = self.imports.open.as_ref().and_then(|song| song.sheet.parts_problem());
        problem.map(|p| GString::from(&p)).unwrap_or_default()
    }

    /// Keeps the open song whole as `name` in `dir`, with a copy of its file `original`; the error or "".
    #[func]
    fn import_keep(&self, original: GString, dir: GString, name: GString) -> GString {
        let (original, dir) = (original.to_string(), dir.to_string());
        let kept = self.imports.open.as_ref().map(|s| s.keep(Path::new(&original), Path::new(&dir), &name.to_string()));
        match kept {
            None => "no song is open".into(),
            Some(Err(e)) => GString::from(&e.to_string()),
            Some(Ok(())) => GString::new(),
        }
    }

    /// Writes the parts of the open song as the song `name` in `dir`, for `load_song`: `error` or "", and the
    /// arrangement in `song` as slot, times, slot, times, ...
    #[func]
    fn import_as_parts(&self, dir: GString, name: GString) -> VarDictionary {
        let written = self.imports.open.as_ref().map(|s| s.write_parts(Path::new(&dir.to_string()), &name.to_string()));
        let (error, song) = match written {
            None => ("no song is open".into(), Vec::new()),
            Some(Err(e)) => (e.to_string(), Vec::new()),
            Some(Ok(song)) => (String::new(), song),
        };
        let flat: PackedInt32Array = song.iter().flat_map(|&(slot, times)| [slot as i32, times as i32]).collect();
        vdict! { "error" => &GString::from(&error), "song" => &flat }
    }

    /// The songs kept in `dir`, by name.
    #[func]
    fn kept_imports(&self, dir: GString) -> PackedStringArray {
        import::list(Path::new(&dir.to_string())).iter().map(GString::from).collect()
    }

    /// Hands the open song to the player: the one before stops.
    #[func]
    fn backing_load(&self) {
        if let Some(song) = &self.imports.open {
            self.backing(BackingCommand::Load(Some(song.track())));
        }
    }

    /// Plays from `section`, on the next bar line when the song plays already; -1: from its very beginning.
    #[func]
    fn backing_play(&self, section: i64) {
        self.backing(BackingCommand::Play(usize::try_from(section).ok()));
    }

    #[func]
    fn backing_stop(&self) {
        self.backing(BackingCommand::Stop);
    }

    /// The section that plays comes again and again.
    #[func]
    fn backing_repeat(&self, on: bool) {
        self.backing(BackingCommand::Repeat(on));
    }

    /// 0 to 1, 1 as in the file.
    #[func]
    fn backing_volume(&self, volume: f64) {
        self.backing(BackingCommand::Volume(volume as f32));
    }

    /// playing, seconds (where it is), section (-1 before the first, after the last or stopped), next (the
    /// section it goes to on the next bar line, or -1).
    #[func]
    fn backing_state(&self) -> VarDictionary {
        let now = self.guitar.as_ref().map(Guitar::backing_state).unwrap_or_default();
        let rate = self.guitar.as_ref().map_or(1, |g| g.info().sample_rate);
        let seconds = now.frame as f64 / rate as f64;
        let at = |p: &Part| (p.start_s..p.end_s).contains(&seconds);
        let sections = self.imports.open.as_ref().map(|s| s.sheet.sections.as_slice()).unwrap_or_default();
        let section = if now.playing { sections.iter().position(at) } else { None };
        let index = |s: Option<usize>| s.map_or(-1, |s| s as i64);
        vdict! {
            "playing" => now.playing,
            "seconds" => seconds,
            "section" => index(section),
            "next" => index(now.next),
        }
    }
}

impl GuitarNode {
    fn open_import(&mut self, open: impl FnOnce(u32) -> guitar_pal::Result<Import> + Send + 'static) {
        let Some(rate) = self.guitar.as_ref().map(|g| g.info().sample_rate) else {
            return self.signals().imported().emit(&VarDictionary::new(), "the audio is not running");
        };
        let (done, opening) = channel();
        std::thread::spawn(move || {
            let _ = done.send(open(rate));
        });
        self.imports.opening = Some(opening);
    }

    pub(crate) fn report_import(&mut self) {
        let Some(result) = take_result(&mut self.imports.opening) else { return };
        match result {
            Err(e) => self.signals().imported().emit(&VarDictionary::new(), &GString::from(&e.to_string())),
            Ok(song) => {
                let sections: Array<VarDictionary> = song.sheet.sections.iter().map(section).collect();
                let shown = vdict! {
                    "bpm" => song.sheet.bpm as f64,
                    "seconds" => song.seconds(),
                    "sections" => &sections,
                };
                self.imports.open = Some(song);
                self.signals().imported().emit(&shown, "");
            }
        }
    }

    fn backing(&self, command: BackingCommand) {
        self.report(self.guitar.as_ref().map(|g| g.backing(command)));
    }
}

fn section(p: &Part) -> VarDictionary {
    vdict! {
        "name" => &GString::from(&p.name),
        "group" => p.group as i64,
        "start" => p.start_s,
        "end" => p.end_s,
        "bars" => p.bars as i64,
    }
}

fn part(d: &VarDictionary) -> Part {
    let number = |key: &str| d.get(key).map_or(0.0, |v| v.try_to::<f64>().unwrap_or_default());
    let whole = |key: &str| d.get(key).map_or(0, |v| v.try_to::<i64>().unwrap_or_default().max(0));
    Part {
        name: d.get("name").map(|v| v.to_string()).unwrap_or_default(),
        group: whole("group") as usize,
        start_s: number("start"),
        end_s: number("end"),
        bars: whole("bars") as u32,
    }
}
