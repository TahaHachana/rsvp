//! Event loop and key handling: wires the player to the terminal.

use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;

use crate::player::Player;
use crate::ui::{self, Theme};

/// WPM change per key press.
pub const WPM_STEP: i32 = 25;

/// How long to wait for input when nothing is scheduled. Any key or resize
/// wakes the loop sooner.
const IDLE_POLL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Continue,
    Quit,
}

/// Applies one key press to the player.
pub fn handle_key(player: &mut Player, key: KeyEvent, now: Instant) -> Action {
    if key.kind != KeyEventKind::Press {
        return Action::Continue;
    }
    match key.code {
        KeyCode::Char('q') => return Action::Quit,
        // Raw mode turns Ctrl+C into a key press instead of a signal.
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return Action::Quit,
        KeyCode::Char(' ') => player.toggle(now),
        // `=` is `+` without Shift on most layouts.
        KeyCode::Char('+' | '=') | KeyCode::Up => player.adjust_wpm(WPM_STEP),
        KeyCode::Char('-') | KeyCode::Down => player.adjust_wpm(-WPM_STEP),
        _ => {}
    }
    Action::Continue
}

/// Runs until the user quits. Playback starts right away.
pub fn run(
    terminal: &mut DefaultTerminal,
    player: &mut Player,
    theme: &Theme,
) -> std::io::Result<()> {
    player.play(Instant::now());
    loop {
        terminal.draw(|frame| ui::render(frame, player, theme))?;
        let timeout = player
            .next_deadline()
            .map_or(IDLE_POLL, |d| d.saturating_duration_since(Instant::now()));
        if event::poll(timeout)? {
            // Resize and other events just fall through to a redraw.
            if let Event::Key(key) = event::read()? {
                if handle_key(player, key, Instant::now()) == Action::Quit {
                    return Ok(());
                }
            }
        }
        player.tick(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::BlockSettings;
    use crate::model::{Document, Format, SourceMeta};
    use crate::normalize::NormalizeOptions;
    use crate::player::State;
    use crate::timing::Timing;

    fn player() -> Player {
        let units = crate::parse::text::units("one two three", &NormalizeOptions::default());
        let doc = Document::new(units, SourceMeta::new(None, Format::Text, b""));
        Player::new(doc, Timing::default(), BlockSettings::default(), 300)
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn space_toggles_playback() {
        let mut p = player();
        let now = Instant::now();
        handle_key(&mut p, press(KeyCode::Char(' ')), now);
        assert_eq!(p.state(), State::Playing);
        handle_key(&mut p, press(KeyCode::Char(' ')), now);
        assert_eq!(p.state(), State::Paused);
    }

    #[test]
    fn wpm_keys() {
        let mut p = player();
        let now = Instant::now();
        for (code, wpm) in [
            (KeyCode::Up, 325),
            (KeyCode::Char('+'), 350),
            (KeyCode::Char('='), 375),
            (KeyCode::Down, 350),
            (KeyCode::Char('-'), 325),
        ] {
            handle_key(&mut p, press(code), now);
            assert_eq!(p.wpm(), wpm, "{code:?}");
        }
    }

    #[test]
    fn quit_keys() {
        let mut p = player();
        let now = Instant::now();
        assert_eq!(
            handle_key(&mut p, press(KeyCode::Char('q')), now),
            Action::Quit
        );
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut p, ctrl_c, now), Action::Quit);
        assert_eq!(
            handle_key(&mut p, press(KeyCode::Char('c')), now),
            Action::Continue
        );
        // Esc only closes overlays (spec › Keybindings); none exist yet.
        assert_eq!(
            handle_key(&mut p, press(KeyCode::Esc), now),
            Action::Continue
        );
    }

    #[test]
    fn key_releases_are_ignored() {
        let mut p = player();
        let mut release = press(KeyCode::Char(' '));
        release.kind = KeyEventKind::Release;
        handle_key(&mut p, release, Instant::now());
        assert_eq!(p.state(), State::Paused);
    }
}
