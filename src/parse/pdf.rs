//! PDF parser (spec › PDF heuristics). Built only with the `pdf` feature.
//!
//! PDFs have no semantic structure, so this works in two layers:
//!
//! 1. [`extract`] uses MuPDF to turn each page into [`Line`]s: text plus the
//!    position, font size, font name and monospace/bold flags of its first
//!    character. This is the only MuPDF-specific code. Each page is read
//!    twice, honouring `/ActualText` and ignoring it: where a block lost
//!    most of its text to ActualText (malformed tagging, such as an empty
//!    ActualText on a paragraph's structure elements), the ignoring
//!    reading is used there.
//! 2. [`units`] turns lines into units with plain heuristics, so it can be
//!    tested with hand-made lines.
//!
//! Running headers, footers and page numbers are dropped first: text that
//! repeats at the same height near the top or bottom of most pages, and a
//! lone page number near either edge.
//!
//! With structure detection on (the default; `--no-detect` turns it off),
//! a run of lines set entirely in a monospace font becomes a
//! `Block::Code`, with indentation rebuilt from x offsets, and lines set
//! clearly larger than the body text become headings, levelled by size.
//!
//! The table of contents comes from the PDF's bookmarks (its outline) when
//! it has them: each bookmark points at a page and usually a height, and
//! maps to the first paragraph there. Without bookmarks the document's
//! headings are used.
//!
//! Paragraphs break on a vertical gap over 1.5 × the typical line spacing,
//! on a change of font size or between monospace and proportional text,
//! and at a page break only if the last line ended a sentence. A word
//! hyphenated at the end of a line is joined when the next line starts in
//! lowercase.

use std::collections::{HashMap, HashSet};

use mupdf::{DestinationKind, Document, Outline, Rect, TextLine, TextPage, TextPageFlags};

use crate::model::{Block, BreakKind, InlineStyle, ParseError, Section, Unit};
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

/// A heading is at least this many times the body size, and at least
/// [`HEADING_MIN_STEP`] points larger.
const HEADING_RATIO: f32 = 1.15;
const HEADING_MIN_STEP: f32 = 1.0;

/// A paragraph this far (in points) above a bookmark's top still counts as
/// at it, for rounding.
const TOP_SLACK: f32 = 2.0;

/// A text block counts as hidden by a bad `/ActualText` when at least this
/// many visible characters are missing from it, and at least
/// [`HIDDEN_MIN_SHARE`] of them. Correct ActualText (small caps, ligatures,
/// drop caps) changes the length by a few characters at most.
const HIDDEN_MIN_CHARS: usize = 20;
const HIDDEN_MIN_SHARE: f32 = 0.25;

/// Font names that mean monospace even without the fixed-pitch flag.
const MONO_NAMES: [&str; 5] = ["mono", "courier", "consolas", "menlo", "code"];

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
    /// Every visible character is in a monospace font (see
    /// [`is_monospace_font`]).
    pub monospaced: bool,
    pub bold: bool,
    /// Width of the first character, for rebuilding code indentation.
    pub char_width: f32,
    pub page_height: f32,
}

/// A PDF bookmark: an outline entry and where it points. `top` is in the
/// same top-down space as [`Line::y`].
#[derive(Debug, Clone, PartialEq)]
pub struct Bookmark {
    pub title: String,
    pub level: u8,
    pub page: usize,
    pub top: Option<f32>,
}

/// Where a paragraph starts: its first unit, and the page and baseline of
/// its first line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    pub unit: usize,
    pub page: usize,
    pub y: f32,
}

/// A parsed PDF: its units, and a table of contents from its bookmarks
/// (empty if it has none).
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub units: Vec<Unit>,
    pub toc: Vec<Section>,
}

/// Parses PDF bytes.
pub fn parse(bytes: &[u8], opts: &NormalizeOptions) -> Result<Parsed, ParseError> {
    let (lines, bookmarks) = extract(bytes)?;
    if lines.iter().all(|l| l.text.trim().is_empty()) {
        return Err(ParseError::NoExtractableText);
    }
    let (units, anchors) = layout(&lines, opts);
    let toc = map_bookmarks(&bookmarks, &anchors);
    Ok(Parsed { units, toc })
}

/// Reads every page's lines with MuPDF, in MuPDF's reading order, and the
/// bookmarks. A broken outline only means no bookmarks.
///
/// Each page is read twice: honouring `/ActualText` and ignoring it, and
/// [`recover_hidden_text`] combines the two.
pub fn extract(bytes: &[u8]) -> Result<(Vec<Line>, Vec<Bookmark>), ParseError> {
    let pdf_error = |e: mupdf::Error| ParseError::Pdf(e.to_string());
    let doc = Document::from_bytes(bytes, "application/pdf").map_err(pdf_error)?;
    let mut bookmarks = Vec::new();
    flatten_outline(&doc.outlines().unwrap_or_default(), 1, &mut bookmarks);
    let mut lines = Vec::new();
    for (page_index, page) in doc.pages().map_err(pdf_error)?.enumerate() {
        let page = page.map_err(pdf_error)?;
        let page_height = page.bounds().map_err(pdf_error)?.y1;
        let read = |flags| -> Result<Vec<TextRegion>, ParseError> {
            let text_page = page.to_text_page(flags).map_err(pdf_error)?;
            Ok(regions(&text_page, page_index, page_height))
        };
        let actual = read(TextPageFlags::PRESERVE_WHITESPACE)?;
        let drawn = read(TextPageFlags::PRESERVE_WHITESPACE | TextPageFlags::IGNORE_ACTUALTEXT)?;
        lines.extend(recover_hidden_text(actual, drawn));
    }
    Ok((lines, bookmarks))
}

/// A MuPDF text block: its bounds, and its lines with their bounds.
#[derive(Debug, Clone, PartialEq)]
pub struct TextRegion {
    pub bounds: Rect,
    pub lines: Vec<(Rect, Line)>,
}

/// A text page's blocks as [`TextRegion`]s. Lines with no visible
/// character are skipped.
fn regions(text_page: &TextPage, page: usize, page_height: f32) -> Vec<TextRegion> {
    text_page
        .blocks()
        .map(|block| TextRegion {
            bounds: block.bounds(),
            lines: block
                .lines()
                .filter_map(|line| Some((line.bounds(), to_line(&line, page, page_height)?)))
                .collect(),
        })
        .filter(|r| !r.lines.is_empty())
        .collect()
}

fn to_line(line: &TextLine, page: usize, page_height: f32) -> Option<Line> {
    // Stray control characters (often from `/ActualText`, as in a
    // decorative space whose ActualText is U+0007) have no glyph: they are
    // left out of the text and don't set the line's font or position.
    let chars: Vec<_> = line
        .chars()
        .filter(|c| !c.char().is_some_and(normalize::is_stray_control))
        .collect();
    let first = chars
        .iter()
        .find(|c| c.char().is_some_and(|c| !c.is_whitespace()))?;
    let text: String = chars.iter().filter_map(|c| c.char()).collect();
    let font = first.font();
    let quad = first.quad();
    Some(Line {
        page,
        text: text.trim_end().to_owned(),
        x: first.origin().x,
        y: first.origin().y,
        size: first.size(),
        font: font
            .as_ref()
            .map(|f| f.name().to_owned())
            .unwrap_or_default(),
        monospaced: chars
            .iter()
            .filter(|c| c.char().is_some_and(|c| !c.is_whitespace()))
            .all(|c| {
                c.font()
                    .is_some_and(|f| is_monospace_font(f.name(), f.is_monospaced()))
            }),
        bold: font.as_ref().is_some_and(|f| f.is_bold()),
        char_width: (quad.ur.x - quad.ul.x).abs(),
        page_height,
    })
}

/// Puts back text that a malformed `/ActualText` hid, given one page read
/// honouring ActualText (`actual`) and ignoring it (`drawn`).
///
/// ActualText is meant to replace glyphs with their real spelling (small
/// caps, ligatures, drop caps), which keeps the length about the same. Some
/// tagged PDFs misuse it and hide whole paragraphs: an empty ActualText on
/// the structure elements that own a paragraph's lines (MuPDF applies
/// those too), or a span around a paragraph whose ActualText is a short
/// label. So each `drawn` block is
/// compared with the `actual` lines that fall in it: if at least
/// [`HIDDEN_MIN_CHARS`] visible characters and [`HIDDEN_MIN_SHARE`] of the
/// block are missing, the drawn lines are used there. If no block is, the
/// page is the `actual` reading unchanged.
pub fn recover_hidden_text(actual: Vec<TextRegion>, drawn: Vec<TextRegion>) -> Vec<Line> {
    let actual: Vec<(Rect, Line)> = actual.into_iter().flat_map(|r| r.lines).collect();
    // Each actual line goes to the drawn block it overlaps most, or failing
    // that the nearest one.
    let owner: Vec<Option<usize>> = actual
        .iter()
        .map(|(bounds, _)| {
            let key = |i: usize| {
                (
                    -overlap(bounds, &drawn[i].bounds),
                    distance(bounds, &drawn[i].bounds),
                )
            };
            (0..drawn.len()).min_by(|&a, &b| {
                let ((oa, da), (ob, db)) = (key(a), key(b));
                oa.total_cmp(&ob).then(da.total_cmp(&db))
            })
        })
        .collect();
    let hidden: Vec<bool> = drawn
        .iter()
        .enumerate()
        .map(|(i, region)| {
            let drawn_chars: usize = region
                .lines
                .iter()
                .map(|(_, l)| visible_chars(&l.text))
                .sum();
            let actual_chars: usize = actual
                .iter()
                .zip(&owner)
                .filter(|(_, o)| **o == Some(i))
                .map(|((_, l), _)| visible_chars(&l.text))
                .sum();
            let missing = drawn_chars.saturating_sub(actual_chars);
            missing >= HIDDEN_MIN_CHARS && missing as f32 >= HIDDEN_MIN_SHARE * drawn_chars as f32
        })
        .collect();
    if !hidden.contains(&true) {
        return actual.into_iter().map(|(_, l)| l).collect();
    }
    // Drawn blocks give the order; each keeps its actual lines unless its
    // text was hidden. Actual lines that belong to no block (only when
    // nothing was drawn, which can't happen here) are dropped.
    let mut by_block: Vec<Vec<Line>> = vec![Vec::new(); drawn.len()];
    for ((_, line), o) in actual.into_iter().zip(owner) {
        if let Some(i) = o {
            by_block[i].push(line);
        }
    }
    drawn
        .into_iter()
        .zip(by_block)
        .zip(hidden)
        .flat_map(|((region, actual), hidden)| {
            if hidden {
                region.lines.into_iter().map(|(_, l)| l).collect()
            } else {
                actual
            }
        })
        .collect()
}

/// The area two rectangles share.
fn overlap(a: &Rect, b: &Rect) -> f32 {
    let w = a.x1.min(b.x1) - a.x0.max(b.x0);
    let h = a.y1.min(b.y1) - a.y0.max(b.y0);
    w.max(0.0) * h.max(0.0)
}

/// The gap between two rectangles, 0 if they touch.
fn distance(a: &Rect, b: &Rect) -> f32 {
    let dx = (b.x0 - a.x1).max(a.x0 - b.x1).max(0.0);
    let dy = (b.y0 - a.y1).max(a.y0 - b.y1).max(0.0);
    dx.hypot(dy)
}

fn visible_chars(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

/// Flattens an outline depth-first into bookmarks, level 1 at the top
/// (capped at 6). Entries without a title or an in-document destination are
/// skipped, but their children are kept.
fn flatten_outline(items: &[Outline], level: u8, out: &mut Vec<Bookmark>) {
    for item in items {
        let title = normalize::strip_controls(&item.title)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if let (false, Some(dest)) = (title.is_empty(), &item.dest) {
            let top = match dest.kind {
                DestinationKind::XYZ { top, .. }
                | DestinationKind::FitH { top }
                | DestinationKind::FitBH { top } => top,
                DestinationKind::FitR { top, .. } => Some(top),
                _ => None,
            };
            out.push(Bookmark {
                title,
                level: level.min(6),
                page: dest.loc.page_number as usize,
                top,
            });
        }
        flatten_outline(&item.down, level.saturating_add(1), out);
    }
}

/// Maps bookmarks to table-of-contents entries: each goes to the first
/// paragraph on its page at or below its top (any on the page if it has no
/// top), or failing that the first one on a later page. Bookmarks past the
/// end of the text are dropped.
pub fn map_bookmarks(bookmarks: &[Bookmark], anchors: &[Anchor]) -> Vec<Section> {
    let mut toc: Vec<Section> = bookmarks
        .iter()
        .filter_map(|b| {
            let anchor = anchors.iter().find(|a| {
                a.page > b.page
                    || (a.page == b.page && b.top.is_none_or(|top| a.y >= top - TOP_SLACK))
            })?;
            Some(Section {
                unit: anchor.unit,
                level: b.level,
                title: b.title.clone(),
            })
        })
        .collect();
    toc.sort_by_key(|s| s.unit);
    toc
}

/// Turns lines into units: paragraphs of words separated by breaks.
pub fn units(lines: &[Line], opts: &NormalizeOptions) -> Vec<Unit> {
    layout(lines, opts).0
}

/// Lines to units, plus where each paragraph starts.
fn layout(lines: &[Line], opts: &NormalizeOptions) -> (Vec<Unit>, Vec<Anchor>) {
    let lines = remove_noise(lines);
    let detect = opts.detect_structure;
    let prose: Vec<Line> = lines.iter().filter(|l| !l.monospaced).cloned().collect();
    let spacing = line_spacing(if prose.is_empty() { &lines } else { &prose });
    let body = body_size(&lines);
    let levels = heading_sizes(&lines, body);
    let mut out = Vec::new();
    let mut anchors = Vec::new();
    for group in paragraphs(&lines, spacing, detect) {
        let new: Vec<Unit> = if detect && group.iter().all(|l| l.monospaced) {
            vec![Unit::Block(code_block(&group))]
        } else if let Some(level) = detect
            .then(|| heading_level(&levels, group[0].size))
            .flatten()
        {
            let text = join(&group)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            vec![Unit::Heading { level, text }]
        } else {
            normalize::words(&join(&group), InlineStyle::default(), opts)
                .into_iter()
                .map(Unit::Word)
                .collect()
        };
        if new.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(Unit::Break(BreakKind::Paragraph));
        }
        anchors.push(Anchor {
            unit: out.len(),
            page: group[0].page,
            y: group[0].y,
        });
        out.extend(new);
    }
    (out, anchors)
}

/// Whether a font is monospace: its fixed-pitch flag, or a name like
/// Courier, Consolas, Menlo or anything with "mono" or "code" in it.
pub fn is_monospace_font(name: &str, fixed_pitch: bool) -> bool {
    let name = name.to_ascii_lowercase();
    fixed_pitch || MONO_NAMES.iter().any(|m| name.contains(m))
}

/// The body text size: the most common size, rounded to half points and
/// weighted by how much text uses it, among proportional lines (all lines
/// if there are none).
fn body_size(lines: &[Line]) -> f32 {
    let mut weight: HashMap<i32, usize> = HashMap::new();
    let proportional = lines.iter().filter(|l| !l.monospaced);
    let source: Vec<&Line> = if proportional.clone().next().is_some() {
        proportional.collect()
    } else {
        lines.iter().collect()
    };
    for line in source {
        *weight.entry(half_points(line.size)).or_default() += line.text.chars().count();
    }
    weight
        .into_iter()
        // Ties go to the smaller size.
        .max_by_key(|&(size, chars)| (chars, -size))
        .map_or(0.0, |(size, _)| size as f32 / 2.0)
}

fn half_points(size: f32) -> i32 {
    (size * 2.0).round() as i32
}

/// The distinct heading sizes, largest first: sizes clearly above `body`.
fn heading_sizes(lines: &[Line], body: f32) -> Vec<i32> {
    let mut sizes: Vec<i32> = lines
        .iter()
        .filter(|l| !l.monospaced)
        .filter(|l| l.size >= body * HEADING_RATIO && l.size - body >= HEADING_MIN_STEP)
        .map(|l| half_points(l.size))
        .collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    sizes.dedup();
    sizes
}

/// The heading level for a line of `size`: its rank among the heading
/// sizes, from 1, capped at 6. `None` if it is not heading-sized.
fn heading_level(sizes: &[i32], size: f32) -> Option<u8> {
    let rank = sizes.iter().position(|&s| s == half_points(size))?;
    Some((rank + 1).min(6) as u8)
}

/// A code block from monospace lines: indentation rebuilt from each line's
/// x offset over the character width, and blank lines from vertical gaps
/// wider than the block's usual line spacing.
fn code_block(lines: &[&Line]) -> Block {
    let left = lines.iter().map(|l| l.x).fold(f32::INFINITY, f32::min);
    let mut widths: Vec<f32> = lines
        .iter()
        .map(|l| l.char_width)
        .filter(|w| *w > 0.0)
        .collect();
    widths.sort_by(f32::total_cmp);
    let char_width = widths
        .get(widths.len() / 2)
        .copied()
        .unwrap_or(lines[0].size * 0.6);
    let mut gaps: Vec<f32> = lines
        .windows(2)
        .filter(|w| w[0].page == w[1].page)
        // A gap well under a line's height is a baseline offset (a raised
        // or shifted span), not the line spacing: it would turn every
        // real gap into hundreds of blank lines.
        .filter(|w| w[1].y - w[0].y >= w[1].size * 0.5)
        .map(|w| w[1].y - w[0].y)
        .collect();
    gaps.sort_by(f32::total_cmp);
    let spacing = gaps.first().copied();

    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let (Some(prev), Some(spacing)) = (i.checked_sub(1).map(|j| lines[j]), spacing) {
            let gap = line.y - prev.y;
            if prev.page == line.page && gap > 0.0 {
                let blanks = (gap / spacing).round() as usize;
                out.extend(std::iter::repeat_n(String::new(), blanks.saturating_sub(1)));
            }
        }
        let indent = ((line.x - left) / char_width).round().max(0.0) as usize;
        out.push(format!("{}{}", " ".repeat(indent), line.text.trim()));
    }
    Block::Code {
        lang: None,
        lines: out,
    }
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

/// Groups lines into paragraphs. With `detect`, a run of monospace lines
/// stays together across gaps and pages: it is one code block.
fn paragraphs(lines: &[Line], spacing: f32, detect: bool) -> Vec<Vec<&Line>> {
    let mut out: Vec<Vec<&Line>> = Vec::new();
    for line in lines {
        let starts_new = match out.last().and_then(|p| p.last()) {
            None => true,
            Some(prev) if detect && prev.monospaced && line.monospaced => false,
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
        // Detection off: this is about where paragraphs break.
        assert_eq!(
            texts(&parse_with(&lines, false)),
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

    fn mono(y: f32, x: f32, text: &str) -> Line {
        Line {
            x,
            size: 10.0,
            font: "Courier".to_owned(),
            monospaced: true,
            char_width: 6.0,
            ..line(y, text)
        }
    }

    fn sized(y: f32, size: f32, text: &str) -> Line {
        Line {
            size,
            ..line(y, text)
        }
    }

    fn parse_with(lines: &[Line], detect: bool) -> Vec<Unit> {
        let opts = NormalizeOptions {
            detect_structure: detect,
            ..NormalizeOptions::default()
        };
        units(lines, &opts)
    }

    #[test]
    fn monospace_runs_become_code_with_indentation_and_blank_lines() {
        let lines = [
            line(100.0, "Example:"),
            mono(124.0, 90.0, "fn main() {"),
            mono(136.0, 114.0, "go();"),
            // A blank line: a double gap.
            mono(160.0, 114.0, "stop();"),
            mono(172.0, 90.0, "}"),
            line(200.0, "Done."),
        ];
        let units = parse_with(&lines, true);
        assert_eq!(
            units[2],
            Unit::Block(Block::Code {
                lang: None,
                lines: vec![
                    "fn main() {".into(),
                    "    go();".into(),
                    "".into(),
                    "    stop();".into(),
                    "}".into()
                ]
            })
        );
        assert_eq!(texts(&units).last().unwrap(), "Done.");
    }

    #[test]
    fn a_tiny_baseline_offset_in_code_adds_no_blank_lines() {
        let lines = [
            mono(200.0, 90.0, "a"),
            mono(200.05, 90.0, "b"),
            mono(212.0, 90.0, "c"),
            mono(224.0, 90.0, "d"),
        ];
        let units = parse_with(&lines, true);
        assert_eq!(
            units[0],
            Unit::Block(Block::Code {
                lang: None,
                lines: vec!["a".into(), "b".into(), "c".into(), "d".into()]
            })
        );
    }

    #[test]
    fn code_continues_across_a_page_break() {
        let mut next = mono(80.0, 90.0, "}");
        next.page = 1;
        let lines = [
            mono(700.0, 90.0, "loop {"),
            mono(712.0, 114.0, "x();"),
            next,
        ];
        let units = parse_with(&lines, true);
        assert_eq!(units.len(), 1, "{units:?}");
        let Unit::Block(Block::Code { lines, .. }) = &units[0] else {
            panic!("expected code");
        };
        assert_eq!(lines, &["loop {", "    x();", "}"]);
    }

    #[test]
    fn headings_are_levelled_by_size() {
        let lines = [
            sized(80.0, 18.0, "Getting Started"),
            line(110.0, "Body text that is long enough to be the body size."),
            sized(150.0, 14.0, "Timing"),
            line(180.0, "More body text, also at the body size."),
            sized(220.0, 18.0, "Next Chapter"),
            sized(250.0, 11.5, "Slightly larger is not a heading"),
        ];
        let units = parse_with(&lines, true);
        let headings: Vec<(u8, &str)> = units
            .iter()
            .filter_map(|u| match u {
                Unit::Heading { level, text } => Some((*level, text.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            headings,
            [(1, "Getting Started"), (2, "Timing"), (1, "Next Chapter")]
        );
    }

    #[test]
    fn a_wrapped_heading_is_one_heading() {
        let lines = [
            sized(80.0, 18.0, "A long heading that"),
            sized(100.0, 18.0, "wraps onto two lines"),
            line(130.0, "Body text here, long enough to set the body size."),
        ];
        assert_eq!(
            parse_with(&lines, true)[0],
            Unit::Heading {
                level: 1,
                text: "A long heading that wraps onto two lines".into()
            }
        );
    }

    #[test]
    fn no_detect_reads_everything_as_words() {
        let lines = [
            sized(80.0, 18.0, "Title"),
            line(110.0, "Body text long enough to be the body."),
            mono(134.0, 90.0, "let x = 1;"),
        ];
        let units = parse_with(&lines, false);
        assert!(
            units
                .iter()
                .all(|u| matches!(u, Unit::Word(_) | Unit::Break(_))),
            "{units:?}"
        );
        assert_eq!(texts(&units)[0], "Title");
    }

    #[test]
    fn body_size_is_weighted_by_text() {
        let lines = [
            sized(80.0, 18.0, "Big"),
            sized(100.0, 18.0, "Big"),
            sized(120.0, 18.0, "Big"),
            line(
                140.0,
                "A single long line of body text outweighs three short headings.",
            ),
        ];
        assert_eq!(body_size(&lines), 11.0);
    }

    #[test]
    fn monospace_fonts_by_flag_or_name() {
        for (name, flag) in [
            ("Courier", false),
            ("DejaVuSansMono", false),
            ("ABCDEF+Consolas", false),
            ("SourceCodePro-Regular", false),
            ("Whatever", true),
        ] {
            assert!(is_monospace_font(name, flag), "{name}");
        }
        assert!(!is_monospace_font("Times-Roman", false));
    }

    fn bookmark(title: &str, level: u8, page: usize, top: Option<f32>) -> Bookmark {
        Bookmark {
            title: title.into(),
            level,
            page,
            top,
        }
    }

    fn anchor(unit: usize, page: usize, y: f32) -> Anchor {
        Anchor { unit, page, y }
    }

    fn mapped(bookmarks: &[Bookmark], anchors: &[Anchor]) -> Vec<(usize, u8, String)> {
        map_bookmarks(bookmarks, anchors)
            .into_iter()
            .map(|s| (s.unit, s.level, s.title))
            .collect()
    }

    #[test]
    fn bookmarks_map_to_the_first_paragraph_at_their_top() {
        let anchors = [
            anchor(0, 0, 92.0),
            anchor(2, 0, 122.0),
            anchor(10, 1, 92.0),
            anchor(12, 1, 292.0),
            anchor(20, 2, 92.0),
        ];
        let bookmarks = [
            bookmark("Preface", 1, 0, Some(72.0)),
            bookmark("Mid page", 2, 1, Some(276.0)),
            bookmark("No top", 1, 2, None),
            // Just below a line by rounding: still that line.
            bookmark("Rounding", 3, 0, Some(123.0)),
        ];
        assert_eq!(
            mapped(&bookmarks, &anchors),
            [
                (0, 1, "Preface".to_owned()),
                (2, 3, "Rounding".to_owned()),
                (12, 2, "Mid page".to_owned()),
                (20, 1, "No top".to_owned())
            ]
        );
    }

    #[test]
    fn bookmarks_on_empty_pages_or_past_the_end() {
        let anchors = [anchor(0, 0, 100.0), anchor(5, 2, 100.0)];
        // Page 1 has no text: the next page's first paragraph.
        assert_eq!(mapped(&[bookmark("Blank", 1, 1, None)], &anchors)[0].0, 5);
        // Below the last paragraph of the last page: dropped.
        assert!(mapped(&[bookmark("End", 1, 2, Some(500.0))], &anchors).is_empty());
        assert!(mapped(&[bookmark("Gone", 1, 9, None)], &anchors).is_empty());
    }

    #[test]
    fn layout_records_where_paragraphs_start() {
        // Lines 14 apart, then a paragraph gap.
        let lines = [
            line(100.0, "One"),
            line(114.0, "two."),
            line(160.0, "Three"),
        ];
        let (units, anchors) = layout(&lines, &NormalizeOptions::default());
        assert_eq!(anchors, [anchor(0, 0, 100.0), anchor(3, 0, 160.0)]);
        assert!(matches!(&units[3], Unit::Word(w) if w.text == "Three"));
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

    /// A block of lines 14 pt apart from baseline `y`, 300 pt wide, with
    /// each line's box one size tall above its baseline.
    fn region(y: f32, texts: &[&str]) -> TextRegion {
        let rect = |y0, y1| Rect {
            x0: 72.0,
            y0,
            x1: 372.0,
            y1,
        };
        let lines: Vec<(Rect, Line)> = texts
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let base = y + 14.0 * i as f32;
                (rect(base - 11.0, base), line(base, t))
            })
            .collect();
        TextRegion {
            bounds: rect(y - 11.0, y + 14.0 * (texts.len() - 1) as f32),
            lines,
        }
    }

    fn recovered(actual: Vec<TextRegion>, drawn: Vec<TextRegion>) -> Vec<String> {
        recover_hidden_text(actual, drawn)
            .into_iter()
            .map(|l| l.text)
            .collect()
    }

    const PARAGRAPH: [&str; 3] = [
        "First we are going to need strings, as shown in Figure",
        "1-10, and then a way to print them on the screen so",
        "that we can see what our program is doing at each step.",
    ];

    #[test]
    fn a_paragraph_hidden_behind_a_short_label_is_recovered() {
        let actual = vec![
            region(100.0, &["The word Haskell is in small caps."]),
            region(130.0, &["1-10"]),
            region(190.0, &["The end."]),
        ];
        let drawn = vec![
            region(100.0, &["The word HASKELL is in small caps."]),
            region(130.0, &PARAGRAPH),
            region(190.0, &["The end."]),
        ];
        let mut expect = vec!["The word Haskell is in small caps."];
        expect.extend(PARAGRAPH);
        expect.push("The end.");
        assert_eq!(recovered(actual, drawn), expect);
    }

    #[test]
    fn a_label_drawn_elsewhere_still_counts_against_its_nearest_block() {
        // The label sits just below the paragraph's block, overlapping none.
        let actual = vec![region(200.0, &["1-10"])];
        let drawn = vec![region(130.0, &PARAGRAPH)];
        assert_eq!(recovered(actual, drawn), PARAGRAPH);
    }

    #[test]
    fn correct_actualtext_keeps_the_page_as_read() {
        // Small caps, a ligature spelled out and a drop cap: about the same
        // length either way.
        let actual = vec![
            region(100.0, &["Chapter One", "The first line of the chapter."]),
            region(140.0, &["A difficult offer.", "This drop cap."]),
        ];
        let drawn = vec![
            region(100.0, &["CHAPTER ONE", "The first line of the chapter."]),
            region(140.0, &["A di\u{fb03}cult o\u{fb00}er.", "T his drop cap."]),
        ];
        assert_eq!(
            recovered(actual, drawn),
            [
                "Chapter One",
                "The first line of the chapter.",
                "A difficult offer.",
                "This drop cap."
            ]
        );
    }

    #[test]
    fn small_losses_are_not_hidden_text() {
        // 19 characters missing: under the minimum.
        let actual = vec![region(100.0, &["x"])];
        let drawn = vec![region(100.0, &["abcdefghijklmnopqrst"])];
        assert_eq!(recovered(actual, drawn), ["x"]);
        // 20 missing but only a fifth of a long block: under the share.
        let long = "a".repeat(100);
        let actual = vec![region(100.0, &[&long[..80]])];
        let drawn = vec![region(100.0, &[&long])];
        assert_eq!(recovered(actual, drawn), [&long[..80]]);
    }
}
