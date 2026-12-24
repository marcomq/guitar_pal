//! From bars to sections: where a new one begins, which are the same part, and what to call them.

use super::beats::{dot, mean_chroma};
use crate::features::Features;

/// Bars compared before and after a possible boundary: most chord progressions come round after four.
const REACH: usize = 4;
const MAX_SECTION: usize = 32;
/// What each further section costs, against a change from 0 to 1.
const SECTION_COST: f32 = 0.3;
/// Peaks this far below the highest one nearby still count.
const CLOSE: f32 = 0.12;
/// A few bars whose chords match this well on average are the same passage.
const SAME: f32 = 0.55;
/// Sections that match this well are the same part.
const SAME_PART: f32 = 0.65;
/// What each clearly heard step in sound takes off a match. A part may come back louder or fuller, but between
/// neighbours with the same chords, the sound is what makes them two parts.
const SOUND: f32 = 0.15;
const SOUND_BESIDE: f32 = 0.5;
/// Between the same neighbours, sections that match this well are the same part too.
const SAME_BETWEEN: f32 = 0.3;
/// Chords match at least this well where a part comes back, or nothing comes back.
const LEAST_REPEAT: f32 = 0.35;
/// A passage that comes back is at least this long: a verse and a chorus.
const PASSAGE: usize = 16;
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

/// How different two sounds are: 0 the same, 1 clearly.
fn heard(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    apart(a, b).min(1.0)
}

/// As `heard`, without a limit.
fn apart(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt()
}

/// How a few bars sound together.
fn sound(of: &[Bar]) -> [f32; 3] {
    std::array::from_fn(|i| of.iter().map(|b| b.sound[i]).sum::<f32>() / of.len() as f32)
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
    cut_repeats_alike(bars, &change, &mut bounds);
    bounds
}

/// A stretch of the song that comes back: its first bar, how many, and how many bars later.
struct Passage {
    from: usize,
    bars: usize,
    later: usize,
}

/// The passages that come back with the same chords, the longest first.
fn passages(bars: &[Bar]) -> Vec<Passage> {
    let mut found = Vec::new();
    for later in PASSAGE..bars.len() {
        let same: Vec<f32> = bars.iter().zip(&bars[later..]).map(|(a, b)| dot(&a.chords, &b.chords)).collect();
        // A single bar may be played differently: what counts is a few together.
        let mut matching = vec![false; same.len()];
        for (at, few) in same.windows(REACH).enumerate() {
            if mean(few) >= SAME {
                matching[at..at + REACH].fill(true);
            }
        }
        let mut from = 0;
        for run in matching.chunk_by(|a, b| a == b) {
            if run[0] && run.len().min(later) >= PASSAGE {
                // Beyond that, the two times would overlap.
                found.push(Passage { from, bars: run.len().min(later), later });
            }
            from += run.len();
        }
    }
    found.sort_by_key(|p| std::cmp::Reverse(p.bars));
    found
}

/// Cuts a passage where it is cut when it comes back. Where the two differ by a few bars, the clearer change of
/// sound decides; a cut that only one of them has stays if something changes in the other one too.
fn cut_repeats_alike(bars: &[Bar], change: &[f32], bounds: &mut Vec<usize>) {
    let mut settled = vec![false; bars.len()];
    for p in passages(bars) {
        let (first, again) = (p.from..p.from + p.bars, p.from + p.later..p.from + p.later + p.bars);
        if settled[first.clone()].contains(&true) || settled[again.clone()].contains(&true) {
            continue;
        }
        settled[first].fill(true);
        settled[again.clone()].fill(true);

        // All cuts as bars of the second time. Only well inside the passage does a missing one mean anything.
        let reach = again.start.saturating_sub(REACH - 1)..again.end + 1 - REACH;
        let inside = again.start + REACH..reach.end;
        let mut cuts: Vec<usize> =
            bounds.iter().flat_map(|&b| [b, b + p.later]).filter(|b| reach.contains(b)).collect();
        cuts.sort();
        for near in cuts.chunk_by(|a, b| b - a < REACH) {
            if near.len() == 1 && !inside.contains(&near[0]) {
                continue;
            }
            let clear = |at: usize| clearness(bars, at) + clearness(bars, at - p.later);
            let valid = near.iter().copied().filter(|&at| at >= p.later);
            let Some(at) = valid.max_by(|&a, &b| clear(a).total_cmp(&clear(b))) else { continue };
            bounds.retain(|b| !near.contains(b) && !near.contains(&(b + p.later)));
            if near.len() > 1 || change[at].min(change[at - p.later]) > SECTION_COST {
                bounds.extend([at - p.later, at]);
            }
        }
        bounds.sort();
        bounds.dedup();
    }
}

/// How far apart the bars before and after a bar line sound; the song's own beginning is as clear as can be.
fn clearness(bars: &[Bar], at: usize) -> f32 {
    if at == 0 {
        return f32::INFINITY;
    }
    apart(&sound(&bars[at.saturating_sub(REACH)..at]), &sound(&bars[at..(at + REACH).min(bars.len())]))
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
    let change = |at: usize| {
        if at == 0 {
            return 0.0;
        }
        let (before, after) = (&bars[at.saturating_sub(REACH)..at], &bars[at..(at + REACH).min(n)]);
        let chords_since = |lag: usize| {
            let pairs: Vec<f32> =
                (at.max(lag)..(at + REACH).min(n)).map(|b| 1.0 - dot(&bars[b - lag].chords, &bars[b].chords)).collect();
            mean(&pairs).clamp(0.0, 1.0)
        };
        let mut chords = chords_since(REACH);
        if at >= 2 * REACH {
            chords = chords.min(chords_since(2 * REACH));
        }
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
                let weight = |o: usize| if o + 1 == s { SOUND_BESIDE } else { SOUND };
                let matches = members.iter().map(|&o| match_of(section(o), section(s), weight(o)));
                (g, matches.sum::<f32>() / members.len() as f32)
            })
            .filter(|&(_, m)| m >= SAME_PART)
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
                && match_of(section(a), section(b), SOUND) >= SAME_BETWEEN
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
        let Some(verse) = kinds.iter().position(|&k| k == Some(Kind::Verse)) else { return };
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

/// How well the chords of two sections match bar by bar, less `weight` for each step between their sounds: 1 the
/// same, around 0 unrelated. A much shorter one has to match all the way when it is played over and over.
fn match_of(a: &[Bar], b: &[Bar], weight: f32) -> f32 {
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    let much_shorter = 2 * short.len() < long.len();
    let round = if much_shorter { short.len() / REACH * REACH } else { short.len() };
    if round == 0 {
        return 0.0;
    }
    let compared = if much_shorter { long.len() } else { round };
    let pairs = long[..compared].iter().zip(short[..round].iter().cycle());
    let chords = pairs.map(|(a, b)| dot(&a.chords, &b.chords)).sum::<f32>() / compared as f32;
    chords - weight * apart(&sound(a), &sound(b))
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Intro,
    Verse,
    Chorus,
    Outro,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Intro => "Intro",
            Kind::Verse => "Verse",
            Kind::Chorus => "Chorus",
            Kind::Outro => "Outro",
        }
    }
}

/// What each group is, as far as that can be told: the rest are bridges.
fn kinds(bars: &[Bar], bounds: &[usize], groups: &[usize]) -> Vec<Option<Kind>> {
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
    let mut kinds = vec![None; count];
    // Groups count in the order they first come: of two equally loud ones, the later is the chorus.
    let returning: Vec<usize> = (0..count).filter(|&g| times(g) > 1).collect();
    if returning.len() > 1 {
        let most = returning.iter().map(|&g| loudness(g)).fold(f32::MIN, f32::max);
        let chorus = returning.iter().rev().copied().find(|&g| loudness(g) > most - 0.1);
        if let Some(g) = chorus {
            kinds[g] = Some(Kind::Chorus);
        }
    }
    let (first, last) = (groups[0], groups[groups.len() - 1]);
    if count > 1 && times(first) == 1 {
        kinds[first] = Some(Kind::Intro);
    }
    if last != first && times(last) == 1 {
        kinds[last] = Some(Kind::Outro);
    }
    let verse = returning.iter().copied().find(|&g| kinds[g].is_none());
    if let Some(g) = verse.or_else(|| (0..count).find(|&g| kinds[g].is_none())) {
        kinds[g] = Some(Kind::Verse);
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
                return kind.name().into();
            }
            bridges += 1;
            if bridges == 1 { "Bridge".into() } else { format!("Bridge {bridges}") }
        })
        .collect();
    groups.iter().map(|&g| names[g].clone()).collect()
}
