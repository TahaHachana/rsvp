//! Event loop and key handling: wires the player to the terminal.

use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;

use crate::blocks::kind_name;
use crate::player::{Player, Seek, State};
use crate::ui::toc::TocState;
use crate::ui::{self, Theme, UiState};

/// WPM change per key press.
pub const WPM_STEP: i32 = 25;

/// Columns per `h`/`l` press in a block panel.
pub const H_SCROLL: usize = 4;

/// How long to wait for input when nothing is scheduled. Any key or resize
/// wakes the loop sooner.
const IDLE_POLL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Continue,
    Quit,
}

/// Applies one key press to the player and the view state.
pub fn handle_key(player: &mut Player, ui: &mut UiState, key: KeyEvent, now: Instant) -> Action {
    if key.kind != KeyEventKind::Press {
        return Action::Continue;
    }
    if ui.toc.is_some() {
        return toc_keys(player, ui, key, now);
    }
    // Help takes only its own keys, and quitting.
    if ui.help {
        match key.code {
            KeyCode::Char('?') | KeyCode::Esc => {
                ui.help = false;
                player.release(now);
            }
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Action::Quit
            }
            _ => {}
        }
        return Action::Continue;
    }
    if ui.percent_input.is_some() && percent_prompt(player, ui, key, now) {
        return Action::Continue;
    }
    // Peek takes only its own keys, and quitting.
    if player.state() == State::Peek {
        match key.code {
            KeyCode::Char('p') | KeyCode::Esc => player.unpeek(now),
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Action::Quit
            }
            _ => {}
        }
        return Action::Continue;
    }
    // In an open block, arrows and hjkl scroll. Scrolling means the reader
    // is studying the block, so a `timed` countdown stops.
    if player.state() == State::InBlock {
        let scrolled = match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                ui.panel.scroll_down(1);
                true
            }
            KeyCode::Char('k') | KeyCode::Up => {
                ui.panel.scroll_up(1);
                true
            }
            KeyCode::Char('l') => {
                ui.panel.scroll_right(H_SCROLL);
                true
            }
            KeyCode::Char('h') => {
                ui.panel.scroll_left(H_SCROLL);
                true
            }
            _ => false,
        };
        if scrolled {
            player.freeze_countdown();
            return Action::Continue;
        }
    }
    match key.code {
        KeyCode::Char('q') => return Action::Quit,
        // Raw mode turns Ctrl+C into a key press instead of a signal.
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return Action::Quit,
        KeyCode::Char(' ') => player.toggle(now),
        KeyCode::Char('g') => ui.percent_input = Some(String::new()),
        KeyCode::Char('p') => player.peek(),
        KeyCode::Char('f') => ui.focus = !ui.focus,
        KeyCode::Char('c') => {
            ui.context = !ui.context;
            let state = if ui.context { "on" } else { "off" };
            ui.flash(format!("context {state}"), now);
        }
        KeyCode::Char('?') => {
            ui.help = true;
            player.hold();
        }
        KeyCode::Char('t') => match player.current_section() {
            _ if player.document().toc.is_empty() => {
                ui.flash("no sections in this document", now);
            }
            current => {
                ui.toc = Some(TocState::new(current.unwrap_or(0)));
                player.hold();
            }
        },
        KeyCode::Left | KeyCode::Right => {
            let by = if key.modifiers.contains(KeyModifiers::SHIFT) {
                Seek::Sentence
            } else {
                Seek::Word
            };
            player.seek(by, key.code == KeyCode::Right, now);
        }
        KeyCode::Char('[') => {
            player.seek(Seek::Paragraph, false, now);
        }
        KeyCode::Char(']') => {
            player.seek(Seek::Paragraph, true, now);
        }
        KeyCode::Char('{') => {
            player.seek(Seek::Heading, false, now);
        }
        KeyCode::Char('}') => {
            player.seek(Seek::Heading, true, now);
        }
        KeyCode::Char('b') => match player.cycle_policy(now) {
            Some((kind, policy)) => {
                ui.flash(format!("{}: {}", kind_name(kind), policy.name()), now);
            }
            None => ui.flash("no block here to switch", now),
        },
        KeyCode::Char('e') => {
            if !player.expand_skipped() {
                ui.flash("no skipped block to expand", now);
            }
        }
        // `=` is `+` without Shift on most layouts.
        KeyCode::Char('+' | '=') | KeyCode::Up => player.adjust_wpm(WPM_STEP),
        KeyCode::Char('-') | KeyCode::Down => player.adjust_wpm(-WPM_STEP),
        _ => {}
    }
    Action::Continue
}

/// Handles a key while the table of contents is open: it takes only its
/// own keys, and quitting. Enter jumps to the selected entry; closing
/// resumes playback if opening it paused it.
fn toc_keys(player: &mut Player, ui: &mut UiState, key: KeyEvent, now: Instant) -> Action {
    let len = player.document().toc.len();
    let Some(state) = &mut ui.toc else {
        return Action::Continue;
    };
    let page = state.rows.max(1) as isize;
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => state.select_by(1, len),
        KeyCode::Char('k') | KeyCode::Up => state.select_by(-1, len),
        KeyCode::PageDown => state.select_by(page, len),
        KeyCode::PageUp => state.select_by(-page, len),
        KeyCode::Home => state.select(0, len),
        KeyCode::End => state.select(len, len),
        KeyCode::Enter => {
            if let Some(section) = player.document().toc.get(state.selected) {
                let unit = section.unit;
                player.jump_to(unit, now);
            }
            ui.toc = None;
            player.release(now);
        }
        KeyCode::Char('t') | KeyCode::Esc => {
            ui.toc = None;
            player.release(now);
        }
        KeyCode::Char('q') => return Action::Quit,
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return Action::Quit,
        _ => {}
    }
    Action::Continue
}

/// Handles a key while the `g` percentage prompt is open. Digits (up to
/// three), Backspace, Enter and Esc belong to the prompt; any other key
/// closes it and is then handled as usual. Returns whether the key was
/// used up.
fn percent_prompt(player: &mut Player, ui: &mut UiState, key: KeyEvent, now: Instant) -> bool {
    let Some(digits) = &mut ui.percent_input else {
        return false;
    };
    match key.code {
        KeyCode::Char(c @ '0'..='9') => {
            if digits.len() < 3 {
                digits.push(c);
            }
        }
        KeyCode::Backspace => {
            digits.pop();
        }
        KeyCode::Enter => {
            if let Ok(percent) = digits.parse::<u16>() {
                player.jump_to_percent(percent.min(100) as u8, now);
            }
            ui.percent_input = None;
        }
        KeyCode::Esc => ui.percent_input = None,
        _ => {
            ui.percent_input = None;
            return false;
        }
    }
    true
}

/// How long the startup message (such as where reading resumed) shows.
pub const STARTUP_MESSAGE: Duration = Duration::from_secs(3);

/// Runs until the user quits. Playback starts right away; `message`, if
/// any, shows in the bottom bar for [`STARTUP_MESSAGE`]. `context` turns
/// the context lines on at the start.
pub fn run(
    terminal: &mut DefaultTerminal,
    player: &mut Player,
    theme: &Theme,
    message: Option<String>,
    context: bool,
) -> std::io::Result<()> {
    let mut ui = UiState::default();
    ui.context = context;
    let now = Instant::now();
    if let Some(message) = message {
        ui.flash_for(message, now, STARTUP_MESSAGE);
    }
    player.play(now);
    loop {
        terminal.draw(|frame| ui::render(frame, player, &mut ui, theme))?;
        let now = Instant::now();
        let wake = [player.next_deadline(), ui.next_deadline(now)]
            .into_iter()
            .flatten()
            .min();
        let timeout = wake.map_or(IDLE_POLL, |d| d.saturating_duration_since(now));
        if event::poll(timeout)? {
            // Resize and other events just fall through to a redraw.
            if let Event::Key(key) = event::read()? {
                if handle_key(player, &mut ui, key, Instant::now()) == Action::Quit {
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
        handle_key(
            &mut p,
            &mut UiState::default(),
            press(KeyCode::Char(' ')),
            now,
        );
        assert_eq!(p.state(), State::Playing);
        handle_key(
            &mut p,
            &mut UiState::default(),
            press(KeyCode::Char(' ')),
            now,
        );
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
            handle_key(&mut p, &mut UiState::default(), press(code), now);
            assert_eq!(p.wpm(), wpm, "{code:?}");
        }
    }

    #[test]
    fn quit_keys() {
        let mut p = player();
        let now = Instant::now();
        assert_eq!(
            handle_key(
                &mut p,
                &mut UiState::default(),
                press(KeyCode::Char('q')),
                now
            ),
            Action::Quit
        );
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(
            handle_key(&mut p, &mut UiState::default(), ctrl_c, now),
            Action::Quit
        );
        assert_eq!(
            handle_key(
                &mut p,
                &mut UiState::default(),
                press(KeyCode::Char('c')),
                now
            ),
            Action::Continue
        );
        // Esc only closes overlays (spec › Keybindings); none exist yet.
        assert_eq!(
            handle_key(&mut p, &mut UiState::default(), press(KeyCode::Esc), now),
            Action::Continue
        );
    }

    /// A player sitting in an open `timed` code block 30 lines tall.
    fn in_timed_block() -> (Player, Instant) {
        use crate::blocks::Policy;
        let text = format!("Intro.\n\n{}", "    x = 1\n".repeat(30));
        let units = crate::parse::text::units(&text, &NormalizeOptions::default());
        let doc = Document::new(units, SourceMeta::new(None, Format::Text, b""));
        let blocks = BlockSettings {
            code: Policy::Timed,
            ..BlockSettings::default()
        };
        let mut p = Player::new(doc, Timing::default(), blocks, 300);
        let mut now = Instant::now();
        p.play(now);
        while p.state() != State::InBlock {
            now = p.next_deadline().unwrap();
            p.tick(now);
        }
        (p, now)
    }

    #[test]
    fn arrows_scroll_inside_a_block_instead_of_changing_wpm() {
        let (mut p, now) = in_timed_block();
        let mut ui = UiState::default();
        handle_key(&mut p, &mut ui, press(KeyCode::Down), now);
        handle_key(&mut p, &mut ui, press(KeyCode::Char('j')), now);
        assert_eq!(ui.panel.top, 2);
        handle_key(&mut p, &mut ui, press(KeyCode::Up), now);
        assert_eq!(ui.panel.top, 1);
        handle_key(&mut p, &mut ui, press(KeyCode::Char('l')), now);
        assert_eq!(ui.panel.left, H_SCROLL);
        handle_key(&mut p, &mut ui, press(KeyCode::Char('h')), now);
        assert_eq!(ui.panel.left, 0);
        assert_eq!(p.wpm(), 300);
        // `+` and `-` still change WPM in a block.
        handle_key(&mut p, &mut ui, press(KeyCode::Char('+')), now);
        assert_eq!(p.wpm(), 325);
    }

    #[test]
    fn scrolling_freezes_a_timed_countdown() {
        let (mut p, now) = in_timed_block();
        assert!(p.next_deadline().is_some());
        handle_key(
            &mut p,
            &mut UiState::default(),
            press(KeyCode::Char('j')),
            now,
        );
        assert_eq!(p.next_deadline(), None);
        assert_eq!(p.state(), State::InBlock);
        handle_key(
            &mut p,
            &mut UiState::default(),
            press(KeyCode::Char(' ')),
            now,
        );
        assert_eq!(
            p.state(),
            State::Finished,
            "Space leaves; the block was last"
        );
    }

    #[test]
    fn b_cycles_the_block_policy_and_says_so() {
        let (mut p, now) = in_timed_block();
        let mut ui = UiState::default();
        handle_key(&mut p, &mut ui, press(KeyCode::Char('b')), now);
        assert_eq!(p.block_settings().code, crate::blocks::Policy::Lines);
        assert_eq!(ui.message(now), Some("code: lines"));

        let mut p = player();
        handle_key(&mut p, &mut ui, press(KeyCode::Char('b')), now);
        assert_eq!(ui.message(now), Some("no block here to switch"));
    }

    #[test]
    fn e_expands_a_skipped_image() {
        let units = crate::parse::markdown::units(
            "![diagram](d.png)\n\nAfter it.",
            &NormalizeOptions::default(),
        );
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        let mut p = Player::new(doc, Timing::default(), BlockSettings::default(), 300);
        let mut ui = UiState::default();
        let t0 = Instant::now();
        p.play(t0);
        let t1 = p.next_deadline().unwrap();
        p.tick(t1);
        assert_eq!(p.state(), State::Playing, "image was skipped");
        handle_key(&mut p, &mut ui, press(KeyCode::Char('e')), t1);
        assert_eq!(p.state(), State::InBlock);
        handle_key(&mut p, &mut ui, press(KeyCode::Char('e')), t1);
        assert_eq!(ui.message(t1), Some("no skipped block to expand"));
    }

    #[test]
    fn seek_keys() {
        let units = crate::parse::markdown::units(
            "# A\n\nOne two. Three.\n\nFour.\n\n# B\n\nFive.",
            &NormalizeOptions::default(),
        );
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        let mut p = Player::new(doc, Timing::default(), BlockSettings::default(), 300);
        let mut ui = UiState::default();
        let now = Instant::now();
        let text = |p: &Player| match p.current() {
            Some(crate::model::Unit::Word(w)) => w.text.clone(),
            Some(crate::model::Unit::Heading { text, .. }) => format!("# {text}"),
            _ => String::new(),
        };
        let shift = |code| KeyEvent::new(code, KeyModifiers::SHIFT);

        handle_key(&mut p, &mut ui, press(KeyCode::Right), now);
        assert_eq!(text(&p), "One");
        handle_key(&mut p, &mut ui, shift(KeyCode::Right), now);
        assert_eq!(text(&p), "Three.");
        handle_key(&mut p, &mut ui, shift(KeyCode::Left), now);
        assert_eq!(text(&p), "One");
        handle_key(&mut p, &mut ui, press(KeyCode::Char(']')), now);
        assert_eq!(text(&p), "Four.");
        handle_key(&mut p, &mut ui, press(KeyCode::Char('[')), now);
        assert_eq!(text(&p), "One");
        handle_key(&mut p, &mut ui, press(KeyCode::Char('}')), now);
        assert_eq!(text(&p), "# B");
        handle_key(&mut p, &mut ui, press(KeyCode::Char('{')), now);
        assert_eq!(text(&p), "# A");
        handle_key(&mut p, &mut ui, press(KeyCode::Left), now);
        assert_eq!(text(&p), "# A", "nothing before the start");
    }

    fn long_player() -> Player {
        let text = "word ".repeat(200);
        let units = crate::parse::text::units(&text, &NormalizeOptions::default());
        let doc = Document::new(units, SourceMeta::new(None, Format::Text, b""));
        Player::new(doc, Timing::default(), BlockSettings::default(), 300)
    }

    fn keys(p: &mut Player, ui: &mut UiState, codes: &[KeyCode]) {
        for &c in codes {
            handle_key(p, ui, press(c), Instant::now());
        }
    }

    #[test]
    fn g_digits_enter_jumps_to_a_percentage() {
        let (mut p, mut ui) = (long_player(), UiState::default());
        keys(
            &mut p,
            &mut ui,
            &[KeyCode::Char('g'), KeyCode::Char('4'), KeyCode::Char('2')],
        );
        assert_eq!(ui.percent_input.as_deref(), Some("42"));
        assert_eq!(p.position(), 0, "nothing happens before Enter");
        keys(&mut p, &mut ui, &[KeyCode::Enter]);
        assert_eq!((p.position(), p.percent()), (84, 42));
        assert_eq!(ui.percent_input, None);
    }

    #[test]
    fn percent_prompt_editing_and_cancelling() {
        let (mut p, mut ui) = (long_player(), UiState::default());
        // Backspace, three-digit limit, clamp to 100.
        let codes = [
            KeyCode::Char('g'),
            KeyCode::Char('9'),
            KeyCode::Backspace,
            KeyCode::Char('5'),
            KeyCode::Char('0'),
            KeyCode::Char('0'),
            KeyCode::Char('7'),
        ];
        keys(&mut p, &mut ui, &codes);
        assert_eq!(ui.percent_input.as_deref(), Some("500"));
        keys(&mut p, &mut ui, &[KeyCode::Enter]);
        assert_eq!(p.position(), 199, "over 100 means the end");

        // Esc cancels without moving.
        keys(
            &mut p,
            &mut ui,
            &[KeyCode::Char('g'), KeyCode::Char('1'), KeyCode::Esc],
        );
        assert_eq!((ui.percent_input.clone(), p.position()), (None, 199));

        // Enter with no digits does nothing.
        keys(&mut p, &mut ui, &[KeyCode::Char('g'), KeyCode::Enter]);
        assert_eq!(p.position(), 199);

        // Any other key closes the prompt and does its own job.
        keys(
            &mut p,
            &mut ui,
            &[KeyCode::Char('g'), KeyCode::Char('5'), KeyCode::Left],
        );
        assert_eq!((ui.percent_input.clone(), p.position()), (None, 198));
        keys(&mut p, &mut ui, &[KeyCode::Char('g')]);
        assert_eq!(
            handle_key(&mut p, &mut ui, press(KeyCode::Char('q')), Instant::now()),
            Action::Quit
        );
    }

    #[test]
    fn p_peeks_and_p_or_esc_returns() {
        let (mut p, mut ui) = (long_player(), UiState::default());
        let now = Instant::now();
        p.play(now);
        keys(&mut p, &mut ui, &[KeyCode::Char('p')]);
        assert_eq!(p.state(), State::Peek);
        // Other keys do nothing while peeking.
        keys(
            &mut p,
            &mut ui,
            &[KeyCode::Right, KeyCode::Char(' '), KeyCode::Char('+')],
        );
        assert_eq!((p.state(), p.position(), p.wpm()), (State::Peek, 0, 300));
        keys(&mut p, &mut ui, &[KeyCode::Char('p')]);
        assert_eq!(p.state(), State::Playing);

        keys(
            &mut p,
            &mut ui,
            &[KeyCode::Char(' '), KeyCode::Char('p'), KeyCode::Esc],
        );
        assert_eq!(p.state(), State::Paused);

        keys(&mut p, &mut ui, &[KeyCode::Char('p')]);
        assert_eq!(
            handle_key(&mut p, &mut ui, press(KeyCode::Char('q')), now),
            Action::Quit
        );
    }

    #[test]
    fn f_toggles_focus_mode() {
        let (mut p, mut ui) = (long_player(), UiState::default());
        keys(&mut p, &mut ui, &[KeyCode::Char('f')]);
        assert!(ui.focus);
        keys(&mut p, &mut ui, &[KeyCode::Char('f')]);
        assert!(!ui.focus);
    }

    #[test]
    fn c_toggles_context_lines_and_ctrl_c_still_quits() {
        let (mut p, mut ui) = (long_player(), UiState::default());
        let now = Instant::now();
        keys(&mut p, &mut ui, &[KeyCode::Char('c')]);
        assert!(ui.context);
        assert_eq!(ui.message(now), Some("context on"));
        keys(&mut p, &mut ui, &[KeyCode::Char('c')]);
        assert!(!ui.context);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut p, &mut ui, ctrl_c, now), Action::Quit);
        assert!(!ui.context);
    }

    #[test]
    fn question_mark_opens_help_and_pauses() {
        let (mut p, mut ui) = (long_player(), UiState::default());
        p.play(Instant::now());
        keys(&mut p, &mut ui, &[KeyCode::Char('?')]);
        assert!(ui.help);
        assert_eq!(p.state(), State::Paused);
        // Other keys do nothing while help is open.
        keys(
            &mut p,
            &mut ui,
            &[KeyCode::Right, KeyCode::Char(' '), KeyCode::Char('f')],
        );
        assert_eq!(
            (p.position(), p.state(), ui.focus),
            (0, State::Paused, false)
        );
        keys(&mut p, &mut ui, &[KeyCode::Esc]);
        assert!(!ui.help);
        assert_eq!(p.state(), State::Playing, "playback resumes");

        keys(&mut p, &mut ui, &[KeyCode::Char('?'), KeyCode::Char('?')]);
        assert!(!ui.help, "? closes it too");
        keys(&mut p, &mut ui, &[KeyCode::Char('?')]);
        assert_eq!(
            handle_key(&mut p, &mut ui, press(KeyCode::Char('q')), Instant::now()),
            Action::Quit
        );
    }

    /// Preface, Chapter 1 › 1.1, Chapter 2, twenty words each.
    fn book() -> Player {
        let md = format!(
            "# Preface\n\n{w}\n\n# Chapter 1\n\n{w}\n\n## 1.1 First Steps\n\n{w}\n\n# Chapter 2\n\n{w}",
            w = "word ".repeat(20)
        );
        let units = crate::parse::markdown::units(&md, &NormalizeOptions::default());
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        Player::new(doc, Timing::default(), BlockSettings::default(), 300)
    }

    fn section_title(p: &Player) -> String {
        p.section_path()
            .last()
            .map(|s| (*s).to_owned())
            .unwrap_or_default()
    }

    #[test]
    fn t_opens_the_toc_on_the_current_section_and_pauses() {
        let (mut p, mut ui) = (book(), UiState::default());
        let now = Instant::now();
        let ch1 = p.document().toc[1].unit;
        p.jump_to(ch1 + 2, now);
        p.play(now);
        keys(&mut p, &mut ui, &[KeyCode::Char('t')]);
        assert_eq!(ui.toc.map(|s| s.selected), Some(1));
        assert_eq!(p.state(), State::Paused);
        // Other keys do nothing while it is open.
        keys(
            &mut p,
            &mut ui,
            &[KeyCode::Char(' '), KeyCode::Char('f'), KeyCode::Right],
        );
        assert_eq!((p.state(), ui.focus), (State::Paused, false));
        keys(&mut p, &mut ui, &[KeyCode::Esc]);
        assert!(ui.toc.is_none());
        assert_eq!(p.state(), State::Playing, "closing resumes");
    }

    #[test]
    fn enter_jumps_to_the_selected_section() {
        let (mut p, mut ui) = (book(), UiState::default());
        let now = Instant::now();
        p.play(now);
        keys(
            &mut p,
            &mut ui,
            &[
                KeyCode::Char('t'),
                KeyCode::Char('j'),
                KeyCode::Down,
                KeyCode::Enter,
            ],
        );
        assert!(ui.toc.is_none());
        assert_eq!(section_title(&p), "1.1 First Steps");
        assert_eq!(
            p.state(),
            State::Playing,
            "was playing: carries on from there"
        );

        // From paused, it stays paused at the section.
        p.pause();
        keys(
            &mut p,
            &mut ui,
            &[KeyCode::Char('t'), KeyCode::End, KeyCode::Enter],
        );
        assert_eq!(
            (section_title(&p), p.state()),
            ("Chapter 2".to_owned(), State::Paused)
        );
    }

    #[test]
    fn toc_selection_is_clamped_and_pages() {
        let (mut p, mut ui) = (book(), UiState::default());
        keys(
            &mut p,
            &mut ui,
            &[
                KeyCode::Char('t'),
                KeyCode::Up,
                KeyCode::Char('k'),
                KeyCode::Home,
            ],
        );
        assert_eq!(ui.toc.map(|s| s.selected), Some(0));
        keys(&mut p, &mut ui, &[KeyCode::PageDown]);
        assert_eq!(
            ui.toc.map(|s| s.selected),
            Some(3),
            "a page of 10 is clamped to the last"
        );
        keys(&mut p, &mut ui, &[KeyCode::PageUp, KeyCode::Char('t')]);
        assert!(ui.toc.is_none());
        keys(&mut p, &mut ui, &[KeyCode::Char('t')]);
        assert_eq!(
            handle_key(&mut p, &mut ui, press(KeyCode::Char('q')), Instant::now()),
            Action::Quit
        );
    }

    #[test]
    fn t_without_sections_says_so() {
        let (mut p, mut ui) = (long_player(), UiState::default());
        let now = Instant::now();
        handle_key(&mut p, &mut ui, press(KeyCode::Char('t')), now);
        assert!(ui.toc.is_none());
        assert_eq!(ui.message(now), Some("no sections in this document"));
    }

    #[test]
    fn key_releases_are_ignored() {
        let mut p = player();
        let mut release = press(KeyCode::Char(' '));
        release.kind = KeyEventKind::Release;
        handle_key(&mut p, &mut UiState::default(), release, Instant::now());
        assert_eq!(p.state(), State::Paused);
    }
}
