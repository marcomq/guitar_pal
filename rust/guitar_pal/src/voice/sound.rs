//! Whether two words sound alike, for what the speech recognition misspells.

/// `word` as heard is `target`: the same, or alike as described at the top.
pub(super) fn sounds_like(word: &str, target: &str) -> bool {
    if word == target {
        return true;
    }
    let (w, t) = (word.chars().count(), target.chars().count());
    if w < 4 || t < 4 || !word.chars().all(char::is_alphabetic) || !target.chars().all(char::is_alphabetic) {
        return false;
    }
    let code = cologne(word);
    (code.len() >= 2 && code == cologne(target)) || (w >= 6 && t >= 6 && edits(word, target) <= 1)
}

/// The Kölner Phonetik code of a lower-case word: letters that sound alike in German get the same digit.
pub(super) fn cologne(word: &str) -> String {
    let c: Vec<char> = word.chars().collect();
    let mut raw = String::new();
    for (i, &ch) in c.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| c[j]);
        let next = c.get(i + 1).copied();
        let code = match ch {
            'a' | 'e' | 'i' | 'j' | 'o' | 'u' | 'y' | 'ä' | 'ö' | 'ü' => "0",
            'b' => "1",
            'p' if next == Some('h') => "3",
            'p' => "1",
            'd' | 't' if matches!(next, Some('c' | 's' | 'z' | 'ß')) => "8",
            'd' | 't' => "2",
            'f' | 'v' | 'w' => "3",
            'g' | 'k' | 'q' => "4",
            'c' if i == 0 && matches!(next, Some('a' | 'h' | 'k' | 'l' | 'o' | 'q' | 'r' | 'u' | 'x')) => "4",
            'c' if i > 0
                && matches!(next, Some('a' | 'h' | 'k' | 'o' | 'q' | 'u' | 'x'))
                && !matches!(prev, Some('s' | 'z')) =>
            {
                "4"
            }
            'c' | 's' | 'z' | 'ß' => "8",
            'x' if matches!(prev, Some('c' | 'k' | 'q')) => "8",
            'x' => "48",
            'l' => "5",
            'm' | 'n' => "6",
            'r' => "7",
            _ => "",
        };
        raw.push_str(code);
    }
    let mut out = String::new();
    for (i, d) in raw.chars().enumerate() {
        if out.ends_with(d) || (d == '0' && i > 0) {
            continue;
        }
        out.push(d);
    }
    out
}

/// Levenshtein distance.
pub(super) fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let next = (row[j + 1] + 1).min(row[j] + 1).min(diag + usize::from(ca != cb));
            diag = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}
