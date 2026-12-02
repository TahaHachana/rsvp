//! Peek: the current paragraph as wrapped text, with the current word
//! highlighted (spec › Navigation).
//!
//! The text sits in a centred column. A paragraph taller than the screen
//! scrolls so the line with the current word stays in the middle.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::{block_label, Theme};
use crate::model::{BreakKind, Unit};

/// Widest the text column gets, for comfortable reading.
pub const MAX_COLUMN: u16 = 72;
const TITLE: &str = "peek · p or Esc to return";

/// One wrapped token: its text and style.
pub type Token = (String, Style);

/// How a unit reads as text, with its style: words keep their inline
/// style, headings are bold accent, list items are `•` and blocks their
/// label. Breaks have no text. Shared with the context lines.
pub fn unit_token(unit: &Unit, theme: &Theme) -> Option<Token> {
    let token = match unit {
        Unit::Word(w) => {
            let mut style = Style::default();
            if w.style.bold {
                style = style.add_modifier(Modifier::BOLD);
            }
            if w.style.italic {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if w.style.link {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            if w.style.code {
                style = style.fg(theme.code);
            }
            (w.text.clone(), style)
        }
        Unit::Heading { text, .. } => (
            text.clone(),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Unit::Break(BreakKind::ListItem) => ("•".to_owned(), Style::default().fg(theme.accent)),
        Unit::Block(block) => (
            format!("⟨{}⟩", block_label(block)),
            Style::default().fg(theme.dim),
        ),
        Unit::Break(_) => return None,
    };
    Some(token)
}

/// Turns the paragraph's units into styled tokens. Returns the tokens and
/// the index of the current unit's token, if it has one.
fn tokens(units: &[Unit], current: usize, theme: &Theme) -> (Vec<Token>, Option<usize>) {
    let mut out = Vec::new();
    let mut current_token = None;
    for (i, unit) in units.iter().enumerate() {
        let Some(token) = unit_token(unit, theme) else {
            continue;
        };
        if i == current {
            current_token = Some(out.len());
        }
        out.push(token);
    }
    if let Some(i) = current_token {
        let style = &mut out[i].1;
        *style = style
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    }
    (out, current_token)
}

/// Greedy word wrap to `width` columns. Returns the lines and the line
/// holding token `mark`. A token wider than the line gets a line of its
/// own and is cut when drawn.
fn wrap(tokens: Vec<Token>, width: usize, mark: Option<usize>) -> (Vec<Line<'static>>, usize) {
    let mut lines = Vec::new();
    let mut line: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    let mut mark_line = 0;
    for (i, (text, style)) in tokens.into_iter().enumerate() {
        let w = text.width();
        if !line.is_empty() && used + 1 + w > width {
            lines.push(Line::from(std::mem::take(&mut line)));
            used = 0;
        }
        if !line.is_empty() {
            line.push(Span::raw(" "));
            used += 1;
        }
        if Some(i) == mark {
            mark_line = lines.len();
        }
        line.push(Span::styled(text, style));
        used += w;
    }
    if !line.is_empty() {
        lines.push(Line::from(line));
    }
    (lines, mark_line)
}

/// Draws the peek view of `units` with unit `current` highlighted.
pub fn render(units: &[Unit], current: usize, area: Rect, buf: &mut Buffer, theme: &Theme) {
    let area = area.intersection(buf.area);
    if area.width < 3 || area.height < 3 {
        return;
    }
    let width = area.width.saturating_sub(4).clamp(1, MAX_COLUMN);
    let x = area.x + (area.width - width) / 2;

    // Title on the top row; the text below it.
    buf.set_stringn(
        x,
        area.y,
        TITLE,
        usize::from(width),
        Style::default().fg(theme.dim),
    );
    let body = Rect {
        x,
        y: area.y + 2,
        width,
        height: area.height - 2,
    };

    let (tokens, mark) = tokens(units, current, theme);
    let (lines, mark_line) = wrap(tokens, usize::from(width), mark);
    let rows = usize::from(body.height);
    // Centre the text vertically if it fits; otherwise keep the current
    // line in the middle, without scrolling past either end.
    let (top, offset) = if lines.len() <= rows {
        (0, (rows - lines.len()) / 2)
    } else {
        let top = mark_line.saturating_sub(rows / 2).min(lines.len() - rows);
        (top, 0)
    };
    for (i, line) in lines.iter().skip(top).take(rows - offset).enumerate() {
        let y = body.y + (offset + i) as u16;
        buf.set_line(body.x, y, line, body.width);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize::{self, NormalizeOptions};
    use ratatui::style::Color;

    fn words(text: &str) -> Vec<Unit> {
        normalize::words(text, Default::default(), &NormalizeOptions::default())
            .into_iter()
            .map(Unit::Word)
            .collect()
    }

    fn draw(units: &[Unit], current: usize, w: u16, h: u16) -> Buffer {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        render(units, current, area, &mut buf, &Theme::default());
        buf
    }

    fn rows(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim()
                    .to_owned()
            })
            .collect()
    }

    /// Finds `word` on screen and returns its first cell's position.
    fn find(buf: &Buffer, word: &str) -> (u16, u16) {
        for y in 0..buf.area.height {
            let row: Vec<&str> = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            let joined = row.concat();
            if let Some(byte) = joined.find(word) {
                return (joined[..byte].chars().count() as u16, y);
            }
        }
        panic!("{word:?} not on screen");
    }

    #[test]
    fn shows_the_paragraph_wrapped_with_the_current_word_highlighted() {
        let units = words("The quick brown fox jumps over the lazy dog near the riverbank today.");
        let buf = draw(&units, 3, 40, 12); // "fox"
        let text: Vec<String> = rows(&buf).into_iter().filter(|r| !r.is_empty()).collect();
        assert_eq!(text[0], TITLE);
        // Column is 36 wide: two wrapped lines.
        assert_eq!(text[1], "The quick brown fox jumps over the");
        assert_eq!(text[2], "lazy dog near the riverbank today.");
        let (x, y) = find(&buf, "fox");
        let cell = &buf[(x, y)];
        assert_eq!(cell.fg, Color::Red);
        assert!(cell
            .modifier
            .contains(Modifier::BOLD | Modifier::UNDERLINED));
        let (x, y) = find(&buf, "quick");
        assert_eq!(buf[(x, y)].fg, Color::Reset, "other words are plain");
    }

    #[test]
    fn long_paragraph_scrolls_to_keep_the_current_line_in_view() {
        let text: String = (0..300).map(|i| format!("w{i} ")).collect();
        let units = words(&text);
        let buf = draw(&units, 250, 40, 12);
        let (_, y) = find(&buf, "w250");
        assert!((5..=8).contains(&y), "current line near the middle, at {y}");
        assert!(!rows(&buf).iter().any(|r| r.starts_with("w0 ")));

        // Near the start, no scrolling past the top.
        let buf = draw(&units, 0, 40, 12);
        assert_eq!(find(&buf, "w0 ").1, 2);
    }

    #[test]
    fn headings_cues_and_blocks_appear_as_text() {
        let mut units = vec![
            Unit::Heading {
                level: 2,
                text: "Title".into(),
            },
            Unit::Break(BreakKind::ListItem),
        ];
        units.extend(words("item"));
        units.push(Unit::Break(BreakKind::QuoteStart));
        units.push(Unit::Block(crate::model::Block::Math {
            tex: "x".into(),
            display: true,
        }));
        let buf = draw(&units, 2, 60, 10);
        let text = rows(&buf).join("\n");
        assert!(text.contains("Title • item ⟨math⟩"), "{text}");
    }

    #[test]
    fn wrap_puts_an_overlong_token_on_its_own_line() {
        let tokens = vec![
            ("a".to_owned(), Style::default()),
            ("x".repeat(20), Style::default()),
            ("b".to_owned(), Style::default()),
        ];
        let (lines, mark) = wrap(tokens, 10, Some(2));
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert_eq!(text, ["a".to_owned(), "x".repeat(20), "b".to_owned()]);
        assert_eq!(mark, 2);
    }

    #[test]
    fn tiny_areas_do_not_panic() {
        let units = words("some words here");
        for (w, h) in [(0, 0), (1, 1), (2, 5), (3, 3), (5, 4), (40, 3)] {
            draw(&units, 1, w, h);
        }
    }
}
