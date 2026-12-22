//! From bars to sections: where a new one begins, which are the same part, and what to call them.

use super::beats::{dot, mean_chroma};
use crate::repeat::features::Features;

/// Bars compared before and after a possible boundary: most chord progressions come round after four.
const REACH: usize = 4;
const MAX_SECTION: usize = 32;
/// What each further section costs, against a change from 0 to 1.
const SECTION_COST: f32 = 0.3;
/// Peaks this far below the highest one nearby still count.
const CLOSE: f32 = 0.12;
/// Two sections whose bars match this well on average are the same part.
const SAME: f32 = 0.55;
/// Between the same neighbours, sections that match this well are the same part too.
const SAME_BETWEEN: f32 = 0.3;
/// Chords match at least this well where a part comes back, or nothing comes back.
const LEAST_REPEAT: f32 = 0.35;
/// Differences that are clearly heard: 4 dB louder or brighter (natural logarithm), half as many attacks again.
const LOUDER: f32 = 0.5;
const BRIGHTER: f32 = 0.5;
const BUSIER: f32 = 0.5;

/// A bar: its chords in both halves, against the song's average, and how loud, bright and busy it is, in steps
/// that are clearly heard.
pub(super) struct Bar {
    chords: Vec<f32>,
    sound: [f32; 3],
}

pub(super) fn describe_bars(f: &Features, song: &[f32], downbeats: &[f32]) -> Vec<Bar> {
    let mut bars: Vec<Bar> = downbeats
        .windows(2)
        .map(|b| {
            let middle = 0.5 * (b[0] + b[1]);
            let chords = [mean_chroma(f, b[0], middle), mean_chroma(f, middle, b[1])].concat();
            let loud = mean(within(&f.energy, b[0], b[1])).max(1e-6);
            let samples = within(song, b[0] * f.hop, b[1] * f.hop);
            let edges = samples.windows(2).map(|s| (s[1] - s[0]).abs()).sum::<f32>() / samples.len().max(1) as f32;
            let bright = edges.max(1e-7) / loud;
            Bar { chords, sound: [loud.ln() / LOUDER, bright.ln() / BRIGHTER, mean(within(&f.flux, b[0], b[1]))] }
        })
        .collect();

    let count = bars.len() as f32;
    let busy = BUSIER * (bars.iter().map(|b| b.sound[2]).sum::<f32>() / count).max(1e-9);
    bars.iter_mut().for_each(|b| b.sound[2] /= busy);
    for i in 0..bars[0].chords.len() {
        let average = bars.iter().map(|b| b.chords[i]).sum::<f32>() / count;
        bars.iter_mut().for_each(|b| b.chords[i] -= average);
    }
    for b in &mut bars {
        let length = dot(&b.chords, &b.chords).sqrt().max(1e-9);
        b.chords.iter_mut().for_each(|c| *c /= length);
    }
    let unit = repeats(&bars).max(LEAST_REPEAT).sqrt();
    bars.iter_mut().for_each(|b| b.chords.iter_mut().for_each(|c| *c /= unit));
    bars
}

/// How well the chords match where the song repeats itself: near 1 when it is played the same way, less under a
/// voice that sings something else each time. Makes "the same" mean the same in both.
fn repeats(bars: &[Bar]) -> f32 {
    let starts = 0..(bars.len() + 1).saturating_sub(REACH);
    let row = |a: usize, b: usize| (0..REACH).map(|i| dot(&bars[a + i].chords, &bars[b + i].chords)).sum::<f32>();
    let mut best: Vec<f32> = starts
        .clone()
        .map(|a| starts.clone().filter(|&b| a.abs_diff(b) >= REACH).map(|b| row(a, b)).fold(0.0, f32::max))
        .collect();
    best.sort_by(f32::total_cmp);
    best.get(best.len() / 2).map_or(1.0, |&sum| (sum / REACH as f32).min(1.0))
}

fn within(x: &[f32], from: f32, to: f32) -> &[f32] {
    let to = (to as usize).min(x.len());
    &x[(from as usize).min(to)..to]
}

fn mean(x: &[f32]) -> f32 {
    x.iter().sum::<f32>() / x.len().max(1) as f32
}

/// How alike two bars are: 1 the same, around 0 unrelated.
fn alike(a: &Bar, b: &Bar) -> f32 {
    dot(&a.chords, &b.chords) - 0.5 * heard(&a.sound, &b.sound)
}

/// How different two sounds are: 0 the same, 1 clearly.
fn heard(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt().min(1.0)
}

/// The bars at which sections begin, and the end of the last.
pub(super) fn boundaries(bars: &[Bar]) -> Vec<usize> {
    let n = bars.len();
    let change = changes(bars);
    // best[b]: the best way to cut the bars before b into sections, and where the last of them begins.
    let mut best = vec![(f32::MIN, 0); n + 1];
    best[0] = (0.0, 0);
    for end in 1..=n {
        for start in end.saturating_sub(MAX_SECTION)..end {
            let here = if start == 0 { 0.0 } else { change[start] - SECTION_COST };
            let score = best[start].0 + here - length_cost(end - start);
            if score > best[end].0 {
                best[end] = (score, start);
            }
        }
    }
    let mut bounds = vec![n];
    while let Some(&end) = bounds.last().filter(|&&b| b > 0) {
        bounds.push(best[end].1);
    }
    bounds.reverse();
    bounds
}

/// How unusual a section of so many bars is.
fn length_cost(bars: usize) -> f32 {
    let odd = match bars {
        b if b % 8 == 0 => 0.0,
        b if b % 4 == 0 => 0.04,
        b if b % 2 == 0 => 0.25,
        _ => 0.4,
    };
    odd + if bars < 4 { 1.0 } else { 0.0 } + 0.02 * bars.saturating_sub(16) as f32
}

/// How much the bars after each bar line differ from those before, 0-1: in sound as a whole, in chords one by one.
/// Only where that peaks: next to a boundary, half of the bars compared already differ. Of bar lines that are about
/// equal, the lengths of the sections decide.
fn changes(bars: &[Bar]) -> Vec<f32> {
    let n = bars.len();
    let sound = |of: &[Bar]| -> [f32; 3] {
        std::array::from_fn(|i| of.iter().map(|b| b.sound[i]).sum::<f32>() / of.len() as f32)
    };
    let change = |at: usize| {
        if at == 0 {
            return 0.0;
        }
        let (before, after) = (&bars[at.saturating_sub(REACH)..at], &bars[at..(at + REACH).min(n)]);
        let pairs: Vec<f32> =
            (at.max(REACH)..(at + REACH).min(n)).map(|b| 1.0 - dot(&bars[b - REACH].chords, &bars[b].chords)).collect();
        let chords = mean(&pairs).clamp(0.0, 1.0);
        let known = before.len().min(after.len()) as f32 / REACH as f32;
        known * 0.5 * (heard(&sound(before), &sound(after)) + chords)
    };
    let all: Vec<f32> = (0..n).map(change).collect();
    let near = |at: usize| &all[at.saturating_sub(REACH - 1)..(at + REACH).min(n)];
    let peaks = |at: usize| near(at).iter().all(|&other| all[at] > other - CLOSE);
    (0..n).map(|at| if peaks(at) { all[at] } else { 0.0 }).collect()
}

/// The group of each section: the same number for the same part, counted in the order they first come.
pub(super) fn groups(bars: &[Bar], bounds: &[usize]) -> Vec<usize> {
    let section = |s: usize| &bars[bounds[s]..bounds[s + 1]];
    let mut groups: Vec<usize> = Vec::new();
    for s in 0..bounds.len() - 1 {
        let found = groups.iter().copied().max().map_or(0, |g| g + 1);
        let same = (0..found)
            .map(|g| {
                let members: Vec<usize> = (0..s).filter(|&o| groups[o] == g).collect();
                (g, members.iter().map(|&o| match_of(section(o), section(s))).sum::<f32>() / members.len() as f32)
            })
            .filter(|&(_, m)| m >= SAME)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        groups.push(same.map_or(found, |(g, _)| g));
    }
    same_between_neighbours(bars, bounds, &mut groups);
    groups
}

/// Verse, x, chorus and later verse, y, chorus: x and y may sound less alike and still be the same part.
fn same_between_neighbours(bars: &[Bar], bounds: &[usize], groups: &mut [usize]) {
    let section = |s: usize| &bars[bounds[s]..bounds[s + 1]];
    for b in 1..groups.len().saturating_sub(1) {
        let alike = |&a: &usize| {
            groups[a] != groups[b]
                && (groups[a - 1], groups[a + 1]) == (groups[b - 1], groups[b + 1])
                && match_of(section(a), section(b)) >= SAME_BETWEEN
        };
        if let Some(a) = (1..b).find(alike) {
            let (to, from) = (groups[a], groups[b]);
            groups.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
        }
    }
    let mut order: Vec<usize> = Vec::new();
    for g in groups {
        let known = order.iter().position(|o| o == g);
        *g = known.unwrap_or_else(|| {
            order.push(*g);
            order.len() - 1
        });
    }
}

/// Joins what always follows the verse, and never comes without it, to the verse: that is its second half, not a
/// bridge. No section gets longer than `most` bars.
pub(super) fn complete_verse(bars: &[Bar], bounds: &mut Vec<usize>, groups: &mut Vec<usize>, most: usize) {
    loop {
        let kinds = kinds(bars, bounds, groups);
        let Some(verse) = kinds.iter().position(|&k| k == Some("Verse")) else { return };
        let at: Vec<usize> = (0..groups.len()).filter(|&s| groups[s] == verse).collect();
        let Some(&next) = groups.get(at[0] + 1) else { return };
        let together = at.iter().all(|&s| groups.get(s + 1) == Some(&next) && bounds[s + 2] - bounds[s] <= most);
        let as_often = groups.iter().filter(|&&g| g == next).count() == at.len();
        if at.len() < 2 || kinds[next].is_some() || !together || !as_often {
            return;
        }
        for &s in at.iter().rev() {
            bounds.remove(s + 1);
            groups.remove(s + 1);
        }
        groups.iter_mut().filter(|g| **g > next).for_each(|g| *g -= 1);
    }
}

/// How well two sections match bar by bar; a much shorter one has to match all the way when it is played over and over.
fn match_of(a: &[Bar], b: &[Bar]) -> f32 {
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    let much_shorter = 2 * short.len() < long.len();
    let round = if much_shorter { short.len() / REACH * REACH } else { short.len() };
    if round == 0 {
        return 0.0;
    }
    let compared = if much_shorter { long.len() } else { round };
    long[..compared].iter().zip(short[..round].iter().cycle()).map(|(a, b)| alike(a, b)).sum::<f32>() / compared as f32
}

/// What each group is, as far as that can be told: the rest are bridges.
fn kinds(bars: &[Bar], bounds: &[usize], groups: &[usize]) -> Vec<Option<&'static str>> {
    let count = groups.iter().copied().max().map_or(0, |g| g + 1);
    // Sections of one group in a row are one time.
    let times = |g: usize| groups.chunk_by(|a, b| a == b).filter(|run| run[0] == g).count();
    let loudness = |g: usize| {
        let of: Vec<f32> = (0..groups.len())
            .filter(|&s| groups[s] == g)
            .flat_map(|s| bars[bounds[s]..bounds[s + 1]].iter().map(|b| b.sound[0]))
            .collect();
        of.iter().sum::<f32>() / of.len() as f32
    };
    let mut kinds: Vec<Option<&'static str>> = vec![None; count];
    // Groups count in the order they first come: of two equally loud ones, the later is the chorus.
    let returning: Vec<usize> = (0..count).filter(|&g| times(g) > 1).collect();
    if returning.len() > 1 {
        let most = returning.iter().map(|&g| loudness(g)).fold(f32::MIN, f32::max);
        let chorus = returning.iter().rev().copied().find(|&g| loudness(g) > most - 0.1);
        if let Some(g) = chorus {
            kinds[g] = Some("Chorus");
        }
    }
    let (first, last) = (groups[0], groups[groups.len() - 1]);
    if count > 1 && times(first) == 1 {
        kinds[first] = Some("Intro");
    }
    if last != first && times(last) == 1 {
        kinds[last] = Some("Outro");
    }
    let verse = returning.iter().copied().find(|&g| kinds[g].is_none());
    if let Some(g) = verse.or_else(|| (0..count).find(|&g| kinds[g].is_none())) {
        kinds[g] = Some("Verse");
    }
    kinds
}

/// A name for each section, one per group.
pub(super) fn names(bars: &[Bar], bounds: &[usize], groups: &[usize]) -> Vec<String> {
    let mut bridges = 0;
    let names: Vec<String> = kinds(bars, bounds, groups)
        .iter()
        .map(|kind| {
            if let Some(kind) = kind {
                return kind.to_string();
            }
            bridges += 1;
            if bridges == 1 { "Bridge".into() } else { format!("Bridge {bridges}") }
        })
        .collect();
    groups.iter().map(|&g| names[g].clone()).collect()
}
