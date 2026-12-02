//! Help overlay: the keybindings, drawn over whatever is on screen.

use ratatui::buffer::Buffer;
use ratatui::layout::{Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block as Border, Clear, Widget};
use unicode_width::UnicodeWidthStr;

use super::Theme;

/// `(keys, what they do)`, in the order shown.
pub const KEYS: &[(&str, &str)] = &[
    ("Space", "Play / pause; leave a block"),
    ("+ / -", "Faster / slower by 25 wpm"),
    ("↑ / ↓", "Same, outside an open block"),
    ("← / →", "Back / forward one word"),
    ("⇧← / ⇧→", "Back / forward one sentence"),
    ("[ / ]", "Previous / next paragraph"),
    ("{ / }", "Previous / next heading"),
    ("g 42 ⏎", "Jump to 42%"),
    ("t", "Table of contents"),
    ("p", "Peek at the paragraph"),
    ("j k ↑ ↓", "Scroll an open block"),
    ("h l", "Scroll an open block sideways"),
    ("b", "Next policy for this block type"),
    ("e", "Open the last skipped block"),
    ("c", "Context lines above and below"),
    ("f", "Focus mode (hide the bars)"),
    ("?", "This help"),
    ("q", "Quit (saves your place)"),
];

const TITLE: &str = " keys ";
const HINT: &str = " ? or Esc ";
const GAP: usize = 2;

/// Draws the help box centred in `area`, clearing what is under it. Rows
/// that do not fit are left out, with the last row saying so.
pub fn render(area: Rect, buf: &mut Buffer, theme: &Theme) {
    let area = area.intersection(buf.area);
    let key_w = KEYS.iter().map(|(k, _)| k.width()).max().unwrap_or(0);
    let text_w = KEYS.iter().map(|(_, t)| t.width()).max().unwrap_or(0);
    // Border and one column of padding on each side.
    let want_w = (key_w + GAP + text_w + 4) as u16;
    let want_h = (KEYS.len() + 2) as u16;
    let width = want_w.min(area.width);
    let height = want_h.min(area.height);
    if width < 8 || height < 3 {
        return;
    }
    let rect = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    Clear.render(rect, buf);
    let dim = Style::default().fg(theme.dim);
    let border = Border::bordered()
        .border_style(dim)
        .title(Line::styled(TITLE, Style::default().fg(theme.accent)))
        .title_top(Line::styled(HINT, dim).right_aligned());
    let inner = border.inner(rect).inner(Margin::new(1, 0));
    border.render(rect, buf);

    let rows = usize::from(inner.height);
    let cut = KEYS.len() > rows;
    let shown = if cut { rows.saturating_sub(1) } else { rows };
    for (i, (keys, text)) in KEYS.iter().take(shown).enumerate() {
        let line = Line::from(vec![
            // Pad by display width: arrows and `⏎` are several bytes.
            Span::styled(
                format!("{keys}{}", " ".repeat(key_w + GAP - keys.width())),
                Style::default().fg(theme.accent),
            ),
            Span::raw(*text),
        ]);
        buf.set_line(inner.x, inner.y + i as u16, &line, inner.width);
    }
    if cut {
        let y = inner.y + shown as u16;
        buf.set_stringn(
            inner.x,
            y,
            "… (taller terminal for more)",
            usize::from(inner.width),
            dim,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(w: u16, h: u16) -> Vec<String> {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::filled(area, ratatui::buffer::Cell::new("x"));
        render(area, &mut buf, &Theme::default());
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn lists_every_key_aligned_in_a_box() {
        let rows = draw(80, 24);
        let text = rows.join("\n");
        assert!(text.contains(" keys "), "{text}");
        assert!(text.contains("? or Esc"), "{text}");
        for (keys, what) in KEYS {
            let row = rows
                .iter()
                .find(|r| r.contains(what))
                .unwrap_or_else(|| panic!("{what:?} missing:\n{text}"));
            assert!(row.contains(keys), "{row}");
        }
        // Descriptions start in one column.
        let col = |what: &str| {
            let row = rows.iter().find(|r| r.contains(what)).unwrap();
            row[..row.find(what).unwrap()].chars().count()
        };
        assert_eq!(col("Play / pause"), col("Back / forward one sentence"));
        assert_eq!(col("Play / pause"), col("Jump to 42%"));
    }

    #[test]
    fn clears_what_is_under_the_box() {
        let rows = draw(80, 24);
        let inside = &rows[12];
        let start = inside.find('│').unwrap() + '│'.len_utf8();
        let end = inside.rfind('│').unwrap();
        assert!(!inside[start..end].contains('x'), "{inside}");
    }

    #[test]
    fn short_terminal_cuts_rows_and_says_so() {
        let text = draw(60, 10).join("\n");
        assert!(text.contains("taller terminal"), "{text}");
        assert!(text.contains("Play / pause"));
        assert!(!text.contains("Quit (saves"));
    }

    #[test]
    fn tiny_areas_do_not_panic() {
        for (w, h) in [(0, 0), (1, 1), (7, 3), (8, 3), (20, 4), (40, 10)] {
            draw(w, h);
        }
    }
}
