//! Acceptance criteria from the spec that can run without a terminal.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Color;
use ratatui::Terminal;
use rsvp::app::handle_key;
use rsvp::blocks::BlockSettings;
use rsvp::model::{Block, BreakKind, Pause, Unit};
use rsvp::normalize::NormalizeOptions;
use rsvp::parse::{load, Input};
use rsvp::player::{Player, State, View};
use rsvp::timing::Timing;
use rsvp::ui::{self, Theme, UiState};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Plays the whole document with simulated time, ticking exactly at each
/// deadline, and returns how long it took.
fn play_through(player: &mut Player) -> Duration {
    let t0 = Instant::now();
    player.play(t0);
    let mut end = t0;
    while let Some(deadline) = player.next_deadline() {
        end = deadline;
        player.tick(deadline);
    }
    assert_eq!(player.state(), State::Finished);
    end - t0
}

/// Spec: a 300-word `.txt` at 300 WPM plays in 60–75 s, including
/// punctuation pauses and the resume ramp.
#[test]
fn three_hundred_words_at_300_wpm_take_60_to_75_seconds() {
    let doc = load(
        &Input::File(fixture("accept_300.txt")),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap();

    // The fixture is what the spec says it is.
    let words: Vec<_> = doc
        .units
        .iter()
        .filter_map(|u| match u {
            Unit::Word(w) => Some(w),
            _ => None,
        })
        .collect();
    let sentences = words.iter().filter(|w| w.pause == Pause::Sentence).count();
    let breaks = doc
        .units
        .iter()
        .filter(|u| matches!(u, Unit::Break(BreakKind::Paragraph)))
        .count();
    assert_eq!(words.len(), 300);
    assert_eq!(sentences, 20);
    assert_eq!(breaks + 1, 4, "paragraphs");

    let mut player = Player::new(doc, Timing::default(), BlockSettings::default(), 300);
    let total = play_through(&mut player);
    println!("accept_300.txt at 300 WPM: {:.2} s", total.as_secs_f64());
    assert!(
        (Duration::from_secs(60)..=Duration::from_secs(75)).contains(&total),
        "took {total:?}"
    );
}

fn screen(t: &Terminal<TestBackend>) -> Vec<String> {
    let buf = t.backend().buffer();
    (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

fn press(player: &mut Player, ui: &mut UiState, code: KeyCode, times: usize, now: Instant) {
    for _ in 0..times {
        handle_key(player, ui, KeyEvent::new(code, KeyModifiers::NONE), now);
    }
}

/// Spec: a Markdown file with a fenced code block pauses on it and shows it
/// highlighted, scrollable, with indentation intact.
#[test]
fn fenced_code_block_pauses_and_is_highlighted_scrollable_and_indented() {
    let doc = load(
        &Input::File(fixture("accept_code.md")),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap();
    let mut player = Player::new(doc, Timing::default(), BlockSettings::default(), 300);
    let mut ui = UiState::default();
    let theme = Theme::default();
    let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();

    // Pauses: playback runs into the block and stops there.
    let mut now = Instant::now();
    player.play(now);
    while player.state() == State::Playing {
        now = player.next_deadline().unwrap();
        player.tick(now);
    }
    assert_eq!(player.state(), State::InBlock);
    assert!(matches!(
        player.view(),
        View::Panel(Block::Code { lang: Some(lang), .. }) if lang == "rust"
    ));
    assert_eq!(player.next_deadline(), None);
    assert!(
        !player.tick(now + Duration::from_secs(3600)),
        "waits for Space"
    );

    term.draw(|f| ui::render(f, &player, &mut ui, &theme))
        .unwrap();
    let rows = screen(&term);
    let text = rows.join("\n");
    assert!(text.contains("code · rust · 88 lines"), "{text}");

    // Highlighted: the `use` keyword has a syntax colour.
    let (y, row) = rows
        .iter()
        .enumerate()
        .find(|(_, r)| r.contains("use std::collections::HashMap;"))
        .expect("first line visible");
    let x = row.chars().take_while(|&c| c != 'u').count() as u16;
    let fg = term.backend().buffer()[(x, y as u16)].fg;
    assert!(
        matches!(fg, Color::Rgb(..)),
        "`use` is coloured, got {fg:?}"
    );

    // Indentation intact: four spaces before the body, eight inside the loop.
    assert!(
        text.contains("│     let mut counts = HashMap::new();"),
        "{text}"
    );
    assert!(text.contains("│         *counts.entry"), "{text}");

    // Scrolls vertically.
    press(&mut player, &mut ui, KeyCode::Char('j'), 20, now);
    term.draw(|f| ui::render(f, &player, &mut ui, &theme))
        .unwrap();
    let text = screen(&term).join("\n");
    assert!(!text.contains("use std::collections"), "{text}");
    assert!(text.contains("fn step_"), "{text}");

    // Scrolls horizontally to the end of the widest line, without wrapping.
    press(&mut player, &mut ui, KeyCode::Char('j'), 100, now);
    press(&mut player, &mut ui, KeyCode::Char('l'), 50, now);
    term.draw(|f| ui::render(f, &player, &mut ui, &theme))
        .unwrap();
    let text = screen(&term).join("\n");
    assert!(text.contains("right edge of any panel"), "{text}");
    assert!(!text.contains("let text ="), "{text}");

    // Space leaves the block and playback carries on after it.
    press(&mut player, &mut ui, KeyCode::Char(' '), 1, now);
    assert_eq!(player.state(), State::Playing);
    assert!(matches!(player.current(), Some(Unit::Word(w)) if w.text == "Text"));
}
