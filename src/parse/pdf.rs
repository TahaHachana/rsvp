//! PDF parser (spec › PDF heuristics). Built only with the `pdf` feature.
//!
//! PDFs have no semantic structure, so this works in two layers:
//!
//! 1. [`extract`] uses MuPDF to turn each page into [`Line`]s: text plus the
//!    position, font size, font name and monospace/bold flags of its first
//!    character. This is the only MuPDF-specific code.
//! 2. [`units`] turns lines into units with plain heuristics, so it can be
//!    tested with hand-made lines.
//!
//! Running headers, footers and page numbers are dropped first: text that
//! repeats at the same height near the top or bottom of most pages, and a
//! lone page number near either edge.
//!
//! Paragraphs break on a vertical gap over 1.5 × the typical line spacing,
//! on a change of font size or between monospace and proportional text,
//! and at a page break only if the last line ended a sentence. A word
//! hyphenated at the end of a line is joined when the next line starts in
//! lowercase.

use std::collections::{HashMap, HashSet};

use mupdf::{Document, TextPageFlags};

use crate::model::{BreakKind, InlineStyle, ParseError, Unit};
use crate::normalize::{self, NormalizeOptions};

/// Font sizes closer than this count as the same size.
const SIZE_TOLERANCE: f32 = 1.0;

/// A gap between baselines over this many line spacings breaks a paragraph.
const PARAGRAPH_GAP: f32 = 1.5;

/// Running headers and footers are looked for in this share of the page
/// height at the top and at the bottom.
const HEADER_BAND: f32 = 0.15;

/// Lone page numbers are looked for in this share of the page height at
/// the top and at the bottom.
const PAGE_NUMBER_BAND: f32 = 0.10;

/// Lines whose baselines are this close (in points) count as the same
/// height when looking for running headers.
const SAME_HEIGHT: f32 = 2.0;

/// One line of text on a page, with the position and font of its first
/// character. `y` is the baseline and grows downward, as in MuPDF.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub page: usize,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub font: String,
    pub monospaced: bool,
    pub bold: bool,
    /// Width of the first character, for rebuilding code indentation.
    pub char_width: f32,
    pub page_height: f32,
}

/// Parses PDF bytes into units.
pub fn parse(bytes: &[u8], opts: &NormalizeOptions) -> Result<Vec<Unit>, ParseError> {
    let lines = extract(bytes)?;
    if lines.iter().all(|l| l.text.trim().is_empty()) {
        return Err(ParseError::NoExtractableText);
    }
    Ok(units(&lines, opts))
}

/// Reads every page's lines with MuPDF, in MuPDF's reading order.
pub fn extract(bytes: &[u8]) -> Result<Vec<Line>, ParseError> {
    let pdf_error = |e: mupdf::Error| ParseError::Pdf(e.to_string());
    let doc = Document::from_bytes(bytes, "application/pdf").map_err(pdf_error)?;
    let mut lines = Vec::new();
    for (page_index, page) in doc.pages().map_err(pdf_error)?.enumerate() {
        let page = page.map_err(pdf_error)?;
        let page_height = page.bounds().map_err(pdf_error)?.y1;
        let text_page = page
            .to_text_page(TextPageFlags::PRESERVE_WHITESPACE)
            .map_err(pdf_error)?;
        for block in text_page.blocks() {
            for line in block.lines() {
                let chars: Vec<_> = line.chars().collect();
                let Some(first) = chars
                    .iter()
                    .find(|c| c.char().is_some_and(|c| !c.is_whitespace()))
                else {
                    continue;
                };
                let text: String = chars.iter().filter_map(|c| c.char()).collect();
                let font = first.font();
                let quad = first.quad();
                lines.push(Line {
                    page: page_index,
                    text: text.trim_end().to_owned(),
                    x: first.origin().x,
                    y: first.origin().y,
                    size: first.size(),
                    font: font
                        .as_ref()
                        .map(|f| f.name().to_owned())
                        .unwrap_or_default(),
                    monospaced: font.as_ref().is_some_and(|f| f.is_monospaced()),
                    bold: font.as_ref().is_some_and(|f| f.is_bold()),
                    char_width: (quad.ur.x - quad.ul.x).abs(),
                    page_height,
                });
            }
        }
    }
    Ok(lines)
}

/// Turns lines into units: paragraphs of words separated by breaks.
pub fn units(lines: &[Line], opts: &NormalizeOptions) -> Vec<Unit> {
    let lines = remove_noise(lines);
    let spacing = line_spacing(&lines);
    let mut out = Vec::new();
    for paragraph in paragraphs(&lines, spacing) {
        let words = normalize::words(&join(&paragraph), InlineStyle::default(), opts);
        if words.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(Unit::Break(BreakKind::Paragraph));
        }
        out.extend(words.into_iter().map(Unit::Word));
    }
    out
}

/// Drops running headers and footers, and lone page numbers.
fn remove_noise(lines: &[Line]) -> Vec<Line> {
    let pages: HashSet<usize> = lines.iter().map(|l| l.page).collect();
    // Which pages each (text, height) appears on, near the top or bottom.
    let mut seen: HashMap<(String, i32), HashSet<usize>> = HashMap::new();
    for line in lines.iter().filter(|l| in_band(l, HEADER_BAND)) {
        seen.entry(header_key(line)).or_default().insert(line.page);
    }
    let repeated = |line: &Line| {
        if !in_band(line, HEADER_BAND) {
            return false;
        }
        let (text, bucket) = header_key(line);
        // Look in the neighbouring height buckets too, for rounding.
        let on_pages: HashSet<usize> = (bucket - 1..=bucket + 1)
            .filter_map(|b| seen.get(&(text.clone(), b)))
            .flatten()
            .copied()
            .collect();
        on_pages.len() >= 2 && on_pages.len() * 2 > pages.len()
    };
    lines
        .iter()
        .filter(|l| !repeated(l) && !(is_page_number(&l.text) && in_band(l, PAGE_NUMBER_BAND)))
        .cloned()
        .collect()
}

/// Whether a line sits in the top or bottom `share` of its page.
fn in_band(line: &Line, share: f32) -> bool {
    let band = line.page_height * share;
    line.y <= band || line.y >= line.page_height - band
}

/// What a running header is recognised by: its text with digits blanked
/// (so "Page 3" matches "Page 4"), and its height in buckets of
/// [`SAME_HEIGHT`] points.
fn header_key(line: &Line) -> (String, i32) {
    let text: String = line
        .text
        .trim()
        .chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c })
        .collect();
    (text, (line.y / SAME_HEIGHT).round() as i32)
}

/// A page number on its own: digits or lowercase roman numerals, maybe
/// with "Page"/"page" before, or dashes around (`- 3 -`).
fn is_page_number(text: &str) -> bool {
    let text = text
        .trim()
        .trim_matches(|c: char| c == '-' || c == '–' || c.is_whitespace());
    let number = text
        .strip_prefix("Page ")
        .or_else(|| text.strip_prefix("page "))
        .unwrap_or(text)
        .trim();
    !number.is_empty()
        && (number.chars().all(|c| c.is_ascii_digit())
            || (number.len() <= 6 && number.chars().all(|c| "ivxlc".contains(c))))
}

/// The typical distance between consecutive baselines: the lower median
/// of the positive gaps between lines on the same page.
fn line_spacing(lines: &[Line]) -> f32 {
    let mut gaps: Vec<f32> = lines
        .windows(2)
        .filter(|w| w[0].page == w[1].page)
        .map(|w| w[1].y - w[0].y)
        .filter(|&g| g > 0.0)
        .collect();
    if gaps.is_empty() {
        let size = lines.iter().map(|l| l.size).fold(0.0, f32::max);
        return size * 1.2;
    }
    gaps.sort_by(f32::total_cmp);
    // Lower median: with few lines, a paragraph gap must not count as
    // the normal spacing.
    gaps[(gaps.len() - 1) / 2]
}

/// Groups lines into paragraphs.
fn paragraphs(lines: &[Line], spacing: f32) -> Vec<Vec<&Line>> {
    let mut out: Vec<Vec<&Line>> = Vec::new();
    for line in lines {
        let starts_new = match out.last().and_then(|p| p.last()) {
            None => true,
            Some(prev) => breaks_between(prev, line, spacing),
        };
        if starts_new {
            out.push(vec![line]);
        } else if let Some(p) = out.last_mut() {
            p.push(line);
        }
    }
    out
}

fn breaks_between(prev: &Line, next: &Line, spacing: f32) -> bool {
    if (prev.size - next.size).abs() > SIZE_TOLERANCE || prev.monospaced != next.monospaced {
        return true;
    }
    let gap = next.y - prev.y;
    if prev.page != next.page || gap <= 0.0 {
        // A new page or column: the paragraph continues unless the last
        // line ended a sentence.
        return ends_sentence(&prev.text);
    }
    gap > PARAGRAPH_GAP * spacing
}

fn ends_sentence(text: &str) -> bool {
    let text = text
        .trim_end()
        .trim_end_matches(['"', '\'', '”', '’', ')', ']']);
    text.ends_with(['.', '!', '?', '…', ':'])
}

/// Joins a paragraph's lines with spaces, rejoining a word hyphenated at
/// a line end when the next line starts in lowercase.
fn join(lines: &[&Line]) -> String {
    let mut out = String::new();
    for line in lines {
        let text = line.text.trim();
        if text.is_empty() {
            continue;
        }
        let hyphenated = out
            .strip_suffix('-')
            .and_then(|s| s.chars().last())
            .is_some_and(char::is_alphabetic);
        if hyphenated && text.chars().next().is_some_and(char::is_lowercase) {
            out.pop();
        } else if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A body line at `y` on page 0: 11 pt Times.
    fn line(y: f32, text: &str) -> Line {
        Line {
            page: 0,
            text: text.to_owned(),
            x: 72.0,
            y,
            size: 11.0,
            font: "Times-Roman".to_owned(),
            monospaced: false,
            bold: false,
            char_width: 5.0,
            page_height: 792.0,
        }
    }

    fn texts(units: &[Unit]) -> Vec<String> {
        units
            .iter()
            .map(|u| match u {
                Unit::Word(w) => w.text.clone(),
                Unit::Break(BreakKind::Paragraph) => "¶".to_owned(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn parse_lines(lines: &[Line]) -> Vec<String> {
        texts(&units(lines, &NormalizeOptions::default()))
    }

    #[test]
    fn a_large_gap_breaks_the_paragraph() {
        // Lines 14 apart, then a 32 gap.
        let lines = [
            line(100.0, "One two"),
            line(114.0, "three."),
            line(146.0, "Four"),
        ];
        assert_eq!(parse_lines(&lines), ["One", "two", "three.", "¶", "Four"]);
    }

    #[test]
    fn spacing_adapts_to_wide_line_spacing() {
        // Double-spaced text: lines 24 apart are still one paragraph.
        let lines = [
            line(100.0, "a"),
            line(124.0, "b"),
            line(148.0, "c"),
            line(220.0, "d"),
        ];
        assert_eq!(parse_lines(&lines), ["a", "b", "c", "¶", "d"]);
    }

    #[test]
    fn size_and_font_changes_break_the_paragraph() {
        let mut heading = line(100.0, "Title");
        heading.size = 18.0;
        let mut code = line(128.0, "let x = 1;");
        code.monospaced = true;
        let lines = [heading, line(114.0, "Body"), code];
        assert_eq!(
            parse_lines(&lines),
            ["Title", "¶", "Body", "¶", "let", "x", "=", "1;"]
        );
    }

    #[test]
    fn paragraphs_continue_across_pages_unless_a_sentence_ended() {
        let mut next_page = line(80.0, "continues here.");
        next_page.page = 1;
        let mut after = line(94.0, "Next");
        after.page = 1;
        let lines = [
            line(700.0, "This sentence"),
            next_page.clone(),
            after.clone(),
        ];
        assert_eq!(
            parse_lines(&lines),
            ["This", "sentence", "continues", "here.", "Next"]
        );

        let lines = [line(700.0, "A sentence ends."), next_page, after];
        assert_eq!(parse_lines(&lines)[3], "¶");
    }

    #[test]
    fn hyphenated_words_are_joined() {
        let lines = [line(100.0, "though compre-"), line(114.0, "hension needs")];
        assert_eq!(parse_lines(&lines), ["though", "comprehension", "needs"]);
    }

    #[test]
    fn hyphens_before_capitals_and_dashes_are_kept() {
        let lines = [line(100.0, "the Franco-"), line(114.0, "Prussian war")];
        assert_eq!(parse_lines(&lines), ["the", "Franco-", "Prussian", "war"]);
        let lines = [line(100.0, "a pause -"), line(114.0, "then more")];
        assert_eq!(
            parse_lines(&lines),
            ["a", "pause", "then", "more"],
            "spaced dash"
        );
        let lines = [line(100.0, "x 3-"), line(114.0, "y")];
        assert_eq!(parse_lines(&lines), ["x", "3-", "y"], "only after a letter");
    }

    #[test]
    fn line_spacing_is_the_median_gap() {
        let lines = [
            line(100.0, "a"),
            line(114.0, "b"),
            line(128.0, "c"),
            line(200.0, "d"),
        ];
        assert_eq!(line_spacing(&lines), 14.0);
        assert_eq!(line_spacing(&[line(100.0, "only")]), 11.0 * 1.2);
    }

    #[test]
    fn sentence_ends() {
        for text in ["end.", "end.\"", "why?", "(done.)", "list:"] {
            assert!(ends_sentence(text), "{text}");
        }
        for text in ["no", "mid,", "trail-"] {
            assert!(!ends_sentence(text), "{text}");
        }
    }

    /// `text` at height `y` on `page` of a 792 pt page.
    fn on_page(page: usize, y: f32, text: &str) -> Line {
        Line {
            page,
            ..line(y, text)
        }
    }

    /// Three pages, each with a header, a body line and a footer.
    fn three_pages(
        header: impl Fn(usize) -> String,
        footer: impl Fn(usize) -> String,
    ) -> Vec<Line> {
        (0..3)
            .flat_map(|p| {
                vec![
                    on_page(p, 32.0, &header(p)),
                    on_page(p, 300.0, &format!("Body {p}.")),
                    on_page(p, 752.0, &footer(p)),
                ]
            })
            .collect()
    }

    #[test]
    fn running_headers_and_page_numbers_are_dropped() {
        let lines = three_pages(|_| "The Book".to_owned(), |p| (p + 1).to_string());
        assert_eq!(
            parse_lines(&lines),
            ["Body", "0.", "¶", "Body", "1.", "¶", "Body", "2."]
        );
    }

    #[test]
    fn numbered_headers_match_across_pages() {
        let lines = three_pages(
            |p| format!("Chapter 1 · page {}", p + 7),
            |_| "© 2026 Someone".to_owned(),
        );
        assert_eq!(
            parse_lines(&lines),
            ["Body", "0.", "¶", "Body", "1.", "¶", "Body", "2."]
        );
    }

    #[test]
    fn text_on_few_pages_or_in_the_body_is_kept() {
        // A header on only one of three pages is real text.
        let mut lines = three_pages(|_| String::new(), |_| String::new());
        lines.retain(|l| !l.text.is_empty());
        lines.insert(0, on_page(0, 32.0, "Preface"));
        assert_eq!(parse_lines(&lines)[0], "Preface");

        // The same line repeated mid-page on every page stays: only the
        // top and bottom bands are searched.
        let lines: Vec<Line> = (0..3).map(|p| on_page(p, 400.0, "Signature:")).collect();
        assert_eq!(
            parse_lines(&lines)
                .iter()
                .filter(|t| *t == "Signature:")
                .count(),
            3
        );

        // A number in the body is not a page number.
        assert_eq!(parse_lines(&[on_page(0, 400.0, "42")]), ["42"]);
    }

    #[test]
    fn lone_page_number_is_dropped_even_on_one_page() {
        let lines = [on_page(0, 300.0, "Only page."), on_page(0, 760.0, "- 1 -")];
        assert_eq!(parse_lines(&lines), ["Only", "page."]);
    }

    #[test]
    fn page_number_shapes() {
        for text in ["7", " 12 ", "iv", "Page 3", "page 10", "- 5 -", "– xii –"] {
            assert!(is_page_number(text), "{text}");
        }
        for text in ["", "Chapter 1", "3.14", "Page", "invalid", "12a"] {
            assert!(!is_page_number(text), "{text}");
        }
    }

    #[test]
    fn bad_bytes_are_a_pdf_error() {
        assert!(matches!(
            parse(b"not a pdf at all", &NormalizeOptions::default()),
            Err(ParseError::Pdf(_))
        ));
        assert!(matches!(
            parse(b"", &NormalizeOptions::default()),
            Err(ParseError::Pdf(_))
        ));
    }
}
