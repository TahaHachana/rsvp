//! Sections UI: the chapter card shown when playback pauses at a new
//! chapter, and the table-of-contents overlay (`t`).

use ratatui::buffer::Buffer;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block as Border, Clear, Widget};
use unicode_width::UnicodeWidthStr;

use super::reader::fit;
use super::Theme;
use crate::player::Player;

const TITLE: &str = " contents ";
const HINT: &str = " ⏎ jump · t or Esc ";
/// Marks the section being read.
const HERE: &str = "▸ ";
/// Widest the overlay gets.
const MAX_WIDTH: u16 = 72;

/// The open table of contents: the selected entry and the first one shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TocState {
    pub selected: usize,
    pub top: usize,
    /// Entries visible at the last draw, for paging.
    pub rows: usize,
}

impl TocState {
    /// Opens on entry `selected`.
    pub fn new(selected: usize) -> Self {
        Self {
            selected,
            top: 0,
            rows: 10,
        }
    }

    /// Moves the selection by `delta` entries, within `0..len`.
    pub fn select_by(&mut self, delta: isize, len: usize) {
        let last = len.saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(delta).min(last);
    }

    pub fn select(&mut self, index: usize, len: usize) {
        self.selected = index.min(len.saturating_sub(1));
    }
}

/// Draws the table of contents centred in `area` over what is there:
/// entries indented by level, the section being read marked with `▸`, the
/// selection highlighted and kept in view, and each entry's start
/// percentage on the right.
pub fn render_toc(
    player: &Player,
    state: &mut TocState,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) {
    let area = area.intersection(buf.area);
    let toc = &player.document().toc;
    if toc.is_empty() || area.width < 12 || area.height < 3 {
        return;
    }
    let len = player.document().units.len().max(1);
    let top_level = toc.iter().map(|s| s.level).min().unwrap_or(1);
    let current = player.current_section();
    let rows: Vec<(String, String)> = toc
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mark = if Some(i) == current { HERE } else { "  " };
            let indent = "  ".repeat(usize::from(s.level - top_level));
            (
                format!("{mark}{indent}{}", s.title),
                format!("{}%", s.unit * 100 / len),
            )
        })
        .collect();

    let widest = rows
        .iter()
        .map(|(t, p)| t.width() + 2 + p.width())
        .max()
        .unwrap_or(0);
    let want_w = (widest.max(TITLE.width() + HINT.width()) + 4) as u16;
    let width = want_w.min(MAX_WIDTH).min(area.width);
    let height = ((rows.len() + 2) as u16).min(area.height);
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

    // Keep the selection in view.
    let visible = usize::from(inner.height).max(1);
    state.rows = visible;
    state.selected = state.selected.min(rows.len() - 1);
    if state.selected < state.top {
        state.top = state.selected;
    } else if state.selected >= state.top + visible {
        state.top = state.selected + 1 - visible;
    }
    state.top = state.top.min(rows.len().saturating_sub(visible));

    let col = usize::from(inner.width);
    for (row, (i, (title, pct))) in rows
        .iter()
        .enumerate()
        .skip(state.top)
        .take(visible)
        .enumerate()
    {
        let y = inner.y + row as u16;
        let mut style = Style::default();
        if Some(i) == current {
            style = style.fg(theme.accent);
        }
        if i == state.selected {
            style = style.add_modifier(Modifier::REVERSED);
        }
        // Title cut to leave room for the percentage.
        let room = col.saturating_sub(pct.width() + 1);
        let title = fit(title, room);
        let line = format!(
            "{title}{}{pct}",
            " ".repeat(col - title.width() - pct.width())
        );
        buf.set_stringn(inner.x, y, &line, col, style);
        // The percentage stays dim unless the row is highlighted.
        if i != state.selected {
            let x = inner.x + (col - pct.width()) as u16;
            buf.set_stringn(x, y, pct, pct.width(), dim);
        }
    }
}

const CARD_HINT: &str = "Space ▸ continue";

/// Draws the chapter card centred in `area`: "n of total", the title, and
/// how to continue. The position doesn't say "Chapter": it counts every
/// top-level entry, Preface and appendices included, so "Chapter 3" could
/// sit above a title saying "Chapter 1".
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
        (format!("{number} of {total}"), dim),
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
        assert_eq!(text, ["3 of 12", "Ownership", "Space ▸ continue"]);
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

    fn book_player() -> Player {
        use crate::blocks::BlockSettings;
        use crate::model::{Document, Format, SourceMeta};
        use crate::normalize::NormalizeOptions;
        use crate::timing::Timing;
        let md = format!(
            "# Preface\n\n{w}\n\n# Chapter 1\n\n{w}\n\n## 1.1 First Steps\n\n{w}\n\n# Chapter 2\n\n{w}",
            w = "word ".repeat(20)
        );
        let units = crate::parse::markdown::units(&md, &NormalizeOptions::default());
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        Player::new(doc, Timing::default(), BlockSettings::default(), 300)
    }

    fn draw_toc(player: &Player, state: &mut TocState, w: u16, h: u16) -> (Buffer, Vec<String>) {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::filled(area, ratatui::buffer::Cell::new("x"));
        render_toc(player, state, area, &mut buf, &Theme::default());
        let rows = (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        (buf, rows)
    }

    #[test]
    fn toc_lists_entries_indented_with_the_current_one_marked() {
        let mut p = book_player();
        let sub = p.document().toc[2].unit;
        p.jump_to(sub + 3, std::time::Instant::now());
        let mut state = TocState::new(2);
        let (buf, rows) = draw_toc(&p, &mut state, 80, 24);
        let text = rows.join("\n");
        assert!(
            text.contains(" contents ") && text.contains("t or Esc"),
            "{text}"
        );
        let row = |title: &str| rows.iter().position(|r| r.contains(title)).unwrap();
        assert!(
            rows[row("Preface")].contains("│   Preface"),
            "{}",
            rows[row("Preface")]
        );
        assert!(
            rows[row("1.1 First Steps")].contains("│ ▸   1.1 First Steps"),
            "indented and marked"
        );
        assert!(rows[row("Chapter 2")]
            .trim_end_matches(['│', 'x'])
            .trim_end()
            .ends_with('%'));
        // The selected row is highlighted.
        let y = row("1.1 First Steps") as u16;
        let x = rows[y as usize].chars().position(|c| c == '▸').unwrap() as u16;
        assert!(buf[(x, y)].modifier.contains(Modifier::REVERSED));
        assert_eq!(
            buf[(x, y)].fg,
            ratatui::style::Color::Red,
            "current section in accent"
        );
    }

    #[test]
    fn toc_scrolls_to_keep_the_selection_in_view() {
        use crate::blocks::BlockSettings;
        use crate::model::{Document, Format, SourceMeta};
        use crate::normalize::NormalizeOptions;
        use crate::timing::Timing;
        let md: String = (0..60).map(|i| format!("# Part {i}\n\ntext\n\n")).collect();
        let units = crate::parse::markdown::units(&md, &NormalizeOptions::default());
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        let p = Player::new(doc, Timing::default(), BlockSettings::default(), 300);
        let mut state = TocState::new(45);
        let (_, rows) = draw_toc(&p, &mut state, 60, 20);
        let text = rows.join("\n");
        assert!(
            text.contains("Part 45") && !text.contains("Part 0 "),
            "{text}"
        );
        assert_eq!(state.rows, 18);
        state.select_by(-100, 60);
        draw_toc(&p, &mut state, 60, 20);
        assert_eq!((state.selected, state.top), (0, 0));
        state.select_by(1000, 60);
        assert_eq!(state.selected, 59);
    }

    #[test]
    fn toc_in_tiny_areas_is_safe() {
        let p = book_player();
        for (w, h) in [(0, 0), (1, 1), (11, 2), (12, 3), (20, 4), (40, 10)] {
            draw_toc(&p, &mut TocState::new(3), w, h);
        }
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
