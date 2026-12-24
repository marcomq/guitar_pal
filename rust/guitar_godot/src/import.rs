//! Finished songs: opened on a thread of their own, shown and played with their sections, and written as loops for
//! the looper.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use godot::prelude::*;
use guitar_pal::BackingCommand;
use guitar_pal::import::{Import, Part};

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
        let Some(rate) = self.guitar.as_ref().map(|g| g.info().sample_rate) else {
            return self.signals().imported().emit(&VarDictionary::new(), "the audio is not running");
        };
        let (done, opening) = channel();
        std::thread::spawn(move || {
            let _ = done.send(Import::open(&path, rate, beats_per_bar.clamp(1, 16) as u32));
        });
        self.imports.opening = Some(opening);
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

    /// Writes the open song whole, as a single loop; otherwise as `import_as_parts`.
    #[func]
    fn import_as_one(&self, dir: GString, name: GString) -> VarDictionary {
        self.write_import(|song| song.write_whole(Path::new(&dir.to_string()), &name.to_string()))
    }

    /// Writes the parts of the open song as the song `name` in `dir`, for `load_song`: `error` or "", and the
    /// arrangement in `song` as slot, times, slot, times, ...
    #[func]
    fn import_as_parts(&self, dir: GString, name: GString) -> VarDictionary {
        self.write_import(|song| song.write_parts(Path::new(&dir.to_string()), &name.to_string()))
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
}

impl GuitarNode {
    fn write_import(&self, write: impl FnOnce(&Import) -> guitar_pal::Result<Vec<(usize, u32)>>) -> VarDictionary {
        let written = self.imports.open.as_ref().map(write);
        let (error, song) = match written {
            None => ("no song is open".into(), Vec::new()),
            Some(Err(e)) => (e.to_string(), Vec::new()),
            Some(Ok(song)) => (String::new(), song),
        };
        let flat: PackedInt32Array = song.iter().flat_map(|&(slot, times)| [slot as i32, times as i32]).collect();
        vdict! { "error" => &GString::from(&error), "song" => &flat }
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
