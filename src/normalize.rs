//! Tokenizing, ORP and pause detection: turns runs of prose into [`Word`]s.
//!
//! Parsers hand each run of same-styled text to [`words`]. Punctuation stays
//! attached to its word, because the reader shows it and timing depends on it.

use unicode_segmentation::UnicodeSegmentation;

use crate::model::{InlineStyle, Pause, Word};

/// Words longer than this many graphemes are split when
/// [`NormalizeOptions::split_long_words`] is on.
pub const LONG_WORD_GRAPHEMES: usize = 13;

/// Longest chunk, in graphemes, when a long word without hyphens is split.
const MAX_CHUNK: usize = 10;

#[derive(Debug, Clone, Copy, Default)]
pub struct NormalizeOptions {
    /// Split hyphenated and very long words into chunks with a trailing
    /// hyphen. Off by default (spec › Rules).
    pub split_long_words: bool,
}

/// Turns a run of prose in one inline style into words.
///
/// A dash standing alone (`word — word`) is not shown; it gives the word
/// before it a `Clause` pause instead. A lone dash at the very start of the
/// run has no word to attach to and is dropped.
pub fn words(text: &str, style: InlineStyle, opts: &NormalizeOptions) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    for token in tokenize(text) {
        if is_dash(token) {
            if let Some(prev) = out.last_mut() {
                prev.pause = prev.pause.max(Pause::Clause);
            }
            continue;
        }
        // Inline code is shown exactly as written.
        if style.code {
            out.push(word(token.to_owned(), Pause::None, style));
            continue;
        }
        let pieces = if opts.split_long_words {
            split_long(token)
        } else {
            vec![token.to_owned()]
        };
        let last = pieces.len() - 1;
        for (i, piece) in pieces.into_iter().enumerate() {
            let p = if i == last { pause(token) } else { Pause::None };
            out.push(word(piece, p, style));
        }
    }
    out
}

fn word(text: String, pause: Pause, style: InlineStyle) -> Word {
    Word {
        orp: orp(&text),
        text,
        pause,
        style,
    }
}

/// Splits prose into tokens on whitespace, keeping punctuation attached.
///
/// Contractions, URLs and numbers like `3.14` stay whole. No-break spaces
/// (U+00A0, U+202F) do not split, so `10 km` written with one stays together.
/// A word joined to the next by an em dash (`this—that`) is split after the
/// dash.
pub fn tokenize(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_whitespace() && c != '\u{a0}' && c != '\u{202f}')
        .filter(|t| !t.is_empty())
        .flat_map(|t| -> Vec<&str> {
            if is_url(t) {
                vec![t]
            } else {
                t.split_inclusive('—').collect()
            }
        })
        .collect()
}

fn is_url(token: &str) -> bool {
    token.contains("://") || token.starts_with("www.")
}

fn is_dash(token: &str) -> bool {
    token.chars().all(|c| matches!(c, '—' | '–' | '-'))
}

fn is_letter(grapheme: &str) -> bool {
    grapheme.chars().next().is_some_and(char::is_alphanumeric)
}

/// Number of letters (alphanumeric graphemes) in a word, as used for ORP
/// and word-length timing.
pub fn letter_count(word: &str) -> usize {
    word.graphemes(true).filter(|g| is_letter(g)).count()
}

fn grapheme_count(token: &str) -> usize {
    token.graphemes(true).count()
}

/// Which letter is the pivot, given how many letters the word has
/// (spec › ORP).
pub fn pivot_rank(letters: usize) -> usize {
    match letters {
        0 | 1 => 0,
        2..=5 => 1,
        6..=9 => 2,
        10..=13 => 3,
        _ => 4,
    }
}

/// Grapheme index into `word` of its pivot letter.
///
/// Only alphanumeric graphemes count as letters, so punctuation anywhere in
/// the word is skipped: `"Hello,` pivots on `e`, at index 2. A word with no
/// letters pivots on its first grapheme.
pub fn orp(word: &str) -> usize {
    let letters: Vec<usize> = word
        .graphemes(true)
        .enumerate()
        .filter(|(_, g)| is_letter(g))
        .map(|(i, _)| i)
        .collect();
    letters.get(pivot_rank(letters.len())).copied().unwrap_or(0)
}

const OPENERS: &[char] = &['"', '\'', '“', '‘', '«', '‹', '(', '[', '{'];
const CLOSERS: &[char] = &['"', '\'', '”', '’', '»', '›', ')', ']', '}'];

/// Abbreviations whose final full stop does not end a sentence. `etc.` is
/// left out because it often does end one.
const ABBREVIATIONS: &[&str] = &["mr.", "mrs.", "ms.", "dr.", "vs.", "e.g.", "i.e.", "cf."];

/// Pause after a word, from its final punctuation once trailing closing
/// quotes and brackets are stripped.
pub fn pause(word: &str) -> Pause {
    let core = word.trim_end_matches(CLOSERS);
    let bare = core.trim_start_matches(OPENERS);
    if ABBREVIATIONS.iter().any(|a| bare.eq_ignore_ascii_case(a)) {
        return Pause::None;
    }
    match core.chars().last() {
        Some(',') => Pause::Comma,
        Some(';' | ':' | '—' | '–') => Pause::Clause,
        Some('.' | '!' | '?' | '…') => Pause::Sentence,
        _ => Pause::None,
    }
}

/// Splits a word with more than [`LONG_WORD_GRAPHEMES`] graphemes: at its
/// hyphens if it has any, otherwise into balanced chunks of at most
/// [`MAX_CHUNK`] graphemes. Every piece but the last ends with a hyphen.
/// URLs are never split.
fn split_long(token: &str) -> Vec<String> {
    if grapheme_count(token) <= LONG_WORD_GRAPHEMES || is_url(token) {
        return vec![token.to_owned()];
    }
    let inner = token.trim_matches('-');
    if inner.contains('-') {
        return token
            .split_inclusive('-')
            .flat_map(|part| {
                if grapheme_count(part) > LONG_WORD_GRAPHEMES {
                    chunk(part)
                } else {
                    vec![part.to_owned()]
                }
            })
            .collect();
    }
    chunk(token)
}

fn chunk(token: &str) -> Vec<String> {
    let graphemes: Vec<&str> = token.graphemes(true).collect();
    let n = graphemes.len().div_ceil(MAX_CHUNK);
    let (base, extra) = (graphemes.len() / n, graphemes.len() % n);
    let mut pieces = Vec::with_capacity(n);
    let mut start = 0;
    for i in 0..n {
        let len = base + usize::from(i < extra);
        let mut piece = graphemes[start..start + len].concat();
        start += len;
        if i + 1 < n && !piece.ends_with('-') {
            piece.push('-');
        }
        pieces.push(piece);
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(words: &[Word]) -> Vec<&str> {
        words.iter().map(|w| w.text.as_str()).collect()
    }

    fn plain(text: &str) -> Vec<Word> {
        words(text, InlineStyle::default(), &NormalizeOptions::default())
    }

    fn split(text: &str) -> Vec<Word> {
        let opts = NormalizeOptions {
            split_long_words: true,
        };
        words(text, InlineStyle::default(), &opts)
    }

    #[test]
    fn pivot_rank_follows_the_spec_table() {
        let cases = [
            (1, 0),
            (2, 1),
            (5, 1),
            (6, 2),
            (9, 2),
            (10, 3),
            (13, 3),
            (14, 4),
            (30, 4),
        ];
        for (letters, rank) in cases {
            assert_eq!(pivot_rank(letters), rank, "{letters} letters");
        }
    }

    #[test]
    fn orp_skips_punctuation() {
        assert_eq!(orp("a"), 0);
        assert_eq!(orp("Hello"), 1);
        assert_eq!(orp("\"Hello,"), 2);
        assert_eq!(orp("(reading)."), 3);
        // don't: letters d o n t, pivot is the 2nd letter.
        assert_eq!(orp("don't"), 1);
        // 3.14: letters 3 1 4, pivot `1` at grapheme 2.
        assert_eq!(orp("3.14"), 2);
    }

    #[test]
    fn orp_counts_graphemes_not_chars() {
        // `i` + combining diaeresis is one grapheme: n a ï v e.
        assert_eq!(orp("nai\u{308}ve"), 1);
        assert_eq!(orp("日本語"), 1);
        // No letters at all.
        assert_eq!(orp("👍"), 0);
        assert_eq!(orp("..."), 0);
    }

    #[test]
    fn tokenize_keeps_contractions_urls_and_numbers_whole() {
        assert_eq!(
            tokenize("Don't  stop:\tpi is 3.14, see https://x.org/a?b=1."),
            [
                "Don't",
                "stop:",
                "pi",
                "is",
                "3.14,",
                "see",
                "https://x.org/a?b=1."
            ]
        );
    }

    #[test]
    fn tokenize_respects_no_break_spaces() {
        assert_eq!(
            tokenize("ran 10\u{a0}km today"),
            ["ran", "10\u{a0}km", "today"]
        );
    }

    #[test]
    fn tokenize_splits_after_joining_em_dash() {
        assert_eq!(tokenize("this—that"), ["this—", "that"]);
        assert_eq!(
            tokenize("https://x.org/a—b"),
            ["https://x.org/a—b"],
            "URLs are not split"
        );
    }

    #[test]
    fn pause_from_final_punctuation() {
        let cases = [
            ("word", Pause::None),
            ("Hello,", Pause::Comma),
            ("first;", Pause::Clause),
            ("follows:", Pause::Clause),
            ("this—", Pause::Clause),
            ("end.", Pause::Sentence),
            ("Really?!", Pause::Sentence),
            ("wait…", Pause::Sentence),
            ("3.14", Pause::None),
        ];
        for (word, expected) in cases {
            assert_eq!(pause(word), expected, "{word}");
        }
    }

    #[test]
    fn pause_ignores_closing_quotes_and_brackets() {
        assert_eq!(pause("end.\""), Pause::Sentence);
        assert_eq!(pause("above)."), Pause::Sentence);
        assert_eq!(pause("(see above.)"), Pause::Sentence);
        assert_eq!(pause("so,”"), Pause::Comma);
    }

    #[test]
    fn pause_ignores_abbreviations() {
        assert_eq!(pause("e.g."), Pause::None);
        assert_eq!(pause("(i.e."), Pause::None);
        assert_eq!(pause("Dr."), Pause::None);
        assert_eq!(pause("e.g.,"), Pause::Comma);
        assert_eq!(pause("etc."), Pause::Sentence);
    }

    #[test]
    fn words_builds_orp_and_pause() {
        let w = plain("\"Hello, world.\"");
        assert_eq!(texts(&w), ["\"Hello,", "world.\""]);
        assert_eq!((w[0].orp, w[0].pause), (2, Pause::Comma));
        assert_eq!((w[1].orp, w[1].pause), (1, Pause::Sentence));
    }

    #[test]
    fn spaced_dash_becomes_a_clause_pause() {
        let w = plain("one — two – three - four");
        assert_eq!(texts(&w), ["one", "two", "three", "four"]);
        assert_eq!(w[0].pause, Pause::Clause);
        assert_eq!(w[1].pause, Pause::Clause);
        assert_eq!(w[2].pause, Pause::Clause);
        assert_eq!(w[3].pause, Pause::None);
        // A stronger pause is kept.
        assert_eq!(plain("end. — next")[0].pause, Pause::Sentence);
        // Nothing to attach to.
        assert_eq!(texts(&plain("— start")), ["start"]);
    }

    #[test]
    fn inline_code_is_kept_as_written() {
        let style = InlineStyle {
            code: true,
            ..InlineStyle::default()
        };
        let opts = NormalizeOptions {
            split_long_words: true,
        };
        let w = words("std::collections::HashMap.", style, &opts);
        assert_eq!(texts(&w), ["std::collections::HashMap."]);
        assert_eq!(w[0].pause, Pause::None);
        assert!(w[0].style.code);
    }

    #[test]
    fn long_words_are_not_split_by_default() {
        assert_eq!(
            texts(&plain("internationalization")),
            ["internationalization"]
        );
    }

    #[test]
    fn long_words_split_into_balanced_chunks() {
        let w = split("internationalization.");
        assert_eq!(texts(&w), ["interna-", "tionali-", "zation."]);
        assert_eq!(w[0].pause, Pause::None);
        assert_eq!(w[2].pause, Pause::Sentence);
        assert_eq!(w[2].orp, orp("zation."));
    }

    #[test]
    fn hyphenated_long_words_split_at_hyphens() {
        assert_eq!(
            texts(&split("state-of-the-art,")),
            ["state-", "of-", "the-", "art,"]
        );
        // 13 graphemes or fewer: left alone.
        assert_eq!(texts(&split("well-known")), ["well-known"]);
        assert_eq!(
            texts(&split("https://example.org/a-very-long-path")).len(),
            1
        );
    }
}
