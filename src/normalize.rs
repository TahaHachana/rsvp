//! Tokenizing, ORP and pause detection: turns runs of prose into [`Word`]s.
//!
//! Parsers hand each run of same-styled text to [`words`], or a whole
//! paragraph with a style lookup to [`words_with`]. Punctuation stays
//! attached to its word, because the reader shows it and timing depends on it.

use std::borrow::Cow;

use unicode_segmentation::UnicodeSegmentation;

use crate::model::{BreakKind, InlineStyle, Pause, Unit, Word};

/// Words longer than this many graphemes are split when
/// [`NormalizeOptions::split_long_words`] is on.
pub const LONG_WORD_GRAPHEMES: usize = 13;

/// Longest chunk, in graphemes, when a long word without hyphens is split.
const MAX_CHUNK: usize = 10;

/// Options for the normalizer and parsers that change the units produced.
#[derive(Debug, Clone, Copy)]
pub struct NormalizeOptions {
    /// Split hyphenated and very long words into chunks with a trailing
    /// hyphen. Off by default (spec › Rules).
    pub split_long_words: bool,
    /// PDF only: detect code blocks and headings from fonts. On by default;
    /// `--no-detect` turns it off.
    pub detect_structure: bool,
}

impl Default for NormalizeOptions {
    fn default() -> Self {
        Self {
            split_long_words: false,
            detect_structure: true,
        }
    }
}

/// Turns a run of prose in one inline style into words.
///
/// A dash standing alone (`word — word`) is not shown; it gives the word
/// before it a `Clause` pause instead. A lone dash at the very start of the
/// run has no word to attach to and is dropped.
pub fn words(text: &str, style: InlineStyle, opts: &NormalizeOptions) -> Vec<Word> {
    words_with(text, |_| style, opts)
}

/// Like [`words`], for text whose style varies: `style_at` gives the style
/// at a byte offset into `text`.
///
/// Styles can change inside a token, as in `**bold**,` where the comma is
/// plain. A word takes the style at its first letter. Inline code is shown
/// exactly as written; its pause comes only from punctuation after the code,
/// so `` `foo`, `` pauses for the comma but `` `a.b.` `` does not pause.
pub fn words_with(
    text: &str,
    style_at: impl Fn(usize) -> InlineStyle,
    opts: &NormalizeOptions,
) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    for token in tokenize_with(text, |i| style_at(i).code) {
        // `token` is a slice of `text`, so this is its byte offset.
        let start = token.as_ptr() as usize - text.as_ptr() as usize;
        let first_letter = token
            .char_indices()
            .find(|(_, c)| c.is_alphanumeric())
            .map_or(0, |(i, _)| i);
        let style = style_at(start + first_letter);
        if is_dash(token) && !style.code {
            if let Some(prev) = out.last_mut() {
                prev.pause = prev.pause.max(Pause::Clause);
            }
            continue;
        }
        if style.code {
            let last = token.char_indices().last().map_or(0, |(i, _)| i);
            let p = if style_at(start + last).code {
                Pause::None
            } else {
                pause(token)
            };
            out.push(word(token.to_owned(), p, style));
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

/// Where sentences and paragraphs start, and every heading: unit indices
/// in ascending order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Index {
    pub sentences: Vec<usize>,
    pub paragraphs: Vec<usize>,
    /// `(unit index, level, text)`.
    pub headings: Vec<(usize, u8, String)>,
}

/// Builds the document index in one pass.
///
/// - A paragraph starts at the first word after a paragraph or section break
///   (or at the start), and at every heading, block and list-item cue.
/// - A sentence starts at every paragraph start and at the word after a
///   word that ends a sentence. A list item's sentence starts at its cue.
/// - Quote markers are ignored: they neither start nor end anything.
pub fn build_index(units: &[Unit]) -> Index {
    let mut index = Index::default();
    let mut new_paragraph = true;
    let mut new_sentence = true;
    for (i, unit) in units.iter().enumerate() {
        match unit {
            Unit::Break(BreakKind::Paragraph | BreakKind::Section) => {
                new_paragraph = true;
                new_sentence = true;
            }
            Unit::Break(BreakKind::QuoteStart | BreakKind::QuoteEnd) => {}
            Unit::Break(BreakKind::ListItem) => {
                index.paragraphs.push(i);
                index.sentences.push(i);
                new_paragraph = false;
                new_sentence = false;
            }
            Unit::Heading { level, text } => {
                index.paragraphs.push(i);
                index.sentences.push(i);
                index.headings.push((i, *level, text.clone()));
                new_paragraph = true;
                new_sentence = true;
            }
            Unit::Block(_) => {
                index.paragraphs.push(i);
                index.sentences.push(i);
                new_paragraph = true;
                new_sentence = true;
            }
            Unit::Word(word) => {
                if new_paragraph {
                    index.paragraphs.push(i);
                }
                if new_sentence {
                    index.sentences.push(i);
                }
                new_paragraph = false;
                new_sentence = word.pause == Pause::Sentence;
            }
        }
    }
    index
}

/// Seeking back through `starts` from `pos`: the start of the span `pos` is
/// in if `pos` is past it, otherwise the start before. Like a media
/// player's back button, pressing twice goes one further.
pub fn seek_back(starts: &[usize], pos: usize) -> Option<usize> {
    let at_or_before = starts.partition_point(|&s| s <= pos);
    let current = at_or_before.checked_sub(1)?;
    if starts[current] < pos {
        Some(starts[current])
    } else {
        current.checked_sub(1).map(|i| starts[i])
    }
}

/// Seeking forward through `starts` from `pos`: the first start after it.
pub fn seek_forward(starts: &[usize], pos: usize) -> Option<usize> {
    starts.get(starts.partition_point(|&s| s <= pos)).copied()
}

/// Whether `c` is a control character that is not whitespace, such as BEL
/// (U+0007) or ESC (U+001B). These are dropped from all input: they have
/// no glyph, and printed raw they could upset the terminal. Whitespace
/// controls (tab, line feed, carriage return, form feed, …) are kept,
/// because they separate words and lines.
pub fn is_stray_control(c: char) -> bool {
    c.is_control() && !c.is_whitespace()
}

/// `text` without stray control characters (see [`is_stray_control`]).
/// Borrows when there is nothing to drop.
pub fn strip_controls(text: &str) -> Cow<'_, str> {
    if text.contains(is_stray_control) {
        Cow::Owned(text.chars().filter(|&c| !is_stray_control(c)).collect())
    } else {
        Cow::Borrowed(text)
    }
}

/// Splits prose into tokens on whitespace, keeping punctuation attached.
///
/// Contractions, URLs and numbers like `3.14` stay whole. No-break spaces
/// (U+00A0, U+202F) do not split, so `10 km` written with one stays together.
/// A word joined to the next by an em dash (`this—that`) is split after the
/// dash.
pub fn tokenize(text: &str) -> Vec<&str> {
    tokenize_with(text, |_| false)
}

/// Like [`tokenize`], but an em dash for which `in_code` (given its byte
/// offset into `text`) is true does not split: inline code is kept as
/// written.
fn tokenize_with(text: &str, in_code: impl Fn(usize) -> bool) -> Vec<&str> {
    let mut out = Vec::new();
    for token in text
        .split(|c: char| c.is_whitespace() && c != '\u{a0}' && c != '\u{202f}')
        .filter(|t| !t.is_empty())
    {
        if is_url(token) {
            out.push(token);
            continue;
        }
        let base = token.as_ptr() as usize - text.as_ptr() as usize;
        let mut start = 0;
        for (i, c) in token.char_indices() {
            if c == '—' && !in_code(base + i) {
                let end = i + c.len_utf8();
                out.push(&token[start..end]);
                start = end;
            }
        }
        if start < token.len() {
            out.push(&token[start..]);
        }
    }
    out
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
            ..NormalizeOptions::default()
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
            ..NormalizeOptions::default()
        };
        let w = words("std::collections::HashMap.", style, &opts);
        assert_eq!(texts(&w), ["std::collections::HashMap."]);
        assert_eq!(w[0].pause, Pause::None);
        assert!(w[0].style.code);
    }

    #[test]
    fn words_with_takes_style_from_the_first_letter() {
        let bold = InlineStyle {
            bold: true,
            ..InlineStyle::default()
        };
        // "(bold)," where only `bold` is bold.
        let text = "(bold), plain";
        let w = words_with(
            text,
            |i| {
                if (1..5).contains(&i) {
                    bold
                } else {
                    InlineStyle::default()
                }
            },
            &NormalizeOptions::default(),
        );
        assert_eq!(texts(&w), ["(bold),", "plain"]);
        assert!(w[0].style.bold);
        assert_eq!(w[0].pause, Pause::Comma);
        assert!(!w[1].style.bold);
    }

    #[test]
    fn words_with_code_pauses_only_after_the_code() {
        let code = InlineStyle {
            code: true,
            ..InlineStyle::default()
        };
        let opts = NormalizeOptions::default();
        // "a.b. x.y," with `a.b.` and `x.y` as code.
        let text = "a.b. x.y,";
        let w = words_with(
            text,
            |i| {
                if i < 4 || (5..8).contains(&i) {
                    code
                } else {
                    InlineStyle::default()
                }
            },
            &opts,
        );
        assert_eq!(texts(&w), ["a.b.", "x.y,"]);
        assert_eq!(w[0].pause, Pause::None, "the dot is part of the code");
        assert_eq!(w[1].pause, Pause::Comma, "the comma follows the code");
        assert!(w[0].style.code && w[1].style.code);
    }

    #[test]
    fn stray_controls_are_stripped_but_whitespace_kept() {
        assert_eq!(strip_controls("\u{7}How Fun"), "How Fun");
        assert_eq!(strip_controls("a\u{1b}[31mb\u{7f}c\u{9b}d"), "a[31mbcd");
        let kept = "tab\there\nline\r\nfeed\u{c}page\u{85}nel";
        assert!(matches!(strip_controls(kept), Cow::Borrowed(s) if s == kept));
        // Format characters such as a zero-width joiner are not controls.
        assert_eq!(strip_controls("a\u{200d}b"), "a\u{200d}b");
    }

    #[test]
    fn lone_dashes_in_code_are_kept() {
        let code = InlineStyle {
            code: true,
            ..InlineStyle::default()
        };
        let w = words("a - b -- c", code, &NormalizeOptions::default());
        assert_eq!(texts(&w), ["a", "-", "b", "--", "c"]);
        assert!(w.iter().all(|w| w.style.code && w.pause == Pause::None));
    }

    #[test]
    fn em_dash_in_code_does_not_split() {
        let code = InlineStyle {
            code: true,
            ..InlineStyle::default()
        };
        // "x—a—b—y" with only `a—b` as code: the dashes either side split.
        let text = "x—a—b—y";
        let code_range = 4..9; // `a—b`
        let w = words_with(
            text,
            |i| {
                if code_range.contains(&i) {
                    code
                } else {
                    InlineStyle::default()
                }
            },
            &NormalizeOptions::default(),
        );
        assert_eq!(texts(&w), ["x—", "a—b—", "y"]);
        assert!(!w[0].style.code && w[1].style.code && !w[2].style.code);
    }

    #[test]
    fn prose_dash_next_to_code_is_still_dropped() {
        let code = InlineStyle {
            code: true,
            ..InlineStyle::default()
        };
        // "go - x" with only `x` as code.
        let w = words_with(
            "go - x",
            |i| if i == 5 { code } else { InlineStyle::default() },
            &NormalizeOptions::default(),
        );
        assert_eq!(texts(&w), ["go", "x"]);
        assert_eq!(w[0].pause, Pause::Clause);
    }

    fn md(text: &str) -> Vec<Unit> {
        crate::parse::markdown::units(text, &NormalizeOptions::default())
    }

    #[test]
    fn index_sentences_and_paragraphs() {
        // 0 One 1 two. 2 Three 3 ¶ 4 Four. 5 Five
        let units =
            crate::parse::text::units("One two. Three\n\nFour. Five", &NormalizeOptions::default());
        let index = build_index(&units);
        assert_eq!(index.paragraphs, [0, 4]);
        assert_eq!(index.sentences, [0, 2, 4, 5]);
        assert!(index.headings.is_empty());
    }

    #[test]
    fn index_headings_blocks_lists_and_quotes() {
        let units =
            md("# Title\n\nText.\n\n- one\n- two. More\n\n> Quoted. Here\n\n```\ncode\n```\n\nEnd");
        let shape: Vec<String> = units
            .iter()
            .map(|u| match u {
                Unit::Word(w) => w.text.clone(),
                Unit::Heading { .. } => "H".into(),
                Unit::Block(_) => "B".into(),
                Unit::Break(BreakKind::ListItem) => "•".into(),
                Unit::Break(BreakKind::QuoteStart) => "<".into(),
                Unit::Break(BreakKind::QuoteEnd) => ">".into(),
                Unit::Break(_) => "¶".into(),
            })
            .collect();
        assert_eq!(
            shape,
            [
                "H", "¶", "Text.", "¶", "•", "one", "•", "two.", "More", "¶", "<", "Quoted.",
                "Here", ">", "¶", "B", "¶", "End"
            ]
        );
        let index = build_index(&units);
        assert_eq!(index.headings, [(0, 1, "Title".to_owned())]);
        assert_eq!(index.paragraphs, [0, 2, 4, 6, 11, 15, 17]);
        assert_eq!(index.sentences, [0, 2, 4, 6, 8, 11, 12, 15, 17]);
    }

    #[test]
    fn index_of_nothing() {
        assert_eq!(build_index(&[]), Index::default());
        assert_eq!(
            build_index(&[Unit::Break(BreakKind::Paragraph)]),
            Index::default()
        );
    }

    #[test]
    fn document_new_builds_the_index() {
        use crate::model::{Document, Format, SourceMeta};
        let units = crate::parse::text::units("A. B", &NormalizeOptions::default());
        let doc = Document::new(units, SourceMeta::new(None, Format::Text, b""));
        assert_eq!(doc.sentences, [0, 1]);
        assert_eq!(doc.paragraphs, [0]);
    }

    #[test]
    fn seek_back_goes_to_the_current_start_then_the_previous() {
        let starts = [0, 5, 9];
        assert_eq!(seek_back(&starts, 7), Some(5), "mid-span: its own start");
        assert_eq!(seek_back(&starts, 5), Some(0), "at a start: the one before");
        assert_eq!(seek_back(&starts, 12), Some(9));
        assert_eq!(seek_back(&starts, 0), None);
        assert_eq!(seek_back(&[3, 8], 1), None, "before the first start");
        assert_eq!(seek_back(&[], 4), None);
    }

    #[test]
    fn seek_forward_goes_to_the_next_start() {
        let starts = [0, 5, 9];
        assert_eq!(seek_forward(&starts, 0), Some(5));
        assert_eq!(seek_forward(&starts, 6), Some(9));
        assert_eq!(seek_forward(&starts, 9), None);
        assert_eq!(seek_forward(&[3], 0), Some(3));
        assert_eq!(seek_forward(&[], 0), None);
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
