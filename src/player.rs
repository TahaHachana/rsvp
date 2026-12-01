//! Playback state machine and clock. No terminal code lives here.
//!
//! The player never reads the clock itself: every method that depends on
//! time takes `now`. The event loop passes `Instant::now()`; tests pass a
//! fixed start plus whatever offset they want, which makes timing exact.

use std::time::{Duration, Instant};

use crate::model::{BreakKind, Document, Unit};
use crate::timing::Timing;

pub const MIN_WPM: u32 = 50;
pub const MAX_WPM: u32 = 2000;

/// If a deadline was missed by more than this (a stalled terminal, a
/// suspended laptop), the next unit is timed from now instead of from the
/// missed deadline, so playback does not race to catch up.
pub const MAX_LAG: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Playing,
    Paused,
    Finished,
}

#[derive(Debug)]
pub struct Player {
    doc: Document,
    timing: Timing,
    wpm: u32,
    /// Index of the unit on screen. Always a shown unit (see `is_shown`)
    /// unless the document has none.
    pos: usize,
    state: State,
    /// When the current unit's time is up. `Some` only while playing.
    deadline: Option<Instant>,
    /// Units shown since the last resume, for the speed ramp.
    ramp_k: usize,
}

impl Player {
    /// A paused player at the first shown unit, or finished if the
    /// document has nothing to show.
    pub fn new(doc: Document, timing: Timing, wpm: u32) -> Self {
        let first = next_shown(&doc.units, 0);
        Self {
            pos: first.unwrap_or(0),
            state: if first.is_some() {
                State::Paused
            } else {
                State::Finished
            },
            doc,
            timing,
            wpm: wpm.clamp(MIN_WPM, MAX_WPM),
            deadline: None,
            ramp_k: 0,
        }
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn wpm(&self) -> u32 {
        self.wpm
    }

    /// The unit on screen.
    pub fn current(&self) -> Option<&Unit> {
        self.doc.units.get(self.pos)
    }

    /// When the player next needs a `tick`. The event loop can wait for
    /// input until then.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Starts or resumes playback. The speed ramp restarts and the current
    /// unit gets its full time again.
    ///
    /// Until block policies arrive (RSVP-13), every block behaves like the
    /// `pause` policy: playback stops on it, and resuming moves past it.
    pub fn play(&mut self, now: Instant) {
        if self.state != State::Paused {
            return;
        }
        if matches!(self.current(), Some(Unit::Block(_))) {
            match next_shown(&self.doc.units, self.pos + 1) {
                Some(next) => self.pos = next,
                None => {
                    self.state = State::Finished;
                    return;
                }
            }
        }
        self.state = State::Playing;
        self.ramp_k = 0;
        self.start_unit(now);
    }

    pub fn pause(&mut self) {
        if self.state == State::Playing {
            self.state = State::Paused;
            self.deadline = None;
        }
    }

    pub fn toggle(&mut self, now: Instant) {
        match self.state {
            State::Playing => self.pause(),
            State::Paused => self.play(now),
            State::Finished => {}
        }
    }

    /// Sets the speed, clamped to `MIN_WPM..=MAX_WPM`. The unit on screen
    /// keeps its deadline; the new speed applies from the next one.
    pub fn set_wpm(&mut self, wpm: u32) {
        self.wpm = wpm.clamp(MIN_WPM, MAX_WPM);
    }

    pub fn adjust_wpm(&mut self, delta: i32) {
        self.set_wpm(self.wpm.saturating_add_signed(delta));
    }

    /// Advances playback if the current unit's time is up. Returns whether
    /// the unit on screen changed.
    ///
    /// At most one unit advances per call, so every unit is on screen for
    /// at least one frame. The next deadline counts from the missed one,
    /// not from `now`, so a late tick does not make timing drift.
    pub fn tick(&mut self, now: Instant) -> bool {
        let Some(deadline) = self.deadline else {
            return false;
        };
        if now < deadline {
            return false;
        }
        let start = if now - deadline > MAX_LAG {
            now
        } else {
            deadline
        };
        match next_shown(&self.doc.units, self.pos + 1) {
            None => {
                self.state = State::Finished;
                self.deadline = None;
                false
            }
            Some(next) => {
                self.pos = next;
                self.start_unit(start);
                true
            }
        }
    }

    /// Times the current unit from `start`, or pauses on a block.
    fn start_unit(&mut self, start: Instant) {
        match self
            .timing
            .duration(&self.doc.units, self.pos, self.wpm, self.ramp_k)
        {
            Some(d) => {
                self.deadline = Some(start + d);
                self.ramp_k += 1;
            }
            None => {
                self.state = State::Paused;
                self.deadline = None;
            }
        }
    }
}

/// Whether a unit is ever on screen. Paragraph, section and quote markers
/// only shape timing and rendering.
fn is_shown(unit: &Unit) -> bool {
    !matches!(
        unit,
        Unit::Break(
            BreakKind::Paragraph | BreakKind::Section | BreakKind::QuoteStart | BreakKind::QuoteEnd
        )
    )
}

/// The first shown unit at or after `from`.
fn next_shown(units: &[Unit], from: usize) -> Option<usize> {
    units
        .iter()
        .enumerate()
        .skip(from)
        .find(|(_, u)| is_shown(u))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, Format, InlineStyle, Pause, SourceMeta, Word};

    fn word(text: &str) -> Unit {
        Unit::Word(Word {
            text: text.to_owned(),
            orp: 0,
            pause: Pause::None,
            style: InlineStyle::default(),
        })
    }

    fn block() -> Unit {
        Unit::Block(Block::Code {
            lang: None,
            lines: vec!["x".to_owned()],
        })
    }

    fn para() -> Unit {
        Unit::Break(BreakKind::Paragraph)
    }

    /// Player at 300 WPM: base 200 ms, so a 4-letter word takes 200 ms at
    /// full speed and 400 ms as the first word after a resume.
    fn player(units: Vec<Unit>) -> Player {
        let doc = Document::new(units, SourceMeta::new(None, Format::Text, b""));
        Player::new(doc, Timing::default(), 300)
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Ramp speeds for k = 0..5 are 0.5, 0.6, 0.7, 0.8, 0.9, so 4-letter
    /// words take 400, 333.3, 285.7, 250, 222.2 ms, then 200 ms.
    fn ramped(k: u32) -> Duration {
        ms(200).div_f64(0.5 + 0.1 * f64::from(k))
    }

    #[test]
    fn starts_paused_on_the_first_shown_unit() {
        let p = player(vec![para(), word("aaaa"), word("bbbb")]);
        assert_eq!(p.state(), State::Paused);
        assert_eq!(p.position(), 1);
        assert_eq!(p.next_deadline(), None);
    }

    #[test]
    fn empty_document_is_finished() {
        let mut p = player(vec![]);
        assert_eq!(p.state(), State::Finished);
        p.play(Instant::now());
        assert_eq!(p.state(), State::Finished);
        let p = player(vec![para()]);
        assert_eq!(p.state(), State::Finished);
    }

    #[test]
    fn advances_at_each_deadline_with_the_ramp() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb"), word("cccc")]);
        p.play(t0);
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.next_deadline(), Some(t0 + ramped(0)));

        assert!(!p.tick(t0 + ramped(0) - ms(1)));
        assert_eq!(p.position(), 0);

        assert!(p.tick(t0 + ramped(0)));
        assert_eq!(p.position(), 1);
        assert_eq!(p.next_deadline(), Some(t0 + ramped(0) + ramped(1)));
    }

    #[test]
    fn late_ticks_do_not_drift() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb"), word("cccc")]);
        p.play(t0);
        // Tick 30 ms late: the next deadline still counts from the missed one.
        p.tick(t0 + ramped(0) + ms(30));
        assert_eq!(p.next_deadline(), Some(t0 + ramped(0) + ramped(1)));
    }

    #[test]
    fn long_stall_resyncs_and_advances_one_unit() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb"), word("cccc")]);
        p.play(t0);
        let late = t0 + Duration::from_secs(10);
        assert!(p.tick(late));
        assert_eq!(p.position(), 1, "one unit per tick, no racing ahead");
        assert_eq!(p.next_deadline(), Some(late + ramped(1)));
    }

    #[test]
    fn pause_stops_and_resume_restarts_the_ramp() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb"), word("cccc")]);
        p.play(t0);
        p.tick(t0 + ramped(0));
        p.pause();
        assert_eq!(p.state(), State::Paused);
        assert_eq!(p.next_deadline(), None);
        assert!(!p.tick(t0 + Duration::from_secs(60)));
        assert_eq!(p.position(), 1);

        let t1 = t0 + Duration::from_secs(60);
        p.toggle(t1);
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.position(), 1, "resume replays the current word");
        assert_eq!(p.next_deadline(), Some(t1 + ramped(0)));
    }

    #[test]
    fn skips_hidden_breaks() {
        let t0 = Instant::now();
        let mut p = player(vec![
            word("aaaa"),
            para(),
            Unit::Break(BreakKind::QuoteStart),
            word("bbbb"),
        ]);
        p.play(t0);
        // `aaaa` is followed by a paragraph break: 1.0 × (1 + 1.5) / 0.5.
        let first = ms(1000);
        assert_eq!(p.next_deadline(), Some(t0 + first));
        p.tick(t0 + first);
        assert_eq!(p.position(), 3);
    }

    #[test]
    fn finishes_after_the_last_unit() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), para()]);
        p.play(t0);
        assert!(!p.tick(t0 + ms(1000)));
        assert_eq!(p.state(), State::Finished);
        assert_eq!(p.position(), 0, "the last word stays on screen");
        assert_eq!(p.next_deadline(), None);
        p.toggle(t0 + ms(2000));
        assert_eq!(p.state(), State::Finished);
    }

    #[test]
    fn pauses_on_a_block_and_resumes_past_it() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), block(), word("bbbb")]);
        p.play(t0);
        assert!(p.tick(t0 + ramped(0)));
        assert_eq!(p.position(), 1);
        assert_eq!(p.state(), State::Paused);
        assert_eq!(p.next_deadline(), None);

        let t1 = t0 + Duration::from_secs(5);
        p.play(t1);
        assert_eq!(p.position(), 2);
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.next_deadline(), Some(t1 + ramped(0)));
    }

    #[test]
    fn block_at_the_end_finishes_on_resume() {
        let t0 = Instant::now();
        let mut p = player(vec![block()]);
        assert_eq!(p.position(), 0);
        p.play(t0);
        assert_eq!(p.state(), State::Finished);
    }

    #[test]
    fn wpm_is_clamped() {
        let mut p = player(vec![word("aaaa")]);
        p.adjust_wpm(25);
        assert_eq!(p.wpm(), 325);
        p.set_wpm(10);
        assert_eq!(p.wpm(), MIN_WPM);
        p.adjust_wpm(-1000);
        assert_eq!(p.wpm(), MIN_WPM);
        p.set_wpm(u32::MAX);
        assert_eq!(p.wpm(), MAX_WPM);
    }

    #[test]
    fn new_wpm_applies_from_the_next_unit() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb")]);
        p.play(t0);
        p.set_wpm(600);
        assert_eq!(p.next_deadline(), Some(t0 + ramped(0)));
        p.tick(t0 + ramped(0));
        // Base is now 100 ms; second word after resume runs at 0.6×.
        assert_eq!(
            p.next_deadline(),
            Some(t0 + ramped(0) + ms(100).div_f64(0.6))
        );
    }
}
