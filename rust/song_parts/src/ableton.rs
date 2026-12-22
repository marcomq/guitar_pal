//! Locators in an Ableton Live Set (`.als`: XML in gzip), one where each part begins and one at the end of the last.
//! Works without Live, Max for Live or a remote script. The set itself is never changed: a copy gets the locators.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use roxmltree::{Document, Node};

use crate::{Part, Result, err};

/// Tempos this close are the same: 30 ms apart after five minutes.
const SAME_TEMPO: f64 = 1e-4;

/// Writes the set `from` with locators for the `parts` of the file `song` to `to`, which must not exist. The song
/// begins `at_s` seconds into the arrangement. Refused when `song` is a clip there that is warped to another tempo.
/// Keep the copy in the set's folder: Live finds the recordings from there.
pub fn add_locators(from: &Path, to: &Path, song: &Path, parts: &[Part], at_s: f64) -> Result<()> {
    let mut xml = String::new();
    let file = File::open(from).map_err(|e| err(format!("{}: {e}", from.display())))?;
    MultiGzDecoder::new(file)
        .read_to_string(&mut xml)
        .map_err(|e| err(format!("{} is no Live Set: {e}", from.display())))?;
    let set = Document::parse(&xml).map_err(|e| err(format!("{} is no Live Set: {e}", from.display())))?;
    if warped_otherwise(&set, song)? {
        let name = song.file_name().unwrap_or_default().display();
        return Err(err(format!(
            "{name} is warped to another tempo in this Live Set; export the song from Live first"
        )));
    }
    let xml = with_locators(&set, parts, at_s)?;
    let packed = || {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(xml.as_bytes())?;
        gz.finish()
    };
    let packed = packed().map_err(err)?;
    let mut file = File::create_new(to).map_err(|e| err(format!("{}: {e}", to.display())))?;
    file.write_all(&packed).map_err(|e| {
        let _ = fs::remove_file(to);
        err(format!("{}: {e}", to.display()))
    })
}

/// The text of `set` with the new locators; all else stays as it was, to the byte.
fn with_locators(set: &Document, parts: &[Part], at_s: f64) -> Result<String> {
    let beats_a_second = tempo(set)? / 60.0;
    // The list is an element of the same name inside another.
    let list = all(set.root(), "Locators").find(|l| l.parent().is_some_and(|p| p.has_tag_name("Locators")));
    let list = list.ok_or_else(|| err("this Live Set has no place for locators"))?;
    let xml = set.input_text();
    let (before, after) = (&xml[..list.range().start], &xml[list.range().end..]);
    let indent = &before[before.trim_end().len()..];
    let old = match (list.first_child(), list.last_child()) {
        (Some(first), Some(last)) => xml[first.range().start..last.range().end].trim_end(),
        _ => "",
    };

    let ids = all(list, "Locator").filter_map(|l| l.attribute("Id")?.parse::<u32>().ok());
    let first = ids.max().map_or(0, |id| id + 1);
    let starts = parts.iter().map(|p| (p.start_s, p.name.as_str()));
    let end = parts.last().map(|p| (p.end_s, "End"));
    let new: String = starts
        .chain(end)
        .zip(first..)
        .map(|((seconds, name), id)| {
            let beat = (seconds + at_s) * beats_a_second;
            let name = escaped(name);
            format!(
                "{indent}\t<Locator Id=\"{id}\">{indent}\t\t<LomId Value=\"0\" />{indent}\t\t<Time Value=\"{beat}\" />\
                 {indent}\t\t<Name Value=\"{name}\" />{indent}\t\t<Annotation Value=\"\" />\
                 {indent}\t\t<IsSongStart Value=\"false\" />{indent}\t</Locator>"
            )
        })
        .collect();
    Ok(format!("{before}<Locators>{old}{new}{indent}</Locators>{after}"))
}

/// The set's tempo. The recordings lie in it in beats, so it has to be one tempo all the way.
fn tempo(set: &Document) -> Result<f64> {
    let no_tempo = || err("this Live Set has no tempo");
    // Scenes have an element of this name too, without `Manual`.
    let (of_set, manual) =
        all(set.root(), "Tempo").find_map(|t| Some((t, value(t, "Manual")?))).ok_or_else(no_tempo)?;
    let mut tempo = manual.parse().map_err(|_| no_tempo())?;
    if let Some(id) = all(of_set, "AutomationTarget").find_map(|t| t.attribute("Id")) {
        let envelopes = all(set.root(), "AutomationEnvelope").filter(|&e| value(e, "PointeeId") == Some(id));
        let events = envelopes.flat_map(|e| all(e, "FloatEvent"));
        let values: Vec<f64> = events.filter_map(|e| e.attribute("Value")?.parse().ok()).collect();
        if values.windows(2).any(|v| v[0] != v[1]) {
            return Err(err("the tempo of this Live Set changes; locators need one tempo"));
        }
        tempo = values.first().copied().unwrap_or(tempo);
    }
    if tempo > 0.0 { Ok(tempo) } else { Err(no_tempo()) }
}

/// Whether a clip of the file `song` in the arrangement plays faster or slower than it was recorded.
fn warped_otherwise(set: &Document, song: &Path) -> Result<bool> {
    let tempo = tempo(set)?;
    let of_song = |clip: &Node| {
        let file = all(*clip, "SampleRef").find_map(|s| value(s, "Path"));
        file.is_some_and(|f| same_recording(f, song))
    };
    let otherwise = |clip: Node| {
        let number = |marker: Node, name: &str| marker.attribute(name)?.parse::<f64>().ok();
        // Another list, of another name, keeps markers that are not in use.
        let markers = all(clip, "WarpMarkers").take(1).flat_map(|m| all(m, "WarpMarker"));
        let markers: Vec<(f64, f64)> =
            markers.filter_map(|m| Some((number(m, "SecTime")?, number(m, "BeatTime")?))).collect();
        let off = |m: &[(f64, f64)]| ((m[1].1 - m[0].1) / (m[1].0 - m[0].0) * 60.0 / tempo - 1.0).abs() > SAME_TEMPO;
        value(clip, "IsWarped") == Some("true") && markers.windows(2).any(off)
    };
    let mut clips = all(set.root(), "ArrangerAutomation").flat_map(|a| all(a, "AudioClip"));
    Ok(clips.any(|clip| otherwise(clip) && of_song(&clip)))
}

/// Whether the path `reference` in a set means the file `song`, or a copy of it: Live collects those into the
/// set's folder. Only the name counts when the file is not there, e.g. in a set from another computer.
fn same_recording(reference: &str, song: &Path) -> bool {
    let same_name = reference.rsplit(['/', '\\']).next() == song.file_name().and_then(|n| n.to_str());
    let (Ok(a), Ok(b)) = (fs::canonicalize(reference), fs::canonicalize(song)) else { return same_name };
    let size = |path: &Path| fs::metadata(path).map(|m| m.len()).ok();
    a == b || same_name && size(&a) == size(&b) && fs::read(a).ok() == fs::read(b).ok()
}

/// The elements called `name` in `node`, at any depth.
fn all<'a, 'i: 'a>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.descendants().filter(move |n| n.has_tag_name(name))
}

/// The `Value` of the first element called `name` in `node`: most of a set is written that way.
fn value<'a>(node: Node<'a, '_>, name: &'static str) -> Option<&'a str> {
    all(node, name).find_map(|n| n.attribute("Value"))
}

fn escaped(name: &str) -> String {
    name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(events: &str, locators: &str) -> String {
        format!(
            "<Ableton>\n<LiveSet>\n<Scene><Tempo Value=\"99\" /></Scene><AutomationEnvelope Id=\"1\"><PointeeId Value=\"9\" /><FloatEvent Id=\"0\" Time=\"0\" \
             Value=\"3\" /></AutomationEnvelope><AutomationEnvelope Id=\"0\"><PointeeId Value=\"8\" />{events}\
             </AutomationEnvelope>\n<Tempo>\n<Manual Value=\"120\" />\n<AutomationTarget Id=\"8\">\n</AutomationTarget>\
             \n</Tempo>\n\t<Locators>\n\t\t{locators}\n\t</Locators>\n</LiveSet>\n</Ableton>\n"
        )
    }

    fn parts() -> Vec<Part> {
        let part = |name: &str, start_s, end_s| Part { name: name.into(), group: 0, start_s, end_s, bars: 4 };
        vec![part("Verse", 1.5, 10.0), part("Q & A", 10.0, 20.0)]
    }

    fn located(xml: &str, parts: &[Part], at_s: f64) -> Result<String> {
        with_locators(&Document::parse(xml).unwrap(), parts, at_s)
    }

    fn times_and_names(xml: &str) -> Vec<(f64, String)> {
        let set = Document::parse(xml).unwrap();
        let of = |l, name| value(l, name).unwrap().to_string();
        all(set.root(), "Locator").map(|l| (of(l, "Time").parse().unwrap(), of(l, "Name"))).collect()
    }

    #[test]
    fn a_locator_marks_every_part_and_the_end() {
        let steady = "<FloatEvent Id=\"0\" Time=\"-63072000\" Value=\"90\" />";
        for (events, at_s, beats) in [("", 0.0, [3.0, 20.0, 40.0]), (steady, 2.0, [5.25, 18.0, 33.0])] {
            let before = set(events, "<Locators />");
            let xml = located(&before, &parts(), at_s).unwrap();
            assert_eq!(
                times_and_names(&xml),
                [(beats[0], "Verse".into()), (beats[1], "Q & A".into()), (beats[2], "End".into())]
            );
            assert_eq!(
                located(&before, &[], 0.0).unwrap(),
                before.replace("<Locators />", "<Locators>\n\t\t</Locators>")
            );
        }
    }

    #[test]
    fn locators_already_there_stay() {
        let mine = "<Locators>\n\t\t\t<Locator Id=\"4\"><Time Value=\"7\" /><Name Value=\"Mine\" /></Locator>\n\t\t</Locators>";
        let xml = located(&set("", mine), &parts(), 0.0).unwrap();
        assert_eq!(times_and_names(&xml)[0], (7.0, "Mine".into()));
        assert_eq!(times_and_names(&xml).len(), 4);
        for id in 4..8 {
            assert_eq!(xml.matches(&format!("<Locator Id=\"{id}\"")).count(), 1);
        }
    }

    #[test]
    fn a_changing_tempo_and_other_files_are_refused() {
        let changing = "<FloatEvent Id=\"0\" Time=\"0\" Value=\"90\" /><FloatEvent Id=\"1\" Time=\"8\" Value=\"95\" />";
        let error = located(&set(changing, "<Locators />"), &parts(), 0.0).unwrap_err().to_string();
        assert!(error.contains("changes"), "{error}");
        assert!(located("<Ableton />", &parts(), 0.0).is_err());
    }

    #[test]
    fn a_song_warped_to_another_tempo_is_noticed() {
        // Half a second is a beat at 120 BPM, the tempo of the set.
        let with_clip = |beat: f64, warped: bool| {
            let clip = format!(
                "<ArrangerAutomation><AudioClip Id=\"0\"><SampleRef><Path Value=\"/a/Q &amp; A&apos;s.wav\" /></SampleRef>\
                 <IsWarped Value=\"{warped}\" /><WarpMarkers><WarpMarker Id=\"0\" SecTime=\"0\" BeatTime=\"2\" />\
                 <WarpMarker Id=\"1\" SecTime=\"0.5\" BeatTime=\"{beat}\" /></WarpMarkers>\
                 <SavedWarpMarkersForStretched><WarpMarker Id=\"0\" SecTime=\"9\" BeatTime=\"0\" />\
                 </SavedWarpMarkersForStretched></AudioClip></ArrangerAutomation>"
            );
            set("", "<Locators />").replace("<LiveSet>", &format!("<LiveSet>{clip}"))
        };
        let otherwise = |beat, warped, song: &str| {
            let xml = with_clip(beat, warped);
            warped_otherwise(&Document::parse(&xml).unwrap(), Path::new(song)).unwrap()
        };
        assert!(otherwise(2.8, true, "/b/Q & A's.wav"));
        assert!(!otherwise(3.0, true, "Q & A's.wav"), "at the tempo of the set");
        assert!(!otherwise(2.8, false, "Q & A's.wav"), "not warped");
        assert!(!otherwise(2.8, true, "Mix.wav"), "another file");
    }

    #[test]
    fn another_recording_of_the_same_name_is_told_apart() {
        let dir = std::env::temp_dir().join(format!("song_parts_same_{}", std::process::id()));
        let file = |folder: &str, content: &str| {
            fs::create_dir_all(dir.join(folder)).unwrap();
            let path = dir.join(folder).join("Mix.wav");
            fs::write(&path, content).unwrap();
            path
        };
        let (song, copy, other) = (file("a", "one"), file("b", "one"), file("c", "two"));
        let same = |reference: &Path| same_recording(reference.to_str().unwrap(), &song);
        assert!(same(&song));
        assert!(same(&dir.join("b/../a/Mix.wav")), "another way to the same file");
        assert!(same(&copy), "Live collects copies into the set's folder");
        assert!(!same(&other));
        assert!(same(&dir.join("gone/Mix.wav")), "only the name is left to go by");
        assert!(!same(&dir.join("gone/Other.wav")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_file_is_ever_replaced() {
        let dir = std::env::temp_dir().join(format!("song_parts_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("a.als"), dir.join("b.als"));
        let mut gz = GzEncoder::new(File::create(&from).unwrap(), Compression::default());
        gz.write_all(set("", "<Locators />").as_bytes()).unwrap();
        gz.finish().unwrap();
        let original = fs::read(&from).unwrap();
        let song = Path::new("song.wav");
        add_locators(&from, &to, song, &parts(), 0.0).unwrap();
        let mut xml = String::new();
        MultiGzDecoder::new(File::open(&to).unwrap()).read_to_string(&mut xml).unwrap();
        assert_eq!(times_and_names(&xml).len(), 3);
        assert!(add_locators(&from, &to, song, &parts(), 0.0).is_err());
        assert!(add_locators(&from, &from, song, &parts(), 0.0).is_err());
        assert_eq!(fs::read(&from).unwrap(), original);
        fs::remove_dir_all(&dir).unwrap();
    }
}
