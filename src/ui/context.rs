//! Context lines: the text around the current word, faint, above and below
//! the reading line (spec › Layout). Toggled with `c`.
//!
//! The text is wrapped in a centred column like peek. The line holding the
//! current word is drawn twice: above the reading line with only the words
//! already read, below it with only the words still to come. The rest of
//! each copy is blank, so both copies keep their columns and the current
//! word's slot is a gap. Paragraphs are wrapped from their own start, so
//! a line's breaks never shift while it is being read.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthStr;

use super::peek::{unit_token, MAX_COLUMN};
use super::reader::reading_row;
use super::Theme;
use crate::model::{BreakKind, Document, Unit};

/// One wrapped token: the unit it came from, its text and style.
type Piece = (usize, String, Style);
/// A wrapped line; empty for the blank line between paragraphs.
type Row = Vec<Piece>;

/// Rows between the reading line and the nearest context line, leaving the
/// guide marks room.
const GAP: u16 = 2;
/// Lines this far from the current one, or farther, are drawn fainter.
const FAINT_FROM: usize = 2;

/// Draws the context lines around unit `position` of `doc` in `area`.
pub fn render(doc: &Document, position: usize, area: Rect, buf: &mut Buffer, theme: &Theme) {
    let area = area.intersection(buf.area);
    if area.width < 3 || area.height <= 2 * GAP || doc.paragraphs.is_empty() {
        return;
    }
    let width = area.width.saturating_sub(4).clamp(1, MAX_COLUMN);
    let x = area.x + (area.width - width) / 2;
    let y = reading_row(area);
    let rows_above = usize::from((y + 1).saturating_sub(area.y + GAP));
    let rows_below = usize::from(area.bottom().saturating_sub(y + GAP));

    let (above, below) = lines(
        doc,
        position,
        usize::from(width),
        rows_above,
        rows_below,
        theme,
    );
    for (i, row) in above.iter().take(rows_above).enumerate() {
        let shown = |unit: usize| unit < position;
        draw_row(row, x, y - GAP - i as u16, width, i, shown, theme, buf);
    }
    for (i, row) in below.iter().take(rows_below).enumerate() {
        let shown = |unit: usize| unit > position;
        draw_row(row, x, y + GAP + i as u16, width, i, shown, theme, buf);
    }
}

/// The lines above the reading line, nearest first, and those below it,
/// nearest first. Both start with the line holding `position`, at least
/// `above` and `below` lines when the document has them.
fn lines(
    doc: &Document,
    position: usize,
    width: usize,
    above: usize,
    below: usize,
    theme: &Theme,
) -> (Vec<Row>, Vec<Row>) {
    let current = doc
        .paragraphs
        .partition_point(|&start| start <= position)
        .saturating_sub(1);
    let rows = paragraph_rows(doc, current, width, theme);
    // The line with the first token at or after `position`; the last line
    // if every token is before it.
    let mark = rows
        .iter()
        .position(|row| row.last().is_some_and(|(unit, ..)| *unit >= position))
        .unwrap_or(rows.len().saturating_sub(1));

    let mut up: Vec<Row> = rows[..=mark.min(rows.len().saturating_sub(1))]
        .iter()
        .rev()
        .cloned()
        .collect();
    let mut k = current;
    while up.len() < above && k > 0 {
        if gap_before(doc, k) {
            up.push(Vec::new());
        }
        k -= 1;
        up.extend(paragraph_rows(doc, k, width, theme).into_iter().rev());
    }

    let mut down: Vec<Row> = rows.into_iter().skip(mark).collect();
    let mut k = current;
    while down.len() < below && k + 1 < doc.paragraphs.len() {
        k += 1;
        if gap_before(doc, k) {
            down.push(Vec::new());
        }
        down.extend(paragraph_rows(doc, k, width, theme));
    }
    (up, down)
}

/// Units of paragraph `k`.
fn paragraph(doc: &Document, k: usize) -> std::ops::Range<usize> {
    let start = doc.paragraphs[k];
    let end = doc
        .paragraphs
        .get(k + 1)
        .copied()
        .unwrap_or(doc.units.len());
    start..end
}

/// Paragraph `k` wrapped greedily to `width` columns. A token wider than
/// the line gets a line of its own and is cut when drawn.
fn paragraph_rows(doc: &Document, k: usize, width: usize, theme: &Theme) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut row: Row = Vec::new();
    let mut used = 0;
    for unit in paragraph(doc, k) {
        let Some((text, style)) = unit_token(&doc.units[unit], theme) else {
            continue;
        };
        let w = text.width();
        if !row.is_empty() && used + 1 + w > width {
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
        used += w + usize::from(!row.is_empty());
        row.push((unit, text, style));
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(row);
    }
    rows
}

/// Whether a blank line separates paragraph `k` from the one before: after
/// a paragraph or section break, and around headings and blocks. List
/// items follow each other directly.
fn gap_before(doc: &Document, k: usize) -> bool {
    if k == 0 {
        return false;
    }
    let standalone = |unit: usize| {
        matches!(
            doc.units.get(unit),
            Some(Unit::Heading { .. } | Unit::Block(_))
        )
    };
    let prev = paragraph(doc, k - 1);
    standalone(prev.start)
        || standalone(doc.paragraphs[k])
        || doc.units[prev]
            .iter()
            .any(|u| matches!(u, Unit::Break(BreakKind::Paragraph | BreakKind::Section)))
}

/// Draws one line at row `y` from column `x`, showing only the tokens
/// whose unit passes `shown`; the others stay blank but keep their room.
/// `distance` is the line's place counting out from the reading line.
#[allow(clippy::too_many_arguments)]
fn draw_row(
    row: &Row,
    x: u16,
    y: u16,
    width: u16,
    distance: usize,
    shown: impl Fn(usize) -> bool,
    theme: &Theme,
    buf: &mut Buffer,
) {
    let right = x + width;
    let mut col = x;
    for (i, (unit, text, style)) in row.iter().enumerate() {
        if i > 0 {
            col = col.saturating_add(1);
        }
        if col >= right {
            break;
        }
        if shown(*unit) {
            let mut style = style.fg(theme.dim);
            if distance >= FAINT_FROM {
                style = style.add_modifier(Modifier::DIM);
            }
            buf.set_stringn(col, y, text, usize::from(right - col), style);
        }
        col = col.saturating_add(text.width().min(usize::from(u16::MAX)) as u16);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Format, SourceMeta};
    use crate::normalize::NormalizeOptions;

    fn doc(text: &str) -> Document {
        let units = crate::parse::text::units(text, &NormalizeOptions::default());
        Document::new(units, SourceMeta::new(None, Format::Text, b""))
    }

    fn md(text: &str) -> Document {
        let units = crate::parse::markdown::units(text, &NormalizeOptions::default());
        Document::new(units, SourceMeta::new(None, Format::Markdown, b""))
    }

    fn draw(doc: &Document, position: usize, w: u16, h: u16) -> Buffer {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        render(doc, position, area, &mut buf, &Theme::default());
        buf
    }

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect::<String>()
    }

    /// Unit index of the word `text`.
    fn word(doc: &Document, text: &str) -> usize {
        doc.units
            .iter()
            .position(|u| matches!(u, Unit::Word(w) if w.text == text))
            .unwrap()
    }

    #[test]
    fn current_line_is_split_around_the_current_word() {
        let d = doc("one two three four five");
        let buf = draw(&d, word(&d, "three"), 40, 11);
        let y = 5;
        let above = row(&buf, y - 2);
        let below = row(&buf, y + 2);
        assert_eq!(above.trim(), "one two");
        assert_eq!(below.trim(), "four five");
        // Same columns in both copies; the current word's slot is blank.
        let col = |s: &str, w: &str| s.find(w).unwrap();
        let line = "one two three four five";
        let start = col(&above, "one");
        assert_eq!(col(&below, "four"), start + line.find("four").unwrap());
        let slot = start + line.find("three").unwrap();
        assert_eq!(&above[slot..slot + 5], "     ");
        assert_eq!(&below[slot..slot + 5], "     ");
        // The reading row and the guide rows are left alone.
        for r in y - 1..=y + 1 {
            assert_eq!(row(&buf, r).trim(), "");
        }
    }

    #[test]
    fn wrapping_does_not_shift_as_reading_moves_on() {
        let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa \
                    lambda mu nu xi omicron pi rho sigma tau upsilon";
        let d = doc(text);
        let all = |p| {
            let (up, down) = lines(&d, p, 20, 50, 50, &Theme::default());
            let mut rows: Vec<Vec<usize>> = up
                .into_iter()
                .rev()
                .chain(down.into_iter().skip(1))
                .map(|r| r.into_iter().map(|(u, ..)| u).collect())
                .collect();
            rows.retain(|r| !r.is_empty());
            rows
        };
        let first = all(word(&d, "alpha"));
        assert!(first.len() > 2);
        for w in ["delta", "kappa", "sigma", "upsilon"] {
            assert_eq!(all(word(&d, w)), first, "at {w}");
        }
    }

    #[test]
    fn paragraphs_are_separated_by_a_blank_line_and_list_items_are_not() {
        let d = doc("first para.\n\nsecond para.");
        let buf = draw(&d, word(&d, "second"), 40, 11);
        // Row 3 is the current line's upper copy, empty at its first word.
        assert_eq!(row(&buf, 3).trim(), "");
        assert_eq!(row(&buf, 2).trim(), "", "blank line between paragraphs");
        assert_eq!(row(&buf, 1).trim(), "first para.");
        assert_eq!(row(&buf, 7).trim(), "para.");

        let d = md("Intro.\n\n- apple\n- banana\n- cherry\n");
        let buf = draw(&d, word(&d, "banana"), 40, 13);
        let y = 6;
        assert_eq!(row(&buf, y - 2).trim(), "•");
        assert_eq!(row(&buf, y - 3).trim(), "• apple");
        assert_eq!(row(&buf, y - 4).trim(), "");
        assert_eq!(row(&buf, y - 5).trim(), "Intro.");
        assert_eq!(row(&buf, y + 3).trim(), "• cherry");
    }

    #[test]
    fn blocks_and_headings_show_in_place() {
        let d = md("# Title\n\nBefore.\n\n```rust\nfn x() {}\n```\n\nAfter words.");
        assert!(d.units.iter().any(|u| matches!(u, Unit::Block(_))));
        let buf = draw(&d, word(&d, "After"), 50, 19);
        let y = 9;
        assert_eq!(row(&buf, y - 2).trim(), "");
        assert_eq!(row(&buf, y - 3).trim(), "");
        assert!(row(&buf, y - 4).contains("⟨code · rust · 1 line⟩"));
        assert_eq!(row(&buf, y - 6).trim(), "Before.");
        assert_eq!(row(&buf, y - 8).trim(), "Title");
        assert_eq!(row(&buf, y + 2).trim(), "words.");
    }

    #[test]
    fn start_and_end_of_the_document() {
        let d = doc("only words here");
        let buf = draw(&d, 0, 40, 11);
        for r in 0..5 {
            assert_eq!(row(&buf, r).trim(), "");
        }
        assert_eq!(row(&buf, 7).trim(), "words here");
        let last = word(&d, "here");
        let buf = draw(&d, last, 40, 11);
        assert_eq!(row(&buf, 3).trim(), "only words");
        for r in 6..11 {
            assert_eq!(row(&buf, r).trim(), "");
        }
    }

    #[test]
    fn far_lines_are_fainter() {
        let d = doc("aa bb cc dd ee ff gg hh ii jj kk ll mm nn oo pp");
        // A 12-column text area: three words per line.
        let buf = draw(&d, word(&d, "nn"), 16, 21);
        let y = 10;
        let faint = |r: u16| {
            let line = row(&buf, r);
            let x = line.find(|c: char| c != ' ').unwrap() as u16;
            buf[(x, r)].modifier.contains(Modifier::DIM)
        };
        assert!(!faint(y - 2), "current line is not faint");
        assert!(!faint(y - 3), "the line before it is not faint");
        assert!(faint(y - 4), "farther lines are faint");
        assert!(faint(y - 5));
    }

    #[test]
    fn tiny_and_offset_areas_do_not_panic() {
        let d = doc("Naïve 日本語 supercalifragilisticexpialidocious word.\n\nMore here.");
        for w in 0..30 {
            for h in 0..12 {
                for p in 0..d.units.len() {
                    let mut buf = Buffer::empty(Rect::new(0, 0, 30, 12));
                    render(&d, p, Rect::new(3, 2, w, h), &mut buf, &Theme::default());
                }
            }
        }
        let empty = Document::new(Vec::new(), SourceMeta::new(None, Format::Text, b""));
        draw(&empty, 0, 40, 11);
    }
}
