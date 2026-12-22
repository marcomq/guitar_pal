//! `song_parts song.mp3`: the parts of a song on the command line, as a table, as JSON, or as locators in Live.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use song_parts::{Part, Parts, ableton};

const RATE: u32 = 48_000;

/// Finds the parts of a song: verse, chorus, bridge, ... The names are guesses; the same name is the same part.
#[derive(Parser)]
#[command(version, arg_required_else_help = true)]
struct Args {
    /// The song, a .wav or .mp3 file
    song: PathBuf,
    /// Beats in a bar
    #[arg(long, value_name = "N", default_value_t = 4, value_parser = clap::value_parser!(u32).range(2..=12))]
    meter: u32,
    /// JSON instead of a table
    #[arg(long)]
    json: bool,
    /// Copies this Ableton Live Set and gives the copy a locator for every part
    #[arg(long = "als", value_name = "SET")]
    set: Option<PathBuf>,
    /// The copy; without it "<SET> parts.als" beside the set, where Live finds the recordings
    #[arg(long, value_name = "FILE", requires = "set")]
    out: Option<PathBuf>,
    /// Where the song begins in the set's arrangement
    #[arg(long = "at", value_name = "SECONDS", default_value_t = 0.0, value_parser = seconds, requires = "set")]
    at_s: f64,
}

fn seconds(text: &str) -> Result<f64, String> {
    let at = text.parse().ok().filter(|s: &f64| s.is_finite() && *s >= 0.0);
    at.ok_or("not a number of seconds from 0".into())
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("song_parts: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> Result<(), String> {
    let stereo = song_parts::decode(&args.song, RATE).map_err(|e| format!("{}: {e}", args.song.display()))?;
    let found = song_parts::find(&stereo, RATE, args.meter).ok_or("no steady beat was found in this song")?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&found).map_err(|e| e.to_string())?);
    } else {
        print!("{}", table(&found));
    }
    if let Some(set) = args.set {
        let copy = || {
            let mut name = set.file_stem().unwrap_or_default().to_owned();
            name.push(" parts.als");
            set.with_file_name(name)
        };
        let out = args.out.unwrap_or_else(copy);
        ableton::add_locators(&set, &out, &args.song, &found.parts, args.at_s).map_err(|e| e.to_string())?;
        eprintln!("Written: {}", out.display());
    }
    Ok(())
}

fn table(found: &Parts) -> String {
    let clock = |s: f64| {
        let tenths = (s * 10.0).round() as u32;
        format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
    };
    let row = |(i, p): (usize, &Part)| {
        let again = if found.parts[..i].iter().any(|o| o.name == p.name) { "  (again)" } else { "" };
        format!("{:>7} - {:>6}  {:>3} bars  {}{again}\n", clock(p.start_s), clock(p.end_s), p.bars, p.name)
    };
    let rows: String = found.parts.iter().enumerate().map(row).collect();
    format!("{:.1} BPM, {} beats in a bar\n{rows}", found.bpm, found.beats_per_bar)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str]) -> Result<Args, clap::Error> {
        Args::try_parse_from(["song_parts"].iter().chain(args))
    }

    #[test]
    fn options_and_the_song_come_in_any_order() {
        let args = parsed(&["--als", "a.als", "--meter", "3", "My Song.mp3", "--at", "1.5"]).unwrap();
        assert_eq!((args.song, args.set), ("My Song.mp3".into(), Some("a.als".into())));
        assert_eq!((args.meter, args.at_s, args.json), (3, 1.5, false));
        for wrong in [
            &[][..],
            &["--meter", "1", "a"],
            &["a", "b"],
            &["a", "--nope"],
            &["a", "--at", "2"],
            &["a", "--als"],
            &["a", "--als", "s", "--at", "inf"],
        ] {
            assert!(parsed(wrong).is_err(), "{wrong:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_file_name_need_not_be_utf8() {
        let name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(b"Gr\xfcn.mp3".to_vec());
        let args = Args::try_parse_from(["song_parts".into(), name.clone()]).unwrap();
        assert_eq!(args.song, PathBuf::from(name));
    }
}
