//! Sections UI: the chapter card shown when playback pauses at a new
//! chapter.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthStr;

use super::reader::fit;
use super::Theme;

const CARD_HINT: &str = "Space ▸ continue";

/// Draws the chapter card centred in `area`: "Chapter n of total", the
/// title, and how to continue.
pub fn render_card(
    number: usize,
    total: usize,
    title: &str,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) {
    let area = area.intersection(buf.area);
    if area.is_empty() {
        return;
    }
    let dim = Style::default().fg(theme.dim);
    let title_style = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    let rows = [
        (format!("Chapter {number} of {total}"), dim),
        (String::new(), dim),
        (title.to_owned(), title_style),
        (String::new(), dim),
        (CARD_HINT.to_owned(), dim),
    ];
    let width = usize::from(area.width);
    let first = area.y + area.height.saturating_sub(rows.len() as u16) / 2;
    for (i, (text, style)) in rows.iter().enumerate() {
        let y = first + i as u16;
        if y >= area.bottom() {
            break;
        }
        let text = fit(text, width);
        let x = area.x + ((width - text.width()) / 2) as u16;
        buf.set_stringn(x, y, &text, width, *style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    fn draw(title: &str, w: u16, h: u16) -> Vec<String> {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        render_card(3, 12, title, area, &mut buf, &Theme::default());
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn card_shows_position_title_and_hint_centred() {
        let rows = draw("Ownership", 80, 22);
        let text: Vec<&str> = rows
            .iter()
            .map(String::as_str)
            .filter(|r| !r.is_empty())
            .collect();
        assert_eq!(text, ["Chapter 3 of 12", "Ownership", "Space ▸ continue"]);
        // Title in the middle row, accent and bold.
        let area = Rect::new(0, 0, 80, 22);
        let mut buf = Buffer::empty(area);
        render_card(3, 12, "Ownership", area, &mut buf, &Theme::default());
        let y = rows.iter().position(|r| r == "Ownership").unwrap() as u16;
        assert_eq!(y, 10);
        let x = (80 - 9) / 2;
        assert_eq!(buf[(x, y)].fg, Color::Red);
        assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn long_titles_are_cut_and_tiny_areas_are_safe() {
        let rows = draw(&"x".repeat(100), 40, 10);
        assert!(rows.iter().any(|r| r == &format!("{}…", "x".repeat(39))));
        for (w, h) in [(0, 0), (1, 1), (5, 2), (40, 3)] {
            draw("Title", w, h);
        }
    }
}
