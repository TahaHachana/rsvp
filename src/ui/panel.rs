//! Bordered panel for code, tables, math and images (spec › Panel details).
//!
//! The panel is centred and sized to its content. Lines are never wrapped,
//! because wrapping breaks code: tall or wide content scrolls instead, with
//! a scrollbar on that edge. Code with a known language is highlighted with
//! syntect, once per block.

use std::sync::OnceLock;

use ratatui::buffer::Buffer;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block as Border, Scrollbar, ScrollbarOrientation, ScrollbarState, StatefulWidget, Widget,
};
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Theme as SyntaxTheme, ThemeSet};
use syntect::parsing::SyntaxSet;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{block_label, Theme};
use crate::blocks;
use crate::model::Block;

const TAB_WIDTH: usize = 4;
/// Border plus one column of padding on each side.
const H_CHROME: u16 = 4;
const V_CHROME: u16 = 2;
const HINT: &str = " Space ▸ ";

/// Scroll position and prepared lines for the open block.
#[derive(Debug, Default)]
pub struct PanelState {
    /// Unit index of the block these lines belong to.
    block: Option<usize>,
    lines: Vec<Line<'static>>,
    widest: usize,
    pub top: usize,
    pub left: usize,
}

impl PanelState {
    /// Prepares the panel for the block at unit `pos`. Does nothing if it
    /// is already prepared, so scrolling survives redraws.
    pub fn open(&mut self, pos: usize, block: &Block, theme: &Theme) {
        if self.block == Some(pos) {
            return;
        }
        self.lines = prepare(block, theme);
        self.widest = self.lines.iter().map(Line::width).max().unwrap_or(0);
        self.block = Some(pos);
        self.top = 0;
        self.left = 0;
    }

    /// Forgets the open block, so the next one starts at the top.
    pub fn close(&mut self) {
        self.block = None;
    }

    pub fn scroll_down(&mut self, n: usize) {
        self.top = self.top.saturating_add(n);
    }

    pub fn scroll_up(&mut self, n: usize) {
        self.top = self.top.saturating_sub(n);
    }

    pub fn scroll_right(&mut self, n: usize) {
        self.left = self.left.saturating_add(n);
    }

    pub fn scroll_left(&mut self, n: usize) {
        self.left = self.left.saturating_sub(n);
    }
}

/// The block's lines, highlighted if it is code in a known language.
fn prepare(block: &Block, theme: &Theme) -> Vec<Line<'static>> {
    let text: Vec<String> = blocks::lines(block)
        .iter()
        .map(|l| expand_tabs(l))
        .collect();
    if let Block::Code {
        lang: Some(lang), ..
    } = block
    {
        if let Some(lines) = highlight(&text, lang, theme.syntax) {
            return lines;
        }
    }
    let style = match block {
        Block::Math { .. } => Style::default().fg(theme.code),
        _ => Style::default(),
    };
    text.into_iter().map(|l| Line::styled(l, style)).collect()
}

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn syntax_themes() -> &'static ThemeSet {
    static THEMES: OnceLock<ThemeSet> = OnceLock::new();
    THEMES.get_or_init(ThemeSet::load_defaults)
}

/// The syntect theme called `name`, or the default dark one. Only colours
/// are used from it, never its background.
fn syntax_theme(name: &str) -> &'static SyntaxTheme {
    let themes = &syntax_themes().themes;
    themes
        .get(name)
        .unwrap_or_else(|| &themes[Theme::default().syntax])
}

/// Whether syntect ships a theme called `name`.
pub fn has_syntax_theme(name: &str) -> bool {
    syntax_themes().themes.contains_key(name)
}

/// Highlights `lines` as `lang`, or `None` for an unknown language.
fn highlight(lines: &[String], lang: &str, theme: &str) -> Option<Vec<Line<'static>>> {
    let syntax = syntaxes().find_syntax_by_token(lang)?;
    let mut h = HighlightLines::new(syntax, syntax_theme(theme));
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let with_newline = format!("{line}\n");
        let ranges = h.highlight_line(&with_newline, syntaxes()).ok()?;
        let spans: Vec<Span<'static>> = ranges
            .into_iter()
            .filter_map(|(style, text)| {
                let text = text.trim_end_matches('\n');
                (!text.is_empty()).then(|| Span::styled(text.to_owned(), convert(style)))
            })
            .collect();
        out.push(Line::from(spans));
    }
    Some(out)
}

/// A syntect style as a ratatui style: foreground and font style only, so
/// the terminal's own background shows through.
fn convert(style: syntect::highlighting::Style) -> Style {
    let fg = style.foreground;
    let mut s = Style::default().fg(Color::Rgb(fg.r, fg.g, fg.b));
    if style.font_style.contains(FontStyle::BOLD) {
        s = s.add_modifier(Modifier::BOLD);
    }
    if style.font_style.contains(FontStyle::ITALIC) {
        s = s.add_modifier(Modifier::ITALIC);
    }
    if style.font_style.contains(FontStyle::UNDERLINE) {
        s = s.add_modifier(Modifier::UNDERLINED);
    }
    s
}

fn expand_tabs(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut col = 0;
    for g in line.graphemes(true) {
        if g == "\t" {
            let n = TAB_WIDTH - col % TAB_WIDTH;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push_str(g);
            col += g.width();
        }
    }
    out
}

/// The columns `left..left + width` of `line`. A wide character cut by
/// either edge becomes spaces, so columns stay aligned.
fn visible(line: &Line<'static>, left: usize, width: usize) -> Line<'static> {
    let end = left + width;
    let mut col = 0;
    let mut spans = Vec::new();
    for span in &line.spans {
        let mut text = String::new();
        for g in span.content.graphemes(true) {
            let w = g.width();
            let (start, stop) = (col, col + w);
            col = stop;
            if stop <= left || start >= end {
                continue;
            }
            if start < left || stop > end {
                let shown = stop.min(end) - start.max(left);
                text.extend(std::iter::repeat_n(' ', shown));
            } else {
                text.push_str(g);
            }
        }
        if !text.is_empty() {
            spans.push(Span::styled(text, span.style));
        }
        if col >= end {
            break;
        }
    }
    Line::from(spans)
}

/// Draws `block` in a centred panel inside `area`, clamping the scroll
/// position in `state` to the content.
pub fn render(block: &Block, area: Rect, buf: &mut Buffer, state: &mut PanelState, theme: &Theme) {
    let area = area.intersection(buf.area);
    if area.width < H_CHROME + 1 || area.height < V_CHROME + 1 {
        return;
    }
    let title = format!(" {} ", block_label(block));
    let content_w = state.widest.max(title.width() + HINT.width());
    let panel_w = (content_w + usize::from(H_CHROME)).min(usize::from(area.width)) as u16;
    let panel_h =
        (state.lines.len().max(1) + usize::from(V_CHROME)).min(usize::from(area.height)) as u16;
    let panel = Rect {
        x: area.x + (area.width - panel_w) / 2,
        y: area.y + (area.height - panel_h) / 2,
        width: panel_w,
        height: panel_h,
    };

    let border = Border::bordered()
        .border_style(Style::default().fg(theme.dim))
        .title(Line::styled(title, Style::default().fg(theme.accent)))
        .title_top(Line::styled(HINT, Style::default().fg(theme.dim)).right_aligned());
    let inner = border.inner(panel).inner(Margin::new(1, 0));
    border.render(panel, buf);

    let (rows, cols) = (usize::from(inner.height), usize::from(inner.width));
    let max_top = state.lines.len().saturating_sub(rows);
    let max_left = state.widest.saturating_sub(cols);
    state.top = state.top.min(max_top);
    state.left = state.left.min(max_left);

    for (i, line) in state.lines.iter().skip(state.top).take(rows).enumerate() {
        let y = inner.y + i as u16;
        buf.set_line(inner.x, y, &visible(line, state.left, cols), inner.width);
    }

    let bar = Style::default().fg(theme.dim);
    if max_top > 0 {
        let mut s = ScrollbarState::new(max_top + 1).position(state.top);
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .style(bar)
            .render(panel.inner(Margin::new(0, 1)), buf, &mut s);
    }
    if max_left > 0 {
        let mut s = ScrollbarState::new(max_left + 1).position(state.left);
        Scrollbar::new(ScrollbarOrientation::HorizontalBottom)
            .style(bar)
            .render(panel.inner(Margin::new(1, 0)), buf, &mut s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(lang: Option<&str>, lines: &[&str]) -> Block {
        Block::Code {
            lang: lang.map(str::to_owned),
            lines: lines.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    fn draw(block: &Block, state: &mut PanelState, w: u16, h: u16) -> Buffer {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        state.open(0, block, &Theme::default());
        render(block, area, &mut buf, state, &Theme::default());
        buf
    }

    fn rows(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    fn screen(buf: &Buffer) -> String {
        rows(buf).join("\n")
    }

    #[test]
    fn panel_has_title_hint_and_keeps_indentation() {
        let block = code(Some("rust"), &["fn main() {", "    go();", "}"]);
        let buf = draw(&block, &mut PanelState::default(), 80, 24);
        let text = screen(&buf);
        assert!(text.contains("code · rust · 3 lines"), "{text}");
        assert!(text.contains("Space ▸"), "{text}");
        let body: Vec<String> = rows(&buf)
            .into_iter()
            .filter(|r| r.contains("go()"))
            .collect();
        assert_eq!(body.len(), 1);
        assert!(body[0].contains("│     go();"), "{:?}", body[0]);
    }

    #[test]
    fn rust_is_highlighted_and_unknown_languages_are_plain() {
        let block = code(Some("rust"), &["fn main() {}"]);
        let state = &mut PanelState::default();
        state.open(0, &block, &Theme::default());
        let first = &state.lines[0].spans[0];
        assert_eq!(first.content, "fn");
        assert!(matches!(first.style.fg, Some(Color::Rgb(..))));

        for lang in [None, Some("no-such-language")] {
            let block = code(lang, &["fn main() {}"]);
            let mut state = PanelState::default();
            state.open(0, &block, &Theme::default());
            assert_eq!(state.lines[0].spans[0].style.fg, None, "{lang:?}");
        }
    }

    #[test]
    fn highlighting_follows_the_theme() {
        let block = code(Some("rust"), &["fn main() {}"]);
        let colour = |theme: &Theme| {
            let mut state = PanelState::default();
            state.open(0, &block, theme);
            state.lines[0].spans[0].style.fg
        };
        let dark = colour(&Theme::default());
        let light = colour(&Theme::named("light").unwrap());
        assert_ne!(dark, light);
        // An unknown syntect name falls back to the default theme.
        let odd = Theme {
            syntax: "no-such-theme",
            ..Theme::default()
        };
        assert_eq!(colour(&odd), dark);
    }

    #[test]
    fn short_blocks_have_no_scrollbar() {
        let block = code(None, &["a", "b"]);
        let text = screen(&draw(&block, &mut PanelState::default(), 80, 24));
        assert!(!text.contains('█') && !text.contains('▲'), "{text}");
    }

    #[test]
    fn tall_blocks_scroll_vertically_with_a_scrollbar() {
        let lines: Vec<String> = (0..50).map(|i| format!("line {i}")).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let block = code(None, &refs);
        let mut state = PanelState::default();
        let buf = draw(&block, &mut state, 60, 12);
        let text = screen(&buf);
        assert!(
            text.contains("line 0") && !text.contains("line 10"),
            "{text}"
        );
        assert!(
            text.contains('█') || text.contains('▼'),
            "scrollbar: {text}"
        );

        state.scroll_down(5);
        let text = screen(&draw(&block, &mut state, 60, 12));
        assert!(
            text.contains("line 5") && !text.contains("line 4\n"),
            "{text}"
        );

        // Scrolling past the end is clamped: 50 lines, 10 visible.
        state.scroll_down(1000);
        let text = screen(&draw(&block, &mut state, 60, 12));
        assert_eq!(state.top, 40);
        assert!(text.contains("line 49"), "{text}");
        state.scroll_up(1);
        assert_eq!(
            state.top, 39,
            "clamped value is kept, so one step back works"
        );
    }

    #[test]
    fn wide_lines_scroll_horizontally_without_wrapping() {
        let long = format!("start{}end", "-".repeat(100));
        let block = code(None, &[&long, "short"]);
        let mut state = PanelState::default();
        let text = screen(&draw(&block, &mut state, 50, 12));
        assert!(text.contains("start") && !text.contains("end"), "{text}");
        assert_eq!(text.matches("start").count(), 1, "not wrapped");

        state.scroll_right(1000);
        let text = screen(&draw(&block, &mut state, 50, 12));
        assert!(text.contains("end") && !text.contains("start"), "{text}");
        state.scroll_left(1000);
        assert_eq!(state.left, 0);
    }

    #[test]
    fn tables_render_in_aligned_columns() {
        let block = Block::Table {
            header: vec!["Policy".into(), "Default".into()],
            rows: vec![
                vec!["pause".into(), "code".into()],
                vec!["skip".into(), "images".into()],
            ],
        };
        let text = screen(&draw(&block, &mut PanelState::default(), 60, 12));
        assert!(text.contains("table · 2 rows"), "{text}");
        assert!(text.contains("Policy  Default"), "{text}");
        assert!(text.contains("pause   code"), "{text}");
        assert!(text.contains("skip    images"), "{text}");
    }

    #[test]
    fn math_shows_raw_tex() {
        let block = Block::Math {
            tex: "\\frac{a}{b}".into(),
            display: true,
        };
        let text = screen(&draw(&block, &mut PanelState::default(), 60, 12));
        assert!(text.contains("\\frac{a}{b}"), "{text}");
    }

    #[test]
    fn opening_a_new_block_resets_scroll_but_redraws_keep_it() {
        let block = code(None, &["a"; 40]);
        let mut state = PanelState::default();
        state.open(3, &block, &Theme::default());
        state.scroll_down(5);
        state.open(3, &block, &Theme::default());
        assert_eq!(state.top, 5);
        state.open(7, &block, &Theme::default());
        assert_eq!(state.top, 0);
        state.scroll_down(2);
        state.close();
        state.open(7, &block, &Theme::default());
        assert_eq!(state.top, 0, "closing forgets the block");
    }

    #[test]
    fn visible_slices_by_display_column() {
        let line = Line::from(vec![Span::raw("ab"), Span::raw("日本"), Span::raw("cd")]);
        let text = |l: Line| {
            l.spans
                .iter()
                .map(|s| s.content.to_string())
                .collect::<String>()
        };
        assert_eq!(text(visible(&line, 0, 4)), "ab日");
        assert_eq!(
            text(visible(&line, 3, 4)),
            " 本c",
            "cut wide char becomes a space"
        );
        assert_eq!(text(visible(&line, 7, 10)), "d");
        assert_eq!(text(visible(&line, 20, 5)), "");
    }

    #[test]
    fn tabs_are_expanded() {
        assert_eq!(expand_tabs("\tx"), "    x");
        assert_eq!(expand_tabs("ab\tc"), "ab  c");
    }

    #[test]
    fn tiny_areas_do_not_panic() {
        let block = code(Some("rust"), &["fn main() {}"; 30]);
        let mut state = PanelState::default();
        for (w, h) in [(0, 0), (1, 1), (4, 2), (5, 3), (10, 4), (40, 10)] {
            draw(&block, &mut state, w, h);
        }
    }
}
