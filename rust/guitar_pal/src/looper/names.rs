//! The names of the slots.

use fx::looper::SLOTS;

pub const DEFAULT_NAMES: [&str; SLOTS] = ["Intro", "Verse", "Chorus", "Bridge", "Solo", "Outro", "Loop 7", "Loop 8"];
/// The names offered for a part; new parts get them in this order, without the intro: Verse, Chorus, ...
pub const PART_NAMES: [&str; 5] = ["Intro", "Verse", "Chorus", "Bridge", "Solo"];
/// Other words for a default name, lower case: German ones, and how Parakeet writes English ones said in German.
pub(crate) const SYNONYMS: [(&str, &str); 3] = [("strophe", "verse"), ("refrain", "chorus"), ("korus", "chorus")];

/// The names of the slots: found regardless of case and spaces around, with the German words for the defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct Slots {
    pub(super) names: [String; SLOTS],
}

impl Default for Slots {
    fn default() -> Self {
        Self { names: DEFAULT_NAMES.map(String::from) }
    }
}

/// Names compare as `Slots::find` does: case-insensitive, beyond ASCII too.
pub(super) fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Slots {
    pub fn names(&self) -> &[String; SLOTS] {
        &self.names
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        let name = name.trim().to_lowercase();
        let by = |n: &str| self.names.iter().position(|s| s.to_lowercase() == n);
        by(&name).or_else(|| SYNONYMS.iter().find(|s| s.0 == name).and_then(|s| by(s.1)))
    }

    /// `base`, else "base 2", "base 3", ...: the first that no other slot holding a loop has.
    pub fn numbered(&self, slot: usize, base: &str, bars: &[u32; SLOTS]) -> String {
        let held = |n: &str| (0..SLOTS).any(|s| s != slot && bars[s] > 0 && same(&self.names[s], n));
        (1..)
            .map(|k| if k == 1 { base.to_string() } else { format!("{base} {k}") })
            .find(|n| !held(n))
            .unwrap_or_default()
    }

    /// Names `slot`; an empty slot of that name takes the old name of `slot` instead.
    pub fn give(&mut self, slot: usize, name: &str) {
        let name = name.trim();
        if slot >= SLOTS || name.is_empty() {
            return;
        }
        if let Some(other) = (0..SLOTS).find(|&s| s != slot && same(&self.names[s], name)) {
            self.names[other] = self.names[slot].clone();
        }
        self.names[slot] = name.to_string();
    }

    /// `false` for a slot out of range, an empty name, or one another slot has.
    pub fn rename(&mut self, slot: usize, name: &str) -> bool {
        let name = name.trim();
        let taken = self.find(name).is_some_and(|s| s != slot);
        if slot >= SLOTS || name.is_empty() || taken {
            return false;
        }
        self.names[slot] = name.to_string();
        true
    }
}
