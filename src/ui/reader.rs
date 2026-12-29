//! Reading line with the pinned pivot letter (spec › ORP, Layout).
//!
//! The pivot letter of every word lands on the same column, the
//! middle of the line, so the eye never moves. The rest of the word is laid out around
//! it, and faint guide marks sit above and below the pivot column.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{block_label, Theme};
use crate::blocks::{self, kind_name};
use crate::model::{Block, BreakKind, InlineStyle, Unit, Word};
use crate::player::View;

const GUIDE_ABOVE: &str = "╷";
const GUIDE_BELOW: &str = "╵";
const LIST_CUE: &str = "•";
const BLOCK_CUE: &str = "▸";
const QUOTE_MARK: &str = "▌";

pub struct Reader<'a> {
    view: View<'a>,
    theme: &'a Theme,
    guides: bool,
    quote: u8,
}

impl<'a> Reader<'a> {
    pub fn new(view: View<'a>, theme: &'a Theme) -> Self {
        Self {
            view,
            theme,
            guides: true,
            quote: 0,
        }
    }

    /// How many block quotes the unit is inside: one `▌` marker each, to
    /// the left of the reading line.
    pub fn quote(mut self, depth: u8) -> Self {
        self.quote = depth;
        self
    }

    /// Turns the guide marks above and below the pivot on or off.
    pub fn guides(mut self, on: bool) -> Self {
        self.guides = on;
        self
    }
}

/// Column of the pivot letter in `area`: the middle, where headings are
/// centred too, so the eye stays put between a heading and its text.
pub fn pivot_column(area: Rect) -> u16 {
    area.x + area.width / 2
}

/// Row of the reading line in `area`: the vertical middle.
pub fn reading_row(area: Rect) -> u16 {
    area.y + area.height / 2
}

impl Widget for Reader<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        // Draw only inside both `area` and the buffer: `Buffer::set_stringn`
        // does not bounds-check the row.
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        let y = reading_row(area);
        let pivot_x = pivot_column(area);
        let dim = Style::default().fg(self.theme.dim);
        let mut guides = self.guides;
        match self.view {
            View::Unit(Unit::Word(word)) => draw_word(word, area, pivot_x, y, self.theme, buf),
            View::Unit(Unit::Heading { text, .. }) => {
                let style = Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD);
                draw_centered(text, area, y, style, buf);
            }
            View::Unit(Unit::Break(BreakKind::ListItem)) => {
                buf.set_string(pivot_x, y, LIST_CUE, Style::default().fg(self.theme.accent));
            }
            View::Cue(kind) => {
                // The arrow sits on the pivot column, where the eye already is.
                buf.set_string(
                    pivot_x,
                    y,
                    BLOCK_CUE,
                    Style::default().fg(self.theme.accent),
                );
                if pivot_x + 2 < area.right() {
                    let room = usize::from(area.right() - pivot_x - 2);
                    buf.set_stringn(pivot_x + 2, y, kind_name(kind), room, dim);
                }
            }
            View::Line { block, index } => {
                guides = false;
                draw_block_line(block, index, area, y, buf);
            }
            // `ui::render` draws open blocks in the panel; the label is a fallback.
            View::Unit(Unit::Block(block)) | View::Placeholder(block) | View::Panel(block) => {
                guides = false;
                draw_centered(&format!("⟨{}⟩", block_label(block)), area, y, dim, buf);
            }
            // `ui::render` draws peek itself.
            View::Unit(Unit::Break(_))
            | View::Nothing
            | View::Peek { .. }
            | View::ChapterCard { .. } => guides = false,
        }
        if !matches!(
            self.view,
            View::Nothing | View::Peek { .. } | View::ChapterCard { .. }
        ) {
            draw_quote_marks(self.quote, area, pivot_x, y, dim, buf);
        }
        if guides {
            if y > area.y {
                buf.set_string(pivot_x, y - 1, GUIDE_ABOVE, dim);
            }
            if y + 1 < area.bottom() {
                buf.set_string(pivot_x, y + 1, GUIDE_BELOW, dim);
            }
        }
    }
}

/// Draws `depth` quote markers, two columns apart, from the left edge of
/// the reading line, as a bar three rows tall. Markers stop short of the
/// pivot column so they never cover it.
fn draw_quote_marks(depth: u8, area: Rect, pivot_x: u16, y: u16, style: Style, buf: &mut Buffer) {
    let rows = y.saturating_sub(1).max(area.y)..=(y + 1).min(area.bottom() - 1);
    for i in 0..u16::from(depth) {
        let x = area.x + 1 + 2 * i;
        if x + 1 >= pivot_x {
            break;
        }
        for row in rows.clone() {
            buf.set_string(x, row, QUOTE_MARK, style);
        }
    }
}

fn word_style(style: InlineStyle, theme: &Theme) -> Style {
    let mut s = Style::default();
    if style.bold {
        s = s.add_modifier(Modifier::BOLD);
    }
    if style.italic {
        s = s.add_modifier(Modifier::ITALIC);
    }
    if style.link {
        s = s.add_modifier(Modifier::UNDERLINED);
    }
    if style.code {
        s = s.fg(theme.code);
    }
    s
}

/// Draws a word with its pivot grapheme at `pivot_x`. Graphemes that do
/// not fit are cut: from the start on the left, from the end on the right.
fn draw_word(word: &Word, area: Rect, pivot_x: u16, y: u16, theme: &Theme, buf: &mut Buffer) {
    let graphemes: Vec<&str> = word.text.graphemes(true).collect();
    if graphemes.is_empty() {
        return;
    }
    let orp = word.orp.min(graphemes.len() - 1);
    let style = word_style(word.style, theme);

    // Left of the pivot, right-aligned against it.
    let room = usize::from(pivot_x - area.x);
    let mut start = orp;
    let mut width = 0;
    while start > 0 {
        let w = graphemes[start - 1].width();
        if width + w > room {
            break;
        }
        width += w;
        start -= 1;
    }
    // `width <= room`, which came from a u16.
    let left_x = pivot_x - width as u16;
    buf.set_string(left_x, y, graphemes[start..orp].concat(), style);

    // The pivot itself.
    let pivot = graphemes[orp];
    let right_edge = area.right();
    buf.set_stringn(
        pivot_x,
        y,
        pivot,
        usize::from(right_edge - pivot_x),
        style.fg(theme.accent),
    );

    // Right of the pivot, cut at the edge.
    let right_x = pivot_x.saturating_add(pivot.width().max(1) as u16);
    if right_x < right_edge {
        buf.set_stringn(
            right_x,
            y,
            graphemes[orp + 1..].concat(),
            usize::from(right_edge - right_x),
            style,
        );
    }
}

/// Draws line `index` of a block in `lines` mode. The block is centred as
/// a whole, by its widest line, so indentation lines up from one line to
/// the next. Lines wider than the area are cut at the right edge.
fn draw_block_line(block: &Block, index: usize, area: Rect, y: u16, buf: &mut Buffer) {
    let lines = blocks::lines(block);
    let Some(line) = lines.get(index) else {
        return;
    };
    let widest = lines.iter().map(|l| l.width()).max().unwrap_or(0);
    let pad = usize::from(area.width).saturating_sub(widest) / 2;
    // `pad < area.width`, which is a u16.
    let x = area.x + pad as u16;
    buf.set_stringn(x, y, line, usize::from(area.right() - x), Style::default());
}

/// Draws `text` centred on row `y`, ending in `…` if it is too wide.
fn draw_centered(text: &str, area: Rect, y: u16, style: Style, buf: &mut Buffer) {
    let max = usize::from(area.width);
    let fitted = fit(text, max);
    let pad = (max - fitted.width()) / 2;
    buf.set_stringn(area.x + pad as u16, y, &fitted, max, style);
}

/// `text` cut to at most `max` columns, with `…` marking a cut.
pub fn fit(text: &str, max: usize) -> String {
    if text.width() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut width = 0;
    for g in text.graphemes(true) {
        let w = g.width();
        if width + w > max - 1 {
            break;
        }
        out.push_str(g);
        width += w;
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, Pause};
    use crate::normalize::{self, NormalizeOptions};
    use ratatui::style::Color;

    fn render(unit: &Unit, w: u16, h: u16) -> Buffer {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        Reader::new(View::Unit(unit), &Theme::default()).render(area, &mut buf);
        buf
    }

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    fn words(text: &str) -> Vec<Word> {
        normalize::words(text, InlineStyle::default(), &NormalizeOptions::default())
    }

    #[test]
    fn pivot_stays_in_one_column_for_every_word() {
        let sample = "A quick \"Hello,\" naïve 日本語 3.14 don't (reading). \
                      internationalization supercalifragilisticexpialidocious 👍 …";
        for (w, h) in [(40, 10), (80, 24), (123, 41)] {
            let area = Rect::new(0, 0, w, h);
            let (x, y) = (pivot_column(area), reading_row(area));
            for word in words(sample) {
                let pivot = word.text.graphemes(true).nth(word.orp).unwrap().to_owned();
                let buf = render(&Unit::Word(word.clone()), w, h);
                let cell = &buf[(x, y)];
                assert_eq!(cell.symbol(), pivot, "{:?} at {w}×{h}", word.text);
                assert_eq!(cell.fg, Color::Red, "{:?} pivot colour", word.text);
            }
        }
    }

    #[test]
    fn word_is_laid_out_around_the_pivot() {
        let word = words("\"Hello,").remove(0); // pivot `e` at grapheme 2
        let buf = render(&Unit::Word(word), 80, 24);
        let (x, y) = (40, 12);
        assert_eq!(pivot_column(buf.area), x);
        let line = row(&buf, y);
        assert_eq!(&line[usize::from(x) - 2..], "\"Hello,");
        assert_eq!(buf[(x - 1, y)].fg, Color::Reset);
        assert_eq!(buf[(x + 1, y)].fg, Color::Reset);
    }

    #[test]
    fn wide_characters_keep_the_pivot_fixed() {
        // 日本語: pivot 本 at grapheme 1; 日 takes two columns to its left.
        let word = words("日本語").remove(0);
        let buf = render(&Unit::Word(word), 80, 24);
        let (x, y) = (40, 12);
        assert_eq!(buf[(x - 2, y)].symbol(), "日");
        assert_eq!(buf[(x, y)].symbol(), "本");
        assert_eq!(buf[(x + 2, y)].symbol(), "語");
    }

    #[test]
    fn guide_marks_above_and_below_the_pivot() {
        let buf = render(&Unit::Word(words("word").remove(0)), 80, 24);
        assert_eq!(buf[(40, 11)].symbol(), GUIDE_ABOVE);
        assert_eq!(buf[(40, 13)].symbol(), GUIDE_BELOW);
        assert_eq!(buf[(40, 11)].fg, Color::DarkGray);

        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        let word = Unit::Word(words("word").remove(0));
        Reader::new(View::Unit(&word), &Theme::default())
            .guides(false)
            .render(area, &mut buf);
        assert_eq!(buf[(40, 11)].symbol(), " ");
    }

    #[test]
    fn overlong_word_is_cut_at_both_edges() {
        let long = "a".repeat(30) + "B" + &"c".repeat(80);
        let word = Word {
            orp: 30,
            text: long,
            pause: Pause::None,
            style: InlineStyle::default(),
        };
        let buf = render(&Unit::Word(word), 40, 10);
        // Pivot at column 20; 20 `a`s fit to its left, the `c`s fill the rest.
        assert_eq!(row(&buf, 5), "a".repeat(20) + "B" + &"c".repeat(19));
    }

    #[test]
    fn inline_styles() {
        let style = InlineStyle {
            bold: true,
            link: true,
            ..InlineStyle::default()
        };
        let word =
            Unit::Word(normalize::words("linked", style, &NormalizeOptions::default()).remove(0));
        let buf = render(&word, 80, 24);
        let cell = &buf[(39, 12)];
        assert!(cell
            .modifier
            .contains(Modifier::BOLD | Modifier::UNDERLINED));

        let code = InlineStyle {
            code: true,
            ..InlineStyle::default()
        };
        let word =
            Unit::Word(normalize::words("foo()", code, &NormalizeOptions::default()).remove(0));
        let buf = render(&word, 80, 24);
        assert_eq!(buf[(39, 12)].fg, Color::Cyan);
        assert_eq!(buf[(40, 12)].fg, Color::Red, "pivot stays accent");
    }

    #[test]
    fn heading_is_centred_bold_accent_and_fitted() {
        let heading = Unit::Heading {
            level: 1,
            text: "Ownership".to_owned(),
        };
        let buf = render(&heading, 41, 10);
        assert_eq!(row(&buf, 5), " ".repeat(16) + "Ownership");
        assert!(buf[(16, 5)].modifier.contains(Modifier::BOLD));
        assert_eq!(buf[(16, 5)].fg, Color::Red);

        let long = Unit::Heading {
            level: 1,
            text: "x".repeat(60),
        };
        assert_eq!(row(&render(&long, 40, 10), 5), "x".repeat(39) + "…");
    }

    #[test]
    fn headings_are_centred_on_the_pivot_column() {
        for w in [40, 41, 80, 123] {
            for text in ["Intro", "Ownership and borrowing", "Even"] {
                let heading = Unit::Heading {
                    level: 1,
                    text: text.to_owned(),
                };
                let buf = render(&heading, w, 10);
                let line = row(&buf, 5);
                let start = line.len() - line.trim_start().len();
                let middle = start + text.len() / 2;
                let pivot = usize::from(pivot_column(buf.area));
                assert!(middle.abs_diff(pivot) <= 1, "{text:?} at width {w}");
            }
        }
    }

    #[test]
    fn list_cue_and_block_placeholder() {
        let buf = render(&Unit::Break(BreakKind::ListItem), 80, 24);
        assert_eq!(buf[(40, 12)].symbol(), LIST_CUE);

        let block = Unit::Block(Block::Code {
            lang: Some("rust".to_owned()),
            lines: vec![String::new(); 14],
        });
        assert!(row(&render(&block, 80, 24), 12).contains("⟨code · rust · 14 lines⟩"));
    }

    fn render_view(view: View, w: u16, h: u16) -> Buffer {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        Reader::new(view, &Theme::default()).render(area, &mut buf);
        buf
    }

    #[test]
    fn block_cue_sits_on_the_pivot_column() {
        let buf = render_view(View::Cue(crate::model::BlockKind::Code), 80, 24);
        assert_eq!(buf[(40, 12)].symbol(), BLOCK_CUE);
        assert_eq!(buf[(40, 12)].fg, Color::Red);
        assert_eq!(row(&buf, 12).trim(), "▸ code");
        assert_eq!(
            buf[(40, 11)].symbol(),
            GUIDE_ABOVE,
            "guides stay for the cue"
        );
    }

    #[test]
    fn lines_mode_centres_the_block_and_keeps_indentation() {
        let block = Block::Code {
            lang: None,
            lines: vec!["fn main() {".into(), "    go();".into(), "}".into()],
        };
        // Widest line is 11 columns; (80 - 11) / 2 = 34.
        let first = render_view(
            View::Line {
                block: &block,
                index: 0,
            },
            80,
            24,
        );
        assert_eq!(row(&first, 12), " ".repeat(34) + "fn main() {");
        let second = render_view(
            View::Line {
                block: &block,
                index: 1,
            },
            80,
            24,
        );
        assert_eq!(row(&second, 12), " ".repeat(34) + "    go();");
        assert_eq!(second[(40, 11)].symbol(), " ", "no guides in lines mode");
        // Out of range draws nothing.
        let none = render_view(
            View::Line {
                block: &block,
                index: 9,
            },
            80,
            24,
        );
        assert_eq!(row(&none, 12), "");
        // A line wider than the screen starts at the left edge and is cut.
        let wide = Block::Code {
            lang: None,
            lines: vec!["x".repeat(100)],
        };
        assert_eq!(
            row(
                &render_view(
                    View::Line {
                        block: &wide,
                        index: 0
                    },
                    40,
                    10
                ),
                5
            ),
            "x".repeat(40)
        );
    }

    #[test]
    fn placeholder_shows_the_block_label() {
        let image = Block::Image {
            alt: "diagram".into(),
            src: None,
        };
        let buf = render_view(View::Placeholder(&image), 80, 24);
        assert_eq!(row(&buf, 12).trim(), "⟨image · diagram⟩");
    }

    #[test]
    fn quote_markers_one_per_level_left_of_the_word() {
        let word = Unit::Word(words("quoted").remove(0));
        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        Reader::new(View::Unit(&word), &Theme::default())
            .quote(2)
            .render(area, &mut buf);
        for row in 11..=13 {
            assert_eq!(buf[(1, row)].symbol(), QUOTE_MARK, "row {row}");
            assert_eq!(buf[(3, row)].symbol(), QUOTE_MARK, "row {row}");
            assert_eq!(buf[(5, row)].symbol(), " ");
        }
        assert_eq!(buf[(1, 12)].fg, Color::DarkGray);
        assert_eq!(buf[(40, 12)].symbol(), "o", "pivot untouched");

        // Absurd depth stops before the pivot column.
        let mut buf = Buffer::empty(area);
        Reader::new(View::Unit(&word), &Theme::default())
            .quote(200)
            .render(area, &mut buf);
        assert_eq!(buf[(40, 12)].symbol(), "o");
        assert_eq!(buf[(39, 12)].symbol(), "u", "word left of the pivot intact");
    }

    #[test]
    fn nothing_to_show_draws_nothing() {
        let area = Rect::new(0, 0, 40, 10);
        let mut buf = Buffer::empty(area);
        Reader::new(View::Nothing, &Theme::default()).render(area, &mut buf);
        assert_eq!(buf, Buffer::empty(area));
    }

    #[test]
    fn tiny_and_offset_areas_do_not_panic() {
        let word = Unit::Word(words("日本語").remove(0));
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 4));
        for area in [
            Rect::new(0, 0, 0, 0),
            Rect::new(0, 0, 1, 1),
            Rect::new(9, 3, 5, 5), // reaches past the buffer
            Rect::new(3, 1, 2, 1),
        ] {
            Reader::new(View::Unit(&word), &Theme::default()).render(area, &mut buf);
        }
    }

    #[test]
    fn fit_cuts_with_an_ellipsis() {
        assert_eq!(fit("short", 10), "short");
        assert_eq!(fit("abcdef", 4), "abc…");
        assert_eq!(fit("日本語", 4), "日…");
        assert_eq!(fit("abc", 0), "");
    }
}
