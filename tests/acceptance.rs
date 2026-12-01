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

/// Spec: quitting and reopening a file resumes at the same unit. After a
/// small edit to the file, it resumes at the same passage.
#[test]
fn quitting_and_reopening_resumes_at_the_same_place() {
    use rsvp::state::{self, Found, Positions};

    let dir = std::env::temp_dir().join(format!("rsvp-accept-resume-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let book = dir.join("book.txt");
    let state_file = dir.join("state/positions.json");
    std::fs::copy(fixture("accept_300.txt"), &book).unwrap();
    let opts = NormalizeOptions::default();
    let open = || load(&Input::File(book.clone()), None, &opts).unwrap();

    // Read to some point and quit: the position is saved.
    let doc = open();
    let key = state::parse_key(doc.source.format, &opts);
    let mut player = Player::new(doc, Timing::default(), BlockSettings::default(), 350);
    let now = Instant::now();
    player.jump_to_percent(60, now);
    let quit_at = player.position();
    let quit_word = match player.current() {
        Some(Unit::Word(w)) => w.text.clone(),
        other => panic!("expected a word, got {other:?}"),
    };
    let mut positions = Positions::default();
    positions.record(player.document(), &key, quit_at, player.wpm(), 1_000);
    positions.save(&state_file).unwrap();

    // Reopen: the same unit and WPM.
    let doc = open();
    let resume = Positions::load(&state_file)
        .unwrap()
        .find(&doc, &key)
        .unwrap();
    assert_eq!(
        (resume.index, resume.wpm, resume.found),
        (quit_at, 350, Found::Exact)
    );

    // A small edit before the saved place: the same passage, shifted.
    let text = std::fs::read_to_string(&book).unwrap();
    std::fs::write(&book, format!("An added first sentence. {text}")).unwrap();
    let doc = open();
    let resume = Positions::load(&state_file)
        .unwrap()
        .find(&doc, &key)
        .unwrap();
    assert_eq!(resume.found, Found::Anchored);
    assert_eq!(resume.index, quit_at + 4, "four words were added before it");
    assert!(matches!(&doc.units[resume.index], Unit::Word(w) if w.text == quit_word));

    std::fs::remove_dir_all(&dir).unwrap();
}

/// Spec: a PDF with code in a monospace font gives a `Block::Code` with its
/// line breaks kept.
#[cfg(feature = "pdf")]
#[test]
fn pdf_monospace_code_becomes_a_code_block_with_its_lines() {
    let doc = load(
        &Input::File(fixture("sample.pdf")),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap();
    let code: Vec<&Block> = doc
        .units
        .iter()
        .filter_map(|u| match u {
            Unit::Block(b @ Block::Code { .. }) => Some(b),
            _ => None,
        })
        .collect();
    assert_eq!(
        code,
        [&Block::Code {
            lang: None,
            lines: vec![
                "fn main() {".into(),
                "    for word in text.split_whitespace() {".into(),
                "        show(word);".into(),
                "    }".into(),
                "}".into(),
            ],
        }]
    );

    // With --no-detect the same code is read as words.
    let words_only = NormalizeOptions {
        detect_structure: false,
        ..NormalizeOptions::default()
    };
    let doc = load(&Input::File(fixture("sample.pdf")), None, &words_only).unwrap();
    assert!(!doc.units.iter().any(|u| matches!(u, Unit::Block(_))));
}

/// Spec: the policy for each block type (code, table, math, image) can be
/// set from the CLI, the config and the `b` key. The CLI flags for all four
/// are tested in `main.rs` (`policy_flags_override_defaults`).
#[test]
fn every_block_policy_is_settable_from_config_and_b() {
    use rsvp::blocks::Policy;
    use rsvp::config::Config;
    use rsvp::model::BlockKind;

    // Config: all four types.
    let config = Config::parse(
        "[blocks]\ncode = \"lines\"\ntable = \"timed\"\nmath = \"skip\"\nimage = \"pause\"",
    )
    .unwrap();
    let blocks = config.block_settings();
    assert_eq!(
        [blocks.code, blocks.table, blocks.math, blocks.image],
        [Policy::Lines, Policy::Timed, Policy::Skip, Policy::Pause]
    );

    // `b`: on a block of each type, it switches that type and no other.
    let md = "```\ncode\n```\n\n| a |\n|---|\n| 1 |\n\n$$x$$\n\n![alt](i.png)\n";
    let units = rsvp::parse::markdown::units(md, &NormalizeOptions::default());
    let block_at = |kind: BlockKind| {
        units
            .iter()
            .position(|u| matches!(u, Unit::Block(b) if b.kind() == kind))
            .unwrap()
    };
    for kind in [
        BlockKind::Code,
        BlockKind::Table,
        BlockKind::Math,
        BlockKind::Image,
    ] {
        let doc = rsvp::model::Document::new(
            units.clone(),
            rsvp::model::SourceMeta::new(None, rsvp::model::Format::Markdown, b""),
        );
        let mut player = Player::new(doc, Timing::default(), BlockSettings::default(), 300);
        let mut ui = UiState::default();
        let now = Instant::now();
        player.jump_to(block_at(kind), now);
        let before = player.block_settings().clone();
        press(&mut player, &mut ui, KeyCode::Char('b'), 1, now);
        let after = player.block_settings();
        assert_eq!(after.policy(kind), before.policy(kind).next(), "{kind:?}");
        for other in [
            BlockKind::Code,
            BlockKind::Table,
            BlockKind::Math,
            BlockKind::Image,
        ] {
            if other != kind {
                assert_eq!(
                    after.policy(other),
                    before.policy(other),
                    "{kind:?} changed {other:?}"
                );
            }
        }
    }
}

/// Spec: in a book with bookmarks the reader can tell which section they
/// are in, playback stops at each new chapter, and the table of contents
/// jumps to any section.
#[cfg(feature = "pdf")]
#[test]
fn book_sections_chapter_cards_and_toc_jumps() {
    let doc = load(
        &Input::File(fixture("book.pdf")),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap();
    // The TOC is the bookmarks, each at its heading.
    let toc: Vec<(u8, &str)> = doc
        .toc
        .iter()
        .map(|s| (s.level, s.title.as_str()))
        .collect();
    assert_eq!(
        toc,
        [
            (1, "Preface"),
            (1, "Chapter 1: Getting Going"),
            (2, "1.1 First Steps"),
            (1, "Chapter 2 Going Further"),
        ]
    );

    let mut player = Player::new(doc, Timing::default(), BlockSettings::default(), 300);
    let mut ui = UiState::default();
    let mut now = Instant::now();
    player.play(now);
    assert_eq!(player.section_path(), ["Preface"]);

    // Playback stops on a card at each new chapter; Space continues.
    let mut cards = Vec::new();
    while player.state() != State::Finished {
        match player.next_deadline() {
            Some(deadline) => {
                now = deadline;
                player.tick(now);
            }
            None => {
                if let View::ChapterCard {
                    number,
                    total,
                    title,
                } = player.view()
                {
                    cards.push((number, total, title.to_owned()));
                }
                press(&mut player, &mut ui, KeyCode::Char(' '), 1, now);
            }
        }
    }
    assert_eq!(
        cards,
        [
            (2, 3, "Chapter 1: Getting Going".to_owned()),
            (3, 3, "Chapter 2 Going Further".to_owned()),
        ],
        "no card for the sub-section"
    );

    // t, move to "1.1 First Steps", Enter: there, under its chapter.
    player.jump_to(0, now);
    press(&mut player, &mut ui, KeyCode::Char('t'), 1, now);
    press(&mut player, &mut ui, KeyCode::Char('j'), 2, now);
    press(&mut player, &mut ui, KeyCode::Enter, 1, now);
    assert_eq!(
        player.section_path(),
        ["Chapter 1: Getting Going", "1.1 First Steps"]
    );
    assert!(
        matches!(player.current(), Some(Unit::Heading { text, .. }) if text == "1.1 First Steps")
    );
    assert_eq!(player.chapter().map(|c| (c.number, c.total)), Some((2, 3)));
}
