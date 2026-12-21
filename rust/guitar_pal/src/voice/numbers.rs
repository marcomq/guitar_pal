//! Numbers and time signatures in words, German and English: "hundertdreißig", "one hundred and thirty", "3/4".

/// The longest number that ends at `words[end]` ("one hundred and thirty", "hundert dreißig", "130").
pub(super) fn number_ending_at(words: &[String], end: usize) -> Option<u32> {
    (end.saturating_sub(4)..=end).find_map(|start| number_of(&words[start..=end]))
}

pub(super) fn number_starting_at(words: &[String], start: usize) -> Option<u32> {
    (1..=5).rev().find_map(|len| words.get(start..start + len).and_then(number_of))
}

/// `words` as exactly one number: [one..nine] hundred [and] [tens] [ones], or a single number word.
fn number_of(words: &[String]) -> Option<u32> {
    let value = |w: &String| match number(w) {
        Some(Num::Value(v)) => Some(v),
        _ => None,
    };
    let mut rest = words;
    let mut total = 0;
    if let Some(h) = words.iter().position(|w| matches!(number(w), Some(Num::Hundred))) {
        total = match &words[..h] {
            [] => 100,
            [m] => value(m).filter(|m| (1..10).contains(m))? * 100,
            _ => return None,
        };
        rest = &words[h + 1..];
        if rest.first().is_some_and(|w| is_joiner(w)) {
            rest = &rest[1..];
        }
    }
    let below_hundred = match rest {
        [] if total > 0 => 0,
        [w] => value(w)?,
        [tens, ones] => {
            let (t, o) = (value(tens)?, value(ones)?);
            if t >= 20 && t % 10 == 0 && t < 100 && (1..10).contains(&o) { t + o } else { return None }
        }
        _ => return None,
    };
    if total > 0 && below_hundred >= 100 {
        return None;
    }
    Some(total + below_hundred)
}

fn is_joiner(w: &str) -> bool {
    w == "and" || w == "und"
}

enum Num {
    Value(u32),
    Hundred,
}

const ONES_EN: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS_EN: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
const ONES_DE: [&str; 20] = [
    "null",
    "eins",
    "zwei",
    "drei",
    "vier",
    "fünf",
    "sechs",
    "sieben",
    "acht",
    "neun",
    "zehn",
    "elf",
    "zwölf",
    "dreizehn",
    "vierzehn",
    "fünfzehn",
    "sechzehn",
    "siebzehn",
    "achtzehn",
    "neunzehn",
];
const TENS_DE: [&str; 10] =
    ["", "", "zwanzig", "dreißig", "vierzig", "fünfzig", "sechzig", "siebzig", "achtzig", "neunzig"];

fn number(w: &str) -> Option<Num> {
    if let Ok(v) = w.parse() {
        return Some(Num::Value(v));
    }
    if w == "hundred" || w == "hundert" {
        return Some(Num::Hundred);
    }
    let pos = |list: &[&str], w: &str| list.iter().position(|x| *x == w).map(|v| v as u32);
    if let Some(v) = pos(&ONES_EN, w).or_else(|| pos(&TENS_EN[2..], w).map(|t| (t + 2) * 10)) {
        return Some(Num::Value(v));
    }
    german(w).map(Num::Value)
}

/// German numbers are one word: "hundertdreißig", "einhundertfünfundzwanzig", "neunzig", "ein".
fn german(w: &str) -> Option<u32> {
    if let Some((left, right)) = w.split_once("hundert") {
        let h = match left {
            "" | "ein" => 1,
            l => german(l).filter(|&v| v < 10)?,
        };
        let rest = if right.is_empty() { 0 } else { german(right.trim_start_matches("und"))? };
        return Some(h * 100 + rest);
    }
    let pos = |list: &[&str], w: &str| list.iter().position(|x| *x == w).map(|v| v as u32);
    if w == "ein" || w == "eine" {
        return Some(1);
    }
    if let Some(v) = pos(&ONES_DE, w).or_else(|| pos(&TENS_DE, w).filter(|&t| t >= 2).map(|t| t * 10)) {
        return Some(v);
    }
    let (one, ten) = w.split_once("und")?;
    let one = if one == "ein" { 1 } else { pos(&ONES_DE[1..10], one)? + 1 };
    Some(pos(&TENS_DE, ten).filter(|&t| t >= 2)? * 10 + one)
}

/// "3/4", "6/8", "dreiviertel", "drei viertel", "three four", "waltz": the beats of a bar.
pub(super) fn meter(w: &str, next: Option<&str>) -> Option<u32> {
    let beats = |n: u32| (1..=16).contains(&n).then_some(n);
    if let Some((n, d)) = w.split_once('/') {
        let (n, d) = (n.parse().ok()?, d.parse::<u32>().ok()?);
        return matches!(d, 2 | 4 | 8 | 16).then(|| beats(n)).flatten();
    }
    if w == "walzer" || w == "waltz" {
        return Some(3);
    }
    for unit in ["viertel", "achtel"] {
        if let Some(n) = w.strip_suffix(unit).filter(|n| !n.is_empty()) {
            return german(n).and_then(beats);
        }
    }
    let value = |w: &str| match number(w) {
        Some(Num::Value(v)) => Some(v),
        _ => None,
    };
    match next {
        Some("viertel" | "achtel" | "four" | "eight") if w.parse::<u32>().is_err() => value(w).and_then(beats),
        _ => None,
    }
}
