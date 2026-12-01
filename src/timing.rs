//! How long each unit stays on screen (spec › Timing).
//!
//! ```text
//! duration = base × length × (1 + punctuation + break) ÷ ramp
//! ```
//!
//! `base` is `60_000 / wpm` ms. The additive terms are summed before
//! multiplying, so they never compound.

use std::time::Duration;

use serde::Deserialize;

use crate::model::{BreakKind, Pause, Unit, Word};
use crate::normalize::letter_count;

/// Timing factors. Defaults follow the spec; the `[timing]` config table
/// overrides them (`ramp_words` is a top-level key).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Timing {
    /// Length factor for words of 1–3 letters.
    pub short_word: f64,
    /// Length factor for words of 8–11 letters.
    pub long_word: f64,
    /// Length factor for words of 12+ letters.
    pub very_long_word: f64,
    pub comma: f64,
    pub clause: f64,
    pub sentence: f64,
    /// Added to a word followed by a paragraph or section break.
    pub paragraph: f64,
    /// Multiplier on `base` for a heading unit.
    pub heading: f64,
    /// Multiplier on `base` for the `•` cue before a list item.
    pub list_item: f64,
    /// Words over which speed ramps from 0.5× to 1.0× after a resume.
    #[serde(skip)]
    pub ramp_words: usize,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            short_word: 0.9,
            long_word: 1.2,
            very_long_word: 1.5,
            comma: 0.5,
            clause: 0.75,
            sentence: 1.0,
            paragraph: 1.5,
            heading: 2.0,
            list_item: 0.5,
            ramp_words: 5,
        }
    }
}

/// The base interval for one word at `wpm`. A WPM of 0 is treated as 1.
pub fn base(wpm: u32) -> Duration {
    Duration::from_secs_f64(60.0 / f64::from(wpm.max(1)))
}

/// Speed multiplier for the `k`-th unit shown after a resume or seek
/// (k = 0 is the first): `0.5 + 0.5 × k / ramp_words`, then 1.0.
pub fn ramp_speed(k: usize, ramp_words: usize) -> f64 {
    if k >= ramp_words {
        1.0
    } else {
        0.5 + 0.5 * k as f64 / ramp_words as f64
    }
}

impl Timing {
    /// Length factor by letter count.
    pub fn length(&self, letters: usize) -> f64 {
        match letters {
            0..=3 => self.short_word,
            4..=7 => 1.0,
            8..=11 => self.long_word,
            _ => self.very_long_word,
        }
    }

    fn punctuation(&self, pause: Pause) -> f64 {
        match pause {
            Pause::None => 0.0,
            Pause::Comma => self.comma,
            Pause::Clause => self.clause,
            Pause::Sentence => self.sentence,
        }
    }

    /// Display time of a word, in units of `base`, before the ramp.
    /// `next` is the units after it, used to find a following break.
    pub fn word_factor(&self, word: &Word, next: &[Unit]) -> f64 {
        let brk = if breaks_after(next) {
            self.paragraph
        } else {
            0.0
        };
        self.length(letter_count(&word.text)) * (1.0 + self.punctuation(word.pause) + brk)
    }

    /// Display time of `units[i]` at `wpm`, where `ramp_k` counts the units
    /// shown since the last resume or seek.
    ///
    /// Returns `None` for blocks, whose timing depends on their policy, and
    /// `Some(Duration::ZERO)` for breaks that are never shown (paragraph,
    /// section and quote markers).
    pub fn duration(&self, units: &[Unit], i: usize, wpm: u32, ramp_k: usize) -> Option<Duration> {
        let factor = match units.get(i)? {
            Unit::Word(word) => self.word_factor(word, &units[i + 1..]),
            Unit::Heading { .. } => self.heading,
            Unit::Break(BreakKind::ListItem) => self.list_item,
            Unit::Break(_) => return Some(Duration::ZERO),
            Unit::Block(_) => return None,
        };
        let ramp = ramp_speed(ramp_k, self.ramp_words);
        Some(base(wpm).mul_f64(factor / ramp))
    }
}

/// Whether a paragraph or section break comes next, looking past quote
/// markers, which take no time and do not end a paragraph by themselves.
fn breaks_after(next: &[Unit]) -> bool {
    next.iter()
        .find(|u| !matches!(u, Unit::Break(BreakKind::QuoteStart | BreakKind::QuoteEnd)))
        .is_some_and(|u| matches!(u, Unit::Break(BreakKind::Paragraph | BreakKind::Section)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, InlineStyle};

    fn word(text: &str, pause: Pause) -> Unit {
        Unit::Word(Word {
            text: text.to_owned(),
            orp: 0,
            pause,
            style: InlineStyle::default(),
        })
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// Duration in units of base at full speed (past the ramp).
    fn factor(units: &[Unit], i: usize) -> f64 {
        let t = Timing::default();
        let d = t.duration(units, i, 300, t.ramp_words).unwrap();
        d.as_secs_f64() / base(300).as_secs_f64()
    }

    #[test]
    fn base_interval() {
        assert_eq!(base(300), Duration::from_millis(200));
        assert_eq!(base(600), Duration::from_millis(100));
        assert_eq!(base(0), Duration::from_secs(60));
    }

    #[test]
    fn length_factor_table() {
        let t = Timing::default();
        for (letters, expected) in [
            (1, 0.9),
            (3, 0.9),
            (4, 1.0),
            (7, 1.0),
            (8, 1.2),
            (11, 1.2),
            (12, 1.5),
            (20, 1.5),
        ] {
            assert!(approx(t.length(letters), expected), "{letters} letters");
        }
    }

    #[test]
    fn length_counts_letters_not_punctuation() {
        // "(quiet)" is 5 letters, not 7 characters.
        assert!(approx(factor(&[word("(quiet)", Pause::None)], 0), 1.0));
        // "don't": 4 letters.
        assert!(approx(factor(&[word("don't", Pause::None)], 0), 1.0));
    }

    #[test]
    fn punctuation_terms() {
        assert!(approx(factor(&[word("word,", Pause::Comma)], 0), 1.5));
        assert!(approx(factor(&[word("word;", Pause::Clause)], 0), 1.75));
        assert!(approx(factor(&[word("word.", Pause::Sentence)], 0), 2.0));
    }

    #[test]
    fn spec_example_sentence_before_paragraph() {
        // `sentence.` (8 letters) before a paragraph break: 1.2 × (1 + 1.0 + 1.5).
        let units = [
            word("sentence.", Pause::Sentence),
            Unit::Break(BreakKind::Paragraph),
            word("Next", Pause::None),
        ];
        assert!(approx(factor(&units, 0), 4.2));
    }

    #[test]
    fn break_term_looks_past_quote_markers() {
        let units = [
            word("ends.", Pause::Sentence),
            Unit::Break(BreakKind::QuoteEnd),
            Unit::Break(BreakKind::Paragraph),
        ];
        // 4 letters: 1.0 × (1 + 1.0 sentence + 1.5 paragraph).
        assert!(approx(factor(&units, 0), 3.5));
        // A quote marker alone is not a paragraph break.
        let units = [
            word("so", Pause::None),
            Unit::Break(BreakKind::QuoteStart),
            word("he", Pause::None),
        ];
        assert!(approx(factor(&units, 0), 0.9));
        // A list item cue is not a paragraph break either.
        let units = [
            word("list:", Pause::Clause),
            Unit::Break(BreakKind::ListItem),
        ];
        assert!(approx(factor(&units, 0), 1.0 * 1.75));
    }

    #[test]
    fn headings_and_list_items() {
        let heading = [Unit::Heading {
            level: 1,
            text: "A very long heading title".to_owned(),
        }];
        assert!(approx(factor(&heading, 0), 2.0));
        assert!(approx(factor(&[Unit::Break(BreakKind::ListItem)], 0), 0.5));
    }

    #[test]
    fn hidden_breaks_take_no_time_and_blocks_are_untimed() {
        let t = Timing::default();
        for kind in [
            BreakKind::Paragraph,
            BreakKind::Section,
            BreakKind::QuoteStart,
            BreakKind::QuoteEnd,
        ] {
            assert_eq!(
                t.duration(&[Unit::Break(kind)], 0, 300, 0),
                Some(Duration::ZERO)
            );
        }
        let block = Unit::Block(Block::Math {
            tex: "x".to_owned(),
            display: true,
        });
        assert_eq!(t.duration(&[block], 0, 300, 0), None);
        assert_eq!(t.duration(&[], 0, 300, 0), None, "out of range");
    }

    #[test]
    fn ramp_goes_from_half_to_full_speed() {
        let speeds: Vec<f64> = (0..7).map(|k| ramp_speed(k, 5)).collect();
        let expected = [0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 1.0];
        for (got, want) in speeds.iter().zip(expected) {
            assert!(approx(*got, want), "{speeds:?}");
        }
        assert!(approx(ramp_speed(0, 0), 1.0), "no ramp when ramp_words = 0");
    }

    #[test]
    fn ramp_stretches_duration() {
        let t = Timing::default();
        let units = [word("word", Pause::None)];
        assert_eq!(
            t.duration(&units, 0, 300, 0),
            Some(Duration::from_millis(400))
        );
        assert_eq!(
            t.duration(&units, 0, 300, 5),
            Some(Duration::from_millis(200))
        );
    }
}
