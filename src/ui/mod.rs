//! Terminal rendering with ratatui.

pub mod bars;
pub mod help;
pub mod panel;
pub mod reader;

use ratatui::layout::{Alignment, Rect};
use ratatui::style::Color;
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;

use crate::model::Block;
use crate::player::{Player, View};

/// Smallest terminal the reader draws in (spec › Layout). Smaller sizes
/// show a resize message instead.
pub const MIN_WIDTH: u16 = 40;
pub const MIN_HEIGHT: u16 = 10;

/// Colours used across the UI. Named themes arrive with RSVP-27.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    /// Pivot letter and headings.
    pub accent: Color,
    /// Inline code.
    pub code: Color,
    /// Guide marks and placeholders.
    pub dim: Color,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            accent: Color::Red,
            code: Color::Cyan,
            dim: Color::DarkGray,
        }
    }
}

/// View state that is not playback: panel scroll and prepared lines.
#[derive(Debug, Default)]
pub struct UiState {
    pub panel: panel::PanelState,
}

/// Draws the whole screen for the player's current state.
pub fn render(frame: &mut Frame, player: &Player, ui: &mut UiState, theme: &Theme) {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        frame.render_widget(too_small(area), middle(area));
        return;
    }
    match player.view() {
        View::Panel(block) => {
            ui.panel.open(player.position(), block, theme);
            panel::render(block, area, frame.buffer_mut(), &mut ui.panel, theme);
        }
        view => {
            ui.panel.close();
            let reader = reader::Reader::new(view, theme).quote(player.quote_depth());
            frame.render_widget(reader, area);
        }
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
                t.draw(|f| render(f, &p, &mut UiState::default(), &theme))
                    .unwrap();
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
