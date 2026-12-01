//! Top and bottom status bars (spec › Layout).
//!
//! Top: file name and heading path, dim. Bottom: state, progress bar,
//! percentage, WPM and time left. A status message or the `g` prompt
//! takes the progress bar's place while it is showing.

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::Theme;
use crate::blocks::kind_name;
use crate::model::Unit;
use crate::player::{Player, State};

const PATH_SEPARATOR: &str = " › ";
const FILLED: &str = "━";
const EMPTY: &str = "─";
/// The progress bar keeps at least this many columns before optional stats
/// are dropped.
const MIN_BAR: usize = 10;

/// Draws the top bar: `file · heading › path`, cut from the left of the
/// path if it does not fit.
pub fn render_top(player: &Player, area: Rect, buf: &mut Buffer, theme: &Theme) {
    let area = area.intersection(buf.area);
    if area.is_empty() {
        return;
    }
    let file = player
        .document()
        .source
        .path
        .as_deref()
        .and_then(|p| p.file_name())
        .map_or_else(|| "stdin".to_owned(), |n| n.to_string_lossy().into_owned());
    let path = player.section_path().join(PATH_SEPARATOR);
    let width = usize::from(area.width);
    // Which chapter, when there is more than one.
    let position = match player.chapter() {
        Some(ch) if ch.total > 1 => format!("  ({}/{})", ch.number, ch.total),
        _ => String::new(),
    };
    let text = if path.is_empty() {
        format!(" {file}")
    } else {
        let head = format!(" {file} · ");
        let room = width.saturating_sub(head.width() + position.width() + 1);
        format!("{head}{}{position}", fit_left(&path, room))
    };
    buf.set_stringn(area.x, area.y, &text, width, Style::default().fg(theme.dim));
}

/// Draws the bottom bar. `message` (text and colour) replaces the progress
/// bar while it is showing.
pub fn render_bottom(
    player: &Player,
    message: Option<(&str, Color)>,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) {
    let area = area.intersection(buf.area);
    if area.is_empty() {
        return;
    }
    let dim = Style::default().fg(theme.dim);
    let state = format!(" {} ", state_label(player));
    let width = usize::from(area.width);
    let total = format!(
        " {}% · {} wpm · {} left ",
        player.percent(),
        player.wpm(),
        format_duration(player.time_left())
    );
    // Time left in the chapter, unless that would squeeze the bar below
    // MIN_BAR columns.
    // Only with two or more chapters: with one, it would repeat the total.
    let several = player.chapter().is_some_and(|ch| ch.total > 1);
    let stats = match player.chapter_time_left().filter(|_| several) {
        Some(chapter) => {
            let full = format!(
                " {}% · {} wpm · {} in chapter · {} left ",
                player.percent(),
                player.wpm(),
                format_duration(chapter),
                format_duration(player.time_left())
            );
            if width >= state.width() + full.width() + MIN_BAR {
                full
            } else {
                total
            }
        }
        None => total,
    };
    let middle = width.saturating_sub(state.width() + stats.width());

    let mut x = area.x;
    x = buf
        .set_stringn(x, area.y, &state, width, Style::default().fg(theme.accent))
        .0;
    match message {
        Some((text, colour)) => {
            let text = fit_right(text, middle);
            let pad = (middle - text.width()) / 2;
            buf.set_stringn(
                x + pad as u16,
                area.y,
                &text,
                middle,
                Style::default().fg(colour),
            );
        }
        None => {
            let filled = middle * usize::from(player.percent()) / 100;
            buf.set_string(
                x,
                area.y,
                FILLED.repeat(filled),
                Style::default().fg(theme.accent),
            );
            buf.set_string(
                x + filled as u16,
                area.y,
                EMPTY.repeat(middle - filled),
                dim,
            );
        }
    }
    // Right-aligned; on a very narrow bar the stats are cut, never the state.
    let stats_x = area.right().saturating_sub(stats.width() as u16).max(x);
    buf.set_stringn(
        stats_x,
        area.y,
        &stats,
        usize::from(area.right() - stats_x),
        dim,
    );
}

/// `▶` playing, `‖` paused (`chapter` on a chapter card), the block kind
/// in an open block, `peek`, `end`.
fn state_label(player: &Player) -> String {
    match player.state() {
        State::Playing => "▶".to_owned(),
        State::Paused if player.on_chapter_card() => "chapter".to_owned(),
        State::Paused => "‖".to_owned(),
        State::InBlock => match player.current() {
            Some(Unit::Block(block)) => kind_name(block.kind()).to_owned(),
            _ => "block".to_owned(),
        },
        State::Peek => "peek".to_owned(),
        State::Finished => "end".to_owned(),
    }
}

/// `1h 05m`, `3m 12s` or `45s`.
pub fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

/// `text` cut from the left to at most `max` columns, with a leading `…`.
fn fit_left(text: &str, max: usize) -> String {
    if text.width() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut width = 0;
    for g in text.graphemes(true).rev() {
        if width + g.width() > max - 1 {
            break;
        }
        width += g.width();
        kept.push(g);
    }
    kept.reverse();
    format!("…{}", kept.concat())
}

/// `text` cut from the right to at most `max` columns, with a trailing `…`.
fn fit_right(text: &str, max: usize) -> String {
    if text.width() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut width = 0;
    for g in text.graphemes(true) {
        if width + g.width() > max - 1 {
            break;
        }
        width += g.width();
        out.push_str(g);
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::BlockSettings;
    use crate::model::{Document, Format, SourceMeta};
    use crate::normalize::NormalizeOptions;
    use crate::timing::Timing;
    use std::path::PathBuf;
    use std::time::Instant;

    fn md_player(text: &str, path: Option<&str>) -> Player {
        let units = crate::parse::markdown::units(text, &NormalizeOptions::default());
        let source = SourceMeta::new(path.map(PathBuf::from), Format::Markdown, b"");
        let doc = Document::new(units, source);
        Player::new(doc, Timing::default(), BlockSettings::default(), 300)
    }

    fn row(buf: &Buffer) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, 0)].symbol())
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    fn top(p: &Player, w: u16) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, 1));
        render_top(p, buf.area, &mut buf, &Theme::default());
        row(&buf)
    }

    fn bottom(p: &Player, message: Option<(&str, Color)>, w: u16) -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, 1));
        render_bottom(p, message, buf.area, &mut buf, &Theme::default());
        buf
    }

    #[test]
    fn top_bar_shows_file_and_section_path() {
        let mut p = md_player("# Ch. 3\n\n## Ownership\n\nText", Some("/books/rust.md"));
        assert_eq!(top(&p, 80), " rust.md · Ch. 3");
        p.jump_to(4, Instant::now());
        assert_eq!(top(&p, 80), " rust.md · Ch. 3 › Ownership");
        assert_eq!(top(&md_player("plain", None), 80), " stdin");
    }

    #[test]
    fn long_section_path_is_cut_from_the_left() {
        let mut p = md_player(
            "# A very long book title\n\n## An even longer chapter title\n\nText",
            Some("b.md"),
        );
        p.jump_to(4, Instant::now());
        let text = top(&p, 40);
        assert_eq!(text, " b.md · …› An even longer chapter title");
        assert!(text.width() <= 40);
    }

    #[test]
    fn bottom_bar_shows_state_progress_and_stats() {
        let mut p = md_player(&"word ".repeat(100), None);
        let buf = bottom(&p, None, 60);
        let text = row(&buf);
        assert!(text.starts_with(" ‖ "), "{text}");
        assert!(text.ends_with("0% · 300 wpm · 20s left"), "{text}");

        p.jump_to(50, Instant::now());
        p.play(Instant::now());
        let buf = bottom(&p, None, 60);
        let text = row(&buf);
        assert!(text.starts_with(" ▶ "), "{text}");
        assert!(text.contains("50% · 300 wpm · 10s left"), "{text}");
        // Half the bar is filled.
        let filled = text.matches(FILLED).count();
        let empty = text.matches(EMPTY).count();
        assert!(filled.abs_diff(empty) <= 1, "{filled} vs {empty}");
    }

    /// Chapter A (heading + 20 words), chapter B (heading + 10 words).
    fn two_chapters() -> Player {
        let md = format!(
            "# A\n\n{}\n\n# B\n\n{}",
            "word ".repeat(20),
            "word ".repeat(10)
        );
        md_player(&md, Some("/books/b.md"))
    }

    #[test]
    fn top_bar_shows_the_chapter_position() {
        let mut p = two_chapters();
        assert_eq!(top(&p, 80), " b.md · A  (1/2)");
        let b = p.document().toc[1].unit;
        p.jump_to(b + 1, Instant::now());
        assert_eq!(top(&p, 80), " b.md · B  (2/2)");
        // One chapter: no position.
        assert_eq!(
            top(&md_player("# Only\n\ntext", Some("o.md")), 80),
            " o.md · Only"
        );
        // Narrow (40 is the app's minimum width): the path is cut from
        // the left, the position kept.
        let md = format!(
            "# A very long first chapter title\n\n{}\n\n# B\n\nx",
            "w ".repeat(5)
        );
        let p = md_player(&md, Some("b.md"));
        let text = top(&p, 40);
        assert!(text.ends_with("chapter title  (1/2)"), "{text}");
        assert!(text.contains('…') && text.width() <= 40, "{text}");
    }

    #[test]
    fn bottom_bar_adds_chapter_time_and_drops_it_when_narrow() {
        let mut p = two_chapters();
        p.jump_to(1, Instant::now());
        // 20 words × 200 ms in A; 30 words and B's heading (2 × 200 ms) in all.
        let text = row(&bottom(&p, None, 80));
        assert!(
            text.ends_with("· 300 wpm · 4s in chapter · 6s left"),
            "{text}"
        );
        let text = row(&bottom(&p, None, 50));
        assert!(text.ends_with("· 300 wpm · 6s left"), "narrow: {text}");
    }

    #[test]
    fn one_chapter_shows_only_the_total() {
        let p = md_player(&format!("# Only\n\n{}", "word ".repeat(10)), Some("o.md"));
        let text = row(&bottom(&p, None, 80));
        assert!(!text.contains("in chapter"), "{text}");
        assert!(text.ends_with("left"), "{text}");
    }

    #[test]
    fn state_label_on_a_chapter_card() {
        let mut p = two_chapters();
        let mut now = Instant::now();
        p.play(now);
        while p.state() == State::Playing {
            now = p.next_deadline().unwrap();
            p.tick(now);
        }
        assert!(p.on_chapter_card());
        assert_eq!(state_label(&p), "chapter");
    }

    #[test]
    fn message_replaces_the_progress_bar() {
        let p = md_player("word", None);
        let text = row(&bottom(&p, Some(("go to 42▏%", Color::Red)), 60));
        assert!(text.contains("go to 42▏%"), "{text}");
        assert!(!text.contains(EMPTY), "{text}");
    }

    #[test]
    fn narrow_bars_do_not_panic() {
        let p = md_player("# Title\n\nword", Some("a-rather-long-file-name.md"));
        for w in 0..30 {
            top(&p, w);
            bottom(&p, Some(("a message", Color::Red)), w);
            bottom(&p, None, w);
        }
    }

    #[test]
    fn state_labels() {
        let units = "Text\n\n```rust\nx\n```";
        let mut p = md_player(units, None);
        assert_eq!(state_label(&p), "‖");
        let now = Instant::now();
        p.play(now);
        assert_eq!(state_label(&p), "▶");
        let mut t = now;
        while p.state() == State::Playing {
            t = p.next_deadline().unwrap();
            p.tick(t);
        }
        assert_eq!(state_label(&p), "code");
        p.peek();
        assert_eq!(state_label(&p), "peek");
        p.unpeek(t);
        p.toggle(t);
        assert_eq!(state_label(&p), "end");
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(45)), "45s");
        assert_eq!(format_duration(Duration::from_secs(192)), "3m 12s");
        assert_eq!(format_duration(Duration::from_secs(3900)), "1h 05m");
        assert_eq!(format_duration(Duration::ZERO), "0s");
    }

    #[test]
    fn fitting() {
        assert_eq!(fit_left("abcdef", 4), "…def");
        assert_eq!(fit_left("abc", 4), "abc");
        assert_eq!(fit_right("abcdef", 4), "abc…");
        assert_eq!(fit_left("x", 0), "");
    }
}
