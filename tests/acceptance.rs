//! Acceptance criteria from the spec that can run without a terminal.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rsvp::blocks::BlockSettings;
use rsvp::model::{BreakKind, Pause, Unit};
use rsvp::normalize::NormalizeOptions;
use rsvp::parse::{load, Input};
use rsvp::player::{Player, State};
use rsvp::timing::Timing;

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
