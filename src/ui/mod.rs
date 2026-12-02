//! Terminal rendering with ratatui.

pub mod bars;
pub mod context;
pub mod help;
pub mod panel;
pub mod peek;
pub mod reader;
pub mod toc;

use ratatui::layout::{Alignment, Rect};
use std::time::{Duration, Instant};

use ratatui::style::{Color, Style};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;

use crate::model::Block;
use crate::player::{Player, View};

/// Smallest terminal the reader draws in (spec › Layout). Smaller sizes
/// show a resize message instead.
pub const MIN_WIDTH: u16 = 40;
pub const MIN_HEIGHT: u16 = 10;

/// Colours used across the UI, and the syntect theme for code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    /// Pivot letter, headings, cues and the state in the bottom bar.
    pub accent: Color,
    /// Inline code and math.
    pub code: Color,
    /// Guide marks, bars, borders and placeholders.
    pub dim: Color,
    /// syntect theme for highlighted code in the block panel.
    pub syntax: &'static str,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            accent: Color::Red,
            code: Color::Cyan,
            dim: Color::DarkGray,
            syntax: "base16-ocean.dark",
        }
    }
}

impl Theme {
    /// Names of the built-in themes, for `--theme` and the config.
    pub const NAMES: [&'static str; 4] = ["default", "light", "solarized", "gruvbox"];

    /// A built-in theme by name.
    pub fn named(name: &str) -> Option<Self> {
        let theme = match name {
            "default" => Self::default(),
            // For light terminal backgrounds.
            "light" => Self {
                accent: Color::Red,
                code: Color::Blue,
                dim: Color::Gray,
                syntax: "InspiredGitHub",
            },
            "solarized" => Self {
                accent: Color::Rgb(0xdc, 0x32, 0x2f),
                code: Color::Rgb(0x2a, 0xa1, 0x98),
                dim: Color::Rgb(0x58, 0x6e, 0x75),
                syntax: "Solarized (dark)",
            },
            "gruvbox" => Self {
                accent: Color::Rgb(0xfb, 0x49, 0x34),
                code: Color::Rgb(0x8e, 0xc0, 0x7c),
                dim: Color::Rgb(0x92, 0x83, 0x74),
                syntax: "base16-eighties.dark",
            },
            _ => return None,
        };
        Some(theme)
    }
}

/// How long a status message stays on screen.
pub const FLASH: Duration = Duration::from_millis(1500);

/// View state that is not playback: panel scroll and prepared lines, and a
/// short status message.
#[derive(Debug, Default)]
pub struct UiState {
    pub panel: panel::PanelState,
    flash: Option<(String, Instant)>,
    /// Digits typed after `g`, while the percentage prompt is open.
    pub percent_input: Option<String>,
    /// Focus mode: both bars hidden.
    pub focus: bool,
    /// Context lines above and below the reading line.
    pub context: bool,
    /// The help overlay is open.
    pub help: bool,
    /// The table of contents overlay, while open.
    pub toc: Option<toc::TocState>,
}

impl UiState {
    /// Shows `message` on the bottom row for [`FLASH`].
    pub fn flash(&mut self, message: impl Into<String>, now: Instant) {
        self.flash_for(message, now, FLASH);
    }

    /// Shows `message` on the bottom row for `duration`.
    pub fn flash_for(&mut self, message: impl Into<String>, now: Instant, duration: Duration) {
        self.flash = Some((message.into(), now + duration));
    }

    /// The status message, if it has not expired at `now`.
    pub fn message(&self, now: Instant) -> Option<&str> {
        self.flash
            .as_ref()
            .filter(|(_, until)| now < *until)
            .map(|(m, _)| m.as_str())
    }

    /// When the screen must next be redrawn for the message to disappear.
    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.flash
            .as_ref()
            .map(|(_, until)| *until)
            .filter(|t| *t > now)
    }
}

/// Draws the whole screen for the player's current state.
pub fn render(frame: &mut Frame, player: &Player, ui: &mut UiState, theme: &Theme) {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        frame.render_widget(too_small(area), middle(area));
        return;
    }
    // Bars take the top and bottom rows unless focus mode hides them.
    let row = |y| Rect {
        y,
        height: 1,
        ..area
    };
    let (top, body, bottom) = if ui.focus {
        (None, area, None)
    } else {
        let body = Rect {
            y: area.y + 1,
            height: area.height - 2,
            ..area
        };
        (Some(row(area.y)), body, Some(row(area.bottom() - 1)))
    };

    match player.view() {
        View::Panel(block) => {
            ui.panel.open(player.position(), block, theme);
            panel::render(block, body, frame.buffer_mut(), &mut ui.panel, theme);
        }
        View::Peek { units, current } => {
            peek::render(units, current, body, frame.buffer_mut(), theme);
        }
        View::ChapterCard {
            number,
            total,
            title,
        } => {
            toc::render_card(number, total, title, body, frame.buffer_mut(), theme);
        }
        view => {
            ui.panel.close();
            // Not in `lines` mode, whose centred block lines would clash.
            if ui.context && !matches!(view, View::Line { .. }) {
                let doc = player.document();
                context::render(doc, player.position(), body, frame.buffer_mut(), theme);
            }
            let reader = reader::Reader::new(view, theme).quote(player.quote_depth());
            frame.render_widget(reader, body);
        }
    }

    // The percentage prompt, else a status message: in the bottom bar, or
    // on the bottom row in focus mode.
    let message = match (&ui.percent_input, ui.message(Instant::now())) {
        (Some(digits), _) => Some((format!("go to {digits}▏%"), theme.accent)),
        (None, Some(message)) => Some((message.to_owned(), theme.dim)),
        (None, None) => None,
    };
    if let (Some(top), Some(bottom)) = (top, bottom) {
        bars::render_top(player, top, frame.buffer_mut(), theme);
        let message = message.as_ref().map(|(t, c)| (t.as_str(), *c));
        bars::render_bottom(player, message, bottom, frame.buffer_mut(), theme);
    } else if let Some((text, colour)) = message {
        let text = Paragraph::new(text)
            .alignment(Alignment::Center)
            .style(Style::default().fg(colour));
        frame.render_widget(text, row(area.bottom() - 1));
    }
    if let Some(state) = &mut ui.toc {
        toc::render_toc(player, state, area, frame.buffer_mut(), theme);
    }
    if ui.help {
        help::render(area, frame.buffer_mut(), theme);
    }
}

fn too_small(area: Rect) -> Paragraph<'static> {
    let text = format!(
        "Terminal too small: {}×{}, need {MIN_WIDTH}×{MIN_HEIGHT}",
        area.width, area.height
    );
    Paragraph::new(text)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
}

/// The lower half of `area`, so a short message sits near the middle.
fn middle(area: Rect) -> Rect {
    let top = area.height.saturating_sub(1) / 2;
    Rect {
        y: area.y + top,
        height: area.height - top,
        ..area
    }
}

/// Short description of a block, e.g. `code · rust · 14 lines`. Used as
/// the panel title and as the `skip` placeholder.
pub fn block_label(block: &Block) -> String {
    fn count(n: usize, one: &str, many: &str) -> String {
        format!("{n} {}", if n == 1 { one } else { many })
    }
    match block {
        Block::Code { lang, lines } => {
            let lines = count(lines.len(), "line", "lines");
            match lang {
                Some(lang) => format!("code · {lang} · {lines}"),
                None => format!("code · {lines}"),
            }
        }
        Block::Table { rows, .. } => format!("table · {}", count(rows.len(), "row", "rows")),
        Block::Math { .. } => "math".to_owned(),
        Block::Image { alt, .. } if alt.is_empty() => "image".to_owned(),
        Block::Image { alt, .. } => format!("image · {alt}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::BlockSettings;
    use crate::model::{Document, Format, SourceMeta};
    use crate::normalize::NormalizeOptions;
    use crate::timing::Timing;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn player(text: &str) -> Player {
        let units = crate::parse::text::units(text, &NormalizeOptions::default());
        let doc = Document::new(units, SourceMeta::new(None, Format::Text, b""));
        Player::new(doc, Timing::default(), BlockSettings::default(), 300)
    }

    fn screen(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn any_size_renders_without_panicking() {
        let p = player("Naïve 日本語 supercalifragilisticexpialidocious word.");
        let theme = Theme::default();
        for w in 0..=90 {
            for h in 0..=14 {
                let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
                for context in [false, true] {
                    let mut ui = UiState {
                        context,
                        ..UiState::default()
                    };
                    t.draw(|f| render(f, &p, &mut ui, &theme)).unwrap();
                }
            }
        }
    }

    #[test]
    fn resizing_a_live_terminal_never_panics() {
        let p = player("Hello there.");
        let theme = Theme::default();
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        for (w, h) in [
            (80, 24),
            (1, 1),
            (0, 0),
            (40, 10),
            (39, 10),
            (200, 3),
            (41, 50),
        ] {
            t.backend_mut().resize(w, h);
            t.draw(|f| render(f, &p, &mut UiState::default(), &theme))
                .unwrap();
        }
    }

    #[test]
    fn small_terminal_shows_resize_message() {
        let p = player("Hello");
        let mut t = Terminal::new(TestBackend::new(39, 10)).unwrap();
        t.draw(|f| render(f, &p, &mut UiState::default(), &Theme::default()))
            .unwrap();
        let text = screen(&t);
        assert!(text.contains("too small"), "{text}");
        assert!(!text.contains("Hello"));

        let mut t = Terminal::new(TestBackend::new(40, 10)).unwrap();
        t.draw(|f| render(f, &p, &mut UiState::default(), &Theme::default()))
            .unwrap();
        assert!(screen(&t).contains("Hello"));
    }

    #[test]
    fn markdown_quotes_get_markers_on_screen() {
        let units = crate::parse::markdown::units("> > Deep thought", &NormalizeOptions::default());
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        let p = Player::new(doc, Timing::default(), BlockSettings::default(), 300);
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|f| render(f, &p, &mut UiState::default(), &Theme::default()))
            .unwrap();
        let buf = t.backend().buffer();
        assert_eq!(buf[(1, 12)].symbol(), "▌");
        assert_eq!(buf[(3, 12)].symbol(), "▌");
        assert!(screen(&t).contains("Deep"));
    }

    #[test]
    fn flash_message_shows_on_the_bottom_row_until_it_expires() {
        let p = player("Hello");
        let mut ui = UiState::default();
        let now = Instant::now();
        ui.flash("code: timed", now);
        assert_eq!(ui.message(now), Some("code: timed"));
        assert_eq!(ui.next_deadline(now), Some(now + FLASH));
        assert_eq!(ui.message(now + FLASH), None);
        assert_eq!(ui.next_deadline(now + FLASH), None);

        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|f| render(f, &p, &mut ui, &Theme::default()))
            .unwrap();
        let last = screen(&t).lines().last().unwrap().to_owned();
        assert!(last.contains("code: timed"), "in the bottom bar: {last}");
        assert!(last.contains("300 wpm"), "with the stats kept: {last}");

        // Focus mode: no bars, the message alone on the bottom row.
        ui.focus = true;
        t.draw(|f| render(f, &p, &mut ui, &Theme::default()))
            .unwrap();
        let last = screen(&t).lines().last().unwrap().trim().to_owned();
        assert_eq!(last, "code: timed");
    }

    #[test]
    fn percent_prompt_takes_the_bottom_row_over_a_message() {
        let p = player("Hello");
        let mut ui = UiState::default();
        ui.flash("code: timed", Instant::now());
        ui.percent_input = Some("42".to_owned());
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|f| render(f, &p, &mut ui, &Theme::default()))
            .unwrap();
        let last = screen(&t).lines().last().unwrap().to_owned();
        assert!(last.contains("go to 42▏%"), "{last}");
        assert!(!last.contains("code: timed"), "{last}");
    }

    #[test]
    fn bars_frame_the_reader_and_focus_hides_them() {
        let p = player("Hello there");
        let mut ui = UiState::default();
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|f| render(f, &p, &mut ui, &Theme::default()))
            .unwrap();
        let rows: Vec<String> = screen(&t).lines().map(str::to_owned).collect();
        assert_eq!(rows[0].trim(), "stdin");
        assert!(rows[23].contains("0% · 300 wpm"), "{}", rows[23]);
        // Body is rows 1..23: the reading row is 1 + 22 / 2 = 12.
        assert!(rows[12].contains("Hello"));

        ui.focus = true;
        t.draw(|f| render(f, &p, &mut ui, &Theme::default()))
            .unwrap();
        let rows: Vec<String> = screen(&t).lines().map(str::to_owned).collect();
        assert_eq!(rows[0].trim(), "");
        assert_eq!(rows[23].trim(), "");
        assert!(rows[12].contains("Hello"), "full height: 24 / 2 = 12");
    }

    #[test]
    fn every_named_theme_exists_and_has_a_real_syntax_theme() {
        for name in Theme::NAMES {
            let theme = Theme::named(name).unwrap_or_else(|| panic!("{name}"));
            assert!(
                panel::has_syntax_theme(theme.syntax),
                "{name}: {}",
                theme.syntax
            );
        }
        assert_eq!(Theme::named("default"), Some(Theme::default()));
        assert_eq!(Theme::named("neon"), None);
    }

    #[test]
    fn block_labels() {
        let code = |lang: Option<&str>, n: usize| Block::Code {
            lang: lang.map(str::to_owned),
            lines: vec![String::new(); n],
        };
        assert_eq!(
            block_label(&code(Some("rust"), 14)),
            "code · rust · 14 lines"
        );
        assert_eq!(block_label(&code(None, 1)), "code · 1 line");
        let table = Block::Table {
            header: vec![],
            rows: vec![vec![]; 3],
        };
        assert_eq!(block_label(&table), "table · 3 rows");
        let image = |alt: &str| Block::Image {
            alt: alt.to_owned(),
            src: None,
        };
        assert_eq!(block_label(&image("")), "image");
        assert_eq!(block_label(&image("diagram")), "image · diagram");
    }
}
