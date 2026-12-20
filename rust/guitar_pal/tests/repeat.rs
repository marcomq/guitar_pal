//! `fx::repeat` on what the emulated guitarist plays: bars, tempo and the cut against the truth.

mod common;

use common::*;
use fx::repeat::{POST_ROLL_S, Search, analyse};

const SEEDS: [u32; 4] = [3, 11, 29, 57];
/// More humans, with `REPEAT_SEEDS=all`: none of them was used to tune the search.
const MORE_SEEDS: [u32; 12] = [101, 203, 307, 401, 509, 601, 709, 811, 907, 1009, 1103, 1201];

fn seeds() -> Vec<u32> {
    let all = std::env::var("REPEAT_SEEDS").is_ok_and(|v| v == "all");
    SEEDS.iter().chain(if all { &MORE_SEEDS[..] } else { &[] }).copied().collect()
}

#[derive(Clone)]
struct Case {
    name: &'static str,
    player: Player,
    bars: u32,
    /// Seconds between the record tap and the first strum (negative: tapped after it began).
    tap_early_s: f32,
    /// Seconds after the final downbeat the stop tap comes (negative: before it).
    stop_late_s: f32,
}

fn case(name: &'static str, player: Player, bars: u32) -> Case {
    Case { name, player, bars, tap_early_s: 0.3, stop_late_s: 0.2 }
}

fn cases() -> Vec<Case> {
    let p = Player::default();
    vec![
        case("4 bars x4, 90 BPM", p.clone(), 4),
        case("4 bars x4, 70 BPM", Player { bpm: 70.0, ..p.clone() }, 4),
        case("4 bars x4, 120 BPM", Player { bpm: 120.0, ..p.clone() }, 4),
        case("4 bars x4, 150 BPM", Player { bpm: 150.0, ..p.clone() }, 4),
        case("4 bars x4, 100 BPM, eighths", Player { bpm: 100.0, strums_per_beat: 2, ..p.clone() }, 4),
        case("4 bars x4, 90 BPM, sloppy (30 ms)", Player { jitter_s: 0.03, ..p.clone() }, 4),
        case("4 bars x4, 90 BPM, 2 % faster", Player { drift: 0.02, ..p.clone() }, 4),
        case("4 bars x4, 3/4 at 90", Player { beats_per_bar: 3, ..p.clone() }, 4),
        case("2 bars x2, 110 BPM", Player { bpm: 110.0, progression: vec![AM, F], repeats: 2, ..p.clone() }, 2),
        case(
            "8 bars x2, 120 BPM",
            Player { bpm: 120.0, progression: vec![G, D, EM, C, AM, F, C, G], repeats: 2, ..p.clone() },
            8,
        ),
        case("4 bars x4, quiet and noisy", Player { level: 0.03, noise: 0.003, ..p.clone() }, 4),
        Case { tap_early_s: 2.0, ..case("4 bars x4, tapped 2 s early", p.clone(), 4) },
        Case { tap_early_s: -0.0, stop_late_s: 1.5, ..case("4 bars x4, stopped 1.5 s late", p.clone(), 4) },
        Case { stop_late_s: -1.5, ..case("4 bars x4, stopped 1.5 s early", p.clone(), 4) },
    ]
}

#[test]
fn the_loop_is_found_in_what_was_played() {
    let mut failed = Vec::new();
    // Each case with several humans: a fit to one seed's jitter does not pass.
    for (c, seed) in cases().into_iter().flat_map(|c| {
        seeds().into_iter().map(move |seed| (Case { player: Player { seed, ..c.player.clone() }, ..c.clone() }, seed))
    }) {
        let take = c.player.play();
        let first = take.downbeats[0];
        let end = *take.downbeats.last().unwrap();
        let from = (first as f32 - c.tap_early_s * SR).max(0.0) as usize;
        let to = ((end as f32 + c.stop_late_s * SR) as usize).min(take.audio.len());
        let heard = &take.audio[from..((to as f32 + POST_ROLL_S * SR) as usize).min(take.audio.len())];
        let search = Search { beats_per_bar: c.player.beats_per_bar, ..Search::default() };
        let truth_bpm = c.player.bpm * (1.0 + c.player.drift / 2.0);
        let Some(a) = analyse(heard, SR, to - from, &search) else {
            println!("{:36} nothing found", c.name);
            failed.push(c.name);
            continue;
        };
        let best = a.best();
        let (cut, len) = a.cut(heard, SR, &best, to - from);
        // The truth for the pass that was cut: the downbeats nearest to its ends, so the seam is where it was played.
        let near = |x: usize| *take.downbeats.iter().min_by_key(|&&d| d.abs_diff(x)).unwrap();
        let (cut_at, cut_end) = (from + cut, from + cut + len);
        let truth_len = (near(cut_end) - near(cut_at)) as f32;
        let len_err_ms = (len as f32 - truth_len) / SR * 1000.0;
        let start_err_ms = (cut_at as f32 - near(cut_at) as f32) / SR * 1000.0;
        let ok = best.bars == c.bars && len_err_ms.abs() < 10.0 && start_err_ms.abs() < 15.0;
        println!(
            "{} {:36} seed {seed:2}  bars {:2} (want {:2})  bpm {:6.1} (want {:5.1})  len err {:7.1} ms  start err {:6.1} ms  passes {}  choices {}",
            if ok { "ok  " } else { "FAIL" },
            c.name,
            best.bars,
            c.bars,
            best.bpm,
            truth_bpm,
            len_err_ms,
            start_err_ms,
            a.passes,
            a.choices.len()
        );
        if !ok {
            failed.push(c.name);
        }
    }
    assert!(failed.is_empty(), "failed: {failed:?}");
}

/// Played once, without repeating: whole bars of the beat, and between two bar counts both, the nearer first.
#[test]
fn a_take_without_repetition_is_rounded_to_whole_bars() {
    let player = Player { bpm: 100.0, progression: vec![G, D, EM, C, AM, F, D], repeats: 1, ..Player::default() };
    let bar_s = player.bar_s();
    let mut failed = Vec::new();
    // (stop tap after the final downbeat in bars, the bar counts offered)
    for (late, want) in [(0.05, vec![7]), (0.3, vec![7, 8]), (-0.4, vec![7, 6])] {
        for seed in seeds() {
            let take = Player { seed, ..player.clone() }.play();
            let from = (take.downbeats[0] as f32 - 0.3 * SR) as usize;
            let to = (*take.downbeats.last().unwrap() as f32 + late * bar_s * SR) as usize;
            let heard = &take.audio[from..((to as f32 + POST_ROLL_S * SR) as usize).min(take.audio.len())];
            let a = analyse(heard, SR, to - from, &Search::default());
            let got: Vec<u32> = a.as_ref().map(|a| a.choices.iter().map(|c| c.bars).collect()).unwrap_or_default();
            let bpm = a.as_ref().map_or(0.0, |a| a.best().bpm);
            let ok = got == want && (bpm - player.bpm).abs() < 1.0;
            println!(
                "{} stop {late:+.1} bars  seed {seed:2}  choices {got:?} (want {want:?})  bpm {bpm:6.1}",
                if ok { "ok  " } else { "FAIL" }
            );
            if !ok {
                failed.push((late, seed));
            }
        }
    }
    assert!(failed.is_empty(), "failed: {failed:?}");
}
