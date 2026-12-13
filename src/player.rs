//! Playback state machine and clock. No terminal code lives here.
//!
//! The player never reads the clock itself: every method that depends on
//! time takes `now`. The event loop passes `Instant::now()`; tests pass a
//! fixed start plus whatever offset they want, which makes timing exact.
//!
//! A block is shown according to its policy (spec › Block handling):
//!
//! - `pause`: an optional `▸ kind` cue for one word interval, then the
//!   `InBlock` state with the block in a panel until Space.
//! - `timed`: the same, but the panel closes by itself after
//!   [`BlockSettings::timed_duration`]. Scrolling freezes that countdown.
//! - `lines`: the block plays one line at a time, like words.
//! - `skip`: a placeholder for [`SKIP_PLACEHOLDER`]; `e` expands the most
//!   recently skipped block into `pause` mode until the next block.

use std::time::{Duration, Instant};

use crate::blocks::{self, BlockSettings, Policy, SKIP_PLACEHOLDER};
use crate::model::{quote_depths, Block, BlockKind, BreakKind, Chapter, Document, Unit};
use crate::normalize::{seek_back, seek_forward};
use crate::timing::{self, Timing};

pub const MIN_WPM: u32 = 50;
pub const MAX_WPM: u32 = 2000;

/// If a deadline was missed by more than this (a stalled terminal, a
/// suspended laptop), the next step is timed from now instead of from the
/// missed deadline, so playback does not race to catch up.
pub const MAX_LAG: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Playing,
    Paused,
    /// A `pause` or `timed` block is open in its panel.
    InBlock,
    /// The current paragraph is shown as text; playback is paused.
    Peek,
    Finished,
}

/// Which part of the current unit is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The unit itself: a word, heading or list cue, or an open block panel.
    Unit,
    /// The `▸ kind` cue before a `pause` or `timed` block.
    Cue,
    /// Line `n` of a block in `lines` mode.
    Line(usize),
    /// The placeholder of a skipped block.
    Placeholder,
}

/// What the screen should show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum View<'a> {
    Nothing,
    Unit(&'a Unit),
    Cue(BlockKind),
    Line {
        block: &'a Block,
        index: usize,
    },
    Placeholder(&'a Block),
    Panel(&'a Block),
    /// The current paragraph's units, and the current unit's index in them.
    Peek {
        units: &'a [Unit],
        current: usize,
    },
    /// Paused at the start of a new chapter: its position among the
    /// chapters and its title.
    ChapterCard {
        number: usize,
        total: usize,
        title: &'a str,
    },
}

/// What a seek moves by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seek {
    Word,
    Sentence,
    Paragraph,
    Heading,
}

#[derive(Debug)]
pub struct Player {
    doc: Document,
    timing: Timing,
    blocks: BlockSettings,
    wpm: u32,
    /// Index of the current unit. Always a shown unit (see `is_shown`)
    /// unless the document has none.
    pos: usize,
    phase: Phase,
    state: State,
    /// When the current step ends: while playing, or while a `timed` block
    /// counts down.
    deadline: Option<Instant>,
    /// Steps shown since the last resume, for the speed ramp.
    ramp_k: usize,
    /// The most recently skipped block, which `e` can expand.
    last_skipped: Option<usize>,
    /// Quote nesting depth at each unit.
    quote_depths: Vec<u8>,
    /// The state to return to when peek closes.
    peek_return: Option<State>,
    /// Whether `hold` paused playback, so `release` should resume it.
    held: bool,
    /// `remaining[i]`: display time of units `i..` at full speed, in base
    /// intervals. Blocks count as zero.
    remaining: Vec<f64>,
    /// Pause at each new chapter (config `chapter_pause`).
    chapter_pause: bool,
    /// Unit indices where chapters start.
    chapter_starts: Vec<usize>,
    /// Paused on a chapter's card, before entering its first unit.
    on_card: bool,
}

impl Player {
    /// A paused player at the first shown unit, or finished if the
    /// document has nothing to show.
    pub fn new(doc: Document, timing: Timing, blocks: BlockSettings, wpm: u32) -> Self {
        let first = next_shown(&doc.units, 0);
        let quote_depths = quote_depths(&doc.units);
        let remaining = remaining_factors(&doc.units, &timing);
        let chapter_starts = doc
            .chapter_indices()
            .into_iter()
            .map(|i| doc.toc[i].unit)
            .collect();
        Self {
            pos: first.unwrap_or(0),
            phase: Phase::Unit,
            state: if first.is_some() {
                State::Paused
            } else {
                State::Finished
            },
            doc,
            timing,
            blocks,
            wpm: wpm.clamp(MIN_WPM, MAX_WPM),
            deadline: None,
            ramp_k: 0,
            last_skipped: None,
            quote_depths,
            peek_return: None,
            held: false,
            remaining,
            chapter_pause: true,
            chapter_starts,
            on_card: false,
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

    pub fn block_settings(&self) -> &BlockSettings {
        &self.blocks
    }

    /// How many block quotes the current unit is inside.
    pub fn quote_depth(&self) -> u8 {
        self.quote_depths.get(self.pos).copied().unwrap_or(0)
    }

    /// The current unit.
    pub fn current(&self) -> Option<&Unit> {
        self.doc.units.get(self.pos)
    }

    /// What the screen should show.
    pub fn view(&self) -> View<'_> {
        let Some(unit) = self.current() else {
            return View::Nothing;
        };
        if self.on_card && self.state == State::Paused {
            if let Some(ch) = self.chapter() {
                return View::ChapterCard {
                    number: ch.number,
                    total: ch.total,
                    title: &ch.section.title,
                };
            }
        }
        if self.state == State::Peek {
            let range = self.paragraph_range();
            return View::Peek {
                current: self.pos - range.start,
                units: &self.doc.units[range],
            };
        }
        match (unit, self.phase) {
            (Unit::Block(block), _) if self.state == State::InBlock => View::Panel(block),
            (Unit::Block(block), Phase::Cue) => View::Cue(block.kind()),
            (Unit::Block(block), Phase::Line(index)) => View::Line { block, index },
            (Unit::Block(block), Phase::Placeholder) => View::Placeholder(block),
            _ => View::Unit(unit),
        }
    }

    /// When the player next needs a `tick`. The event loop can wait for
    /// input until then.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Starts or resumes playback. The speed ramp restarts and the current
    /// step gets its full time again.
    pub fn play(&mut self, now: Instant) {
        if self.state != State::Paused {
            return;
        }
        self.on_card = false;
        self.state = State::Playing;
        self.ramp_k = 0;
        match self.phase {
            Phase::Line(n) => self.start_line(n, now),
            _ => self.enter(now),
        }
    }

    pub fn pause(&mut self) {
        if self.state == State::Playing {
            self.state = State::Paused;
            self.deadline = None;
        }
    }

    /// Space: play or pause, or leave an open block and resume.
    pub fn toggle(&mut self, now: Instant) {
        match self.state {
            State::Playing => self.pause(),
            State::Paused => self.play(now),
            State::InBlock => self.leave_block(now),
            State::Peek | State::Finished => {}
        }
    }

    /// Stops a `timed` block's countdown, as when the reader scrolls it.
    /// The panel then stays open like `pause` until Space.
    pub fn freeze_countdown(&mut self) {
        if self.state == State::InBlock {
            self.deadline = None;
        }
    }

    /// `e`: opens the most recently skipped block in `pause` mode. Leaving it
    /// resumes playback after the block.
    pub fn expand_skipped(&mut self) -> bool {
        let Some(i) = self.last_skipped.take() else {
            return false;
        };
        self.pos = i;
        self.phase = Phase::Unit;
        self.state = State::InBlock;
        self.deadline = None;
        self.on_card = false;
        true
    }

    /// `b`: switches the current block's type to its next policy for the
    /// rest of the session, and restarts the block under it right away
    /// (without the cue), resuming playback if it was paused. Returns the
    /// block type and its new policy, or `None` if the current unit is not
    /// a block.
    pub fn cycle_policy(&mut self, now: Instant) -> Option<(BlockKind, Policy)> {
        let kind = match self.current() {
            Some(Unit::Block(block)) => block.kind(),
            _ => return None,
        };
        let policy = self.blocks.policy(kind).next();
        self.blocks.set_policy(kind, policy);
        self.state = State::Playing;
        self.on_card = false;
        self.ramp_k = 0;
        self.enter_block(now, false);
        Some((kind, policy))
    }

    /// Moves by a word, sentence, paragraph or heading. Back goes to the
    /// start of the current sentence (paragraph, heading section) if past
    /// it, otherwise the previous one. Returns whether the position changed.
    pub fn seek(&mut self, by: Seek, forward: bool, now: Instant) -> bool {
        let units = &self.doc.units;
        let target = match (by, forward) {
            (Seek::Word, true) => next_shown(units, self.pos + 1),
            (Seek::Word, false) => prev_shown(units, self.pos),
            (Seek::Sentence, true) => seek_forward(&self.doc.sentences, self.pos),
            (Seek::Sentence, false) => seek_back(&self.doc.sentences, self.pos),
            (Seek::Paragraph, true) => seek_forward(&self.doc.paragraphs, self.pos),
            (Seek::Paragraph, false) => seek_back(&self.doc.paragraphs, self.pos),
            (Seek::Heading, _) => {
                let starts: Vec<usize> = self.doc.toc.iter().map(|s| s.unit).collect();
                if forward {
                    seek_forward(&starts, self.pos)
                } else {
                    seek_back(&starts, self.pos)
                }
            }
        };
        match target {
            Some(target) if target != self.pos => {
                self.jump_to(target, now);
                true
            }
            _ => false,
        }
    }

    /// Moves to unit `target` (or the nearest shown unit after it, else the
    /// last one). While playing, playback carries on from there with the
    /// speed ramp restarted, and a block opens by its policy. Otherwise the
    /// player is paused at the target: leaving an open block or the end by
    /// seeking stops there until Space.
    pub fn jump_to(&mut self, target: usize, now: Instant) {
        let units = &self.doc.units;
        let Some(target) = next_shown(units, target).or_else(|| prev_shown(units, units.len()))
        else {
            return;
        };
        let playing = self.state == State::Playing;
        self.on_card = false;
        self.pos = target;
        self.phase = Phase::Unit;
        self.deadline = None;
        if playing {
            self.ramp_k = 0;
            self.enter(now);
        } else {
            self.state = State::Paused;
        }
    }

    /// How far through the document the current unit is, 0–100, measured
    /// in units. [`Player::jump_to_percent`] is its inverse. A finished
    /// document is 100%: the last unit's index is one less than the unit
    /// count, so the count alone never gets there.
    pub fn percent(&self) -> u8 {
        let len = self.doc.units.len();
        if self.state == State::Finished && len > 0 {
            return 100;
        }
        if len == 0 {
            return 0;
        }
        (self.pos * 100 / len).min(100) as u8
    }

    /// Jumps to `percent` (clamped to 100) of the way through the document,
    /// like [`Player::jump_to`].
    pub fn jump_to_percent(&mut self, percent: u8, now: Instant) {
        let len = self.doc.units.len();
        self.jump_to(len * usize::from(percent.min(100)) / 100, now);
    }

    /// `p`: shows the current paragraph as text, pausing playback. Does
    /// nothing if already peeking.
    pub fn peek(&mut self) {
        if self.state == State::Peek {
            return;
        }
        self.peek_return = Some(self.state);
        self.state = State::Peek;
        self.deadline = None;
    }

    /// Closes peek and returns to the state before it. Playback resumes
    /// with the current step replayed and the ramp restarted; an open
    /// `timed` block stays open with its countdown stopped.
    pub fn unpeek(&mut self, now: Instant) {
        let Some(previous) = self.peek_return.take() else {
            return;
        };
        if previous == State::Playing {
            self.state = State::Paused;
            self.play(now);
        } else {
            self.state = previous;
        }
    }

    /// Stops time while an overlay such as help is open: pauses playback,
    /// and freezes a `timed` block's countdown.
    pub fn hold(&mut self) {
        match self.state {
            State::Playing => {
                self.pause();
                self.held = true;
            }
            State::InBlock => self.freeze_countdown(),
            State::Paused | State::Peek | State::Finished => {}
        }
    }

    /// Ends a [`Player::hold`]: resumes playback if the hold paused it.
    pub fn release(&mut self, now: Instant) {
        if std::mem::take(&mut self.held) && self.state == State::Paused {
            self.play(now);
        }
    }

    /// The unit range of the paragraph containing the current unit, from
    /// the document index.
    pub fn paragraph_range(&self) -> std::ops::Range<usize> {
        let starts = &self.doc.paragraphs;
        let i = starts.partition_point(|&s| s <= self.pos);
        let start = i.checked_sub(1).map_or(0, |i| starts[i]);
        let end = starts.get(i).copied().unwrap_or(self.doc.units.len());
        start..end
    }

    /// Estimated reading time from the current unit to the end at the
    /// current speed, without the ramp. Blocks count as zero, since how
    /// long they stay open is up to the reader.
    pub fn time_left(&self) -> Duration {
        let factor = self.remaining.get(self.pos).copied().unwrap_or(0.0);
        timing::base(self.wpm).mul_f64(factor)
    }

    /// Turns the pause at each new chapter on or off.
    pub fn set_chapter_pause(&mut self, on: bool) {
        self.chapter_pause = on;
    }

    /// Whether playback is stopped on a chapter's card.
    pub fn on_chapter_card(&self) -> bool {
        self.on_card && self.state == State::Paused
    }

    /// Estimated reading time from the current unit to the end of its
    /// chapter, like [`Player::time_left`]. `None` outside any chapter.
    pub fn chapter_time_left(&self) -> Option<Duration> {
        self.chapter()?;
        let toc = &self.doc.toc;
        let end = self
            .doc
            .chapter_indices()
            .into_iter()
            .map(|i| toc[i].unit)
            .find(|&unit| unit > self.pos)
            .unwrap_or(self.doc.units.len());
        let at = |i: usize| self.remaining.get(i).copied().unwrap_or(0.0);
        let factor = (at(self.pos) - at(end)).max(0.0);
        Some(timing::base(self.wpm).mul_f64(factor))
    }

    /// Titles of the table-of-contents sections the current unit is in,
    /// outermost first: the last entry of each level above, dropping deeper
    /// ones whenever a shallower entry starts a new section.
    pub fn section_path(&self) -> Vec<&str> {
        let mut path: Vec<(u8, &str)> = Vec::new();
        for section in &self.doc.toc {
            if section.unit > self.pos {
                break;
            }
            while path.last().is_some_and(|(l, _)| *l >= section.level) {
                path.pop();
            }
            path.push((section.level, &section.title));
        }
        path.into_iter().map(|(_, t)| t).collect()
    }

    /// Index into the table of contents of the section the current unit is
    /// in, if any.
    pub fn current_section(&self) -> Option<usize> {
        self.doc.section_at(self.pos)
    }

    /// The chapter the current unit is in, if any.
    pub fn chapter(&self) -> Option<Chapter<'_>> {
        self.doc.chapter_at(self.pos)
    }

    /// Sets the speed, clamped to `MIN_WPM..=MAX_WPM`. The current step
    /// keeps its deadline; the new speed applies from the next one.
    pub fn set_wpm(&mut self, wpm: u32) {
        self.wpm = wpm.clamp(MIN_WPM, MAX_WPM);
    }

    pub fn adjust_wpm(&mut self, delta: i32) {
        self.set_wpm(self.wpm.saturating_add_signed(delta));
    }

    /// Advances playback if the current step's time is up. Returns whether
    /// the screen changed.
    ///
    /// At most one step advances per call, so every step is on screen for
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
        match (self.state, self.phase) {
            (State::InBlock, _) => self.advance(start),
            (State::Playing, Phase::Cue) => self.open_block(start),
            (State::Playing, Phase::Line(n)) if n + 1 < self.line_count() => {
                self.start_line(n + 1, start);
            }
            (State::Playing, _) => self.advance(start),
            (State::Paused | State::Peek | State::Finished, _) => return false,
        }
        true
    }

    /// Leaves an open block and plays on from the next unit.
    fn leave_block(&mut self, now: Instant) {
        self.state = State::Playing;
        self.ramp_k = 0;
        self.advance(now);
    }

    /// Moves to the next shown unit and starts it, or finishes.
    /// Crossing into a new chapter stops on its card instead, if chapter
    /// pauses are on.
    fn advance(&mut self, start: Instant) {
        match next_shown(&self.doc.units, self.pos + 1) {
            Some(next) => {
                let crossed = self
                    .chapter_starts
                    .iter()
                    .any(|&s| self.pos < s && s <= next);
                self.pos = next;
                if self.chapter_pause && crossed {
                    self.state = State::Paused;
                    self.phase = Phase::Unit;
                    self.deadline = None;
                    self.on_card = true;
                    return;
                }
                self.state = State::Playing;
                self.enter(start);
            }
            None => {
                self.state = State::Finished;
                self.phase = Phase::Unit;
                self.deadline = None;
            }
        }
    }

    /// Starts the current unit from `start`: times a word, or begins a
    /// block according to its policy.
    fn enter(&mut self, start: Instant) {
        self.phase = Phase::Unit;
        if matches!(self.current(), Some(Unit::Block(_))) {
            self.enter_block(start, self.blocks.cue);
            return;
        }
        let d = self
            .timing
            .duration(&self.doc.units, self.pos, self.wpm, self.ramp_k);
        self.schedule(start, d.unwrap_or_default());
    }

    /// Starts the current block according to its policy, with or without
    /// the `▸ kind` cue first.
    fn enter_block(&mut self, start: Instant, cue: bool) {
        self.phase = Phase::Unit;
        let Some(Unit::Block(block)) = self.current() else {
            return;
        };
        let policy = self.blocks.policy(block.kind());
        // Reaching another block ends the chance to expand a skipped one.
        self.last_skipped = None;
        match policy {
            Policy::Pause | Policy::Timed if cue => {
                self.phase = Phase::Cue;
                let d = self.step(1.0);
                self.schedule(start, d);
            }
            Policy::Pause | Policy::Timed => self.open_block(start),
            Policy::Lines if self.line_count() > 0 => self.start_line(0, start),
            Policy::Lines => self.advance(start),
            Policy::Skip => {
                self.phase = Phase::Placeholder;
                self.last_skipped = Some(self.pos);
                self.schedule(start, SKIP_PLACEHOLDER);
            }
        }
    }

    /// Opens the current block's panel: `InBlock`, with a countdown for
    /// `timed`.
    fn open_block(&mut self, start: Instant) {
        self.phase = Phase::Unit;
        self.state = State::InBlock;
        self.deadline = match self.current() {
            Some(Unit::Block(block)) if self.blocks.policy(block.kind()) == Policy::Timed => {
                Some(start + self.blocks.timed_duration(block))
            }
            _ => None,
        };
    }

    fn start_line(&mut self, n: usize, start: Instant) {
        self.phase = Phase::Line(n);
        let factor = match self.current() {
            Some(Unit::Block(block)) => blocks::lines(block)
                .get(n)
                .map_or(1.0, |l| blocks::line_factor(l)),
            _ => 1.0,
        };
        let d = self.step(factor);
        self.schedule(start, d);
    }

    /// `factor` base intervals at the current speed and ramp.
    fn step(&self, factor: f64) -> Duration {
        let ramp = timing::ramp_speed(self.ramp_k, self.timing.ramp_words);
        timing::base(self.wpm).mul_f64(factor / ramp)
    }

    fn schedule(&mut self, start: Instant, d: Duration) {
        self.deadline = Some(start + d);
        self.ramp_k += 1;
    }

    fn line_count(&self) -> usize {
        match self.current() {
            Some(Unit::Block(block)) => blocks::lines(block).len(),
            _ => 0,
        }
    }
}

/// Suffix sums of each unit's display time in base intervals at full
/// speed: element `i` covers units `i..`, with one extra zero at the end.
fn remaining_factors(units: &[Unit], timing: &Timing) -> Vec<f64> {
    // At 60 WPM the base interval is one second, so a duration in seconds
    // is the factor itself. `usize::MAX` means past the ramp.
    let mut out = vec![0.0; units.len() + 1];
    for i in (0..units.len()).rev() {
        let factor = timing
            .duration(units, i, 60, usize::MAX)
            .map_or(0.0, |d| d.as_secs_f64());
        out[i] = out[i + 1] + factor;
    }
    out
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

/// The last shown unit before `before`.
fn prev_shown(units: &[Unit], before: usize) -> Option<usize> {
    units[..before.min(units.len())].iter().rposition(is_shown)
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
    use crate::model::{Format, InlineStyle, Pause, SourceMeta, Word};

    fn word(text: &str) -> Unit {
        Unit::Word(Word {
            text: text.to_owned(),
            orp: 0,
            pause: Pause::None,
            style: InlineStyle::default(),
        })
    }

    fn code(lines: &[&str]) -> Unit {
        Unit::Block(Block::Code {
            lang: None,
            lines: lines.iter().map(|s| (*s).to_owned()).collect(),
        })
    }

    fn image() -> Unit {
        Unit::Block(Block::Image {
            alt: "diagram".to_owned(),
            src: None,
        })
    }

    fn para() -> Unit {
        Unit::Break(BreakKind::Paragraph)
    }

    /// Player at 300 WPM: base 200 ms, so a 4-letter word takes 200 ms at
    /// full speed and 400 ms as the first step after a resume.
    fn player_with(units: Vec<Unit>, blocks: BlockSettings) -> Player {
        let doc = Document::new(units, SourceMeta::new(None, Format::Text, b""));
        Player::new(doc, Timing::default(), blocks, 300)
    }

    fn player(units: Vec<Unit>) -> Player {
        player_with(units, BlockSettings::default())
    }

    fn with_code_policy(policy: Policy) -> BlockSettings {
        BlockSettings {
            code: policy,
            ..BlockSettings::default()
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// `factor` base intervals for the k-th step after a resume. Ramp speeds
    /// for k = 0..5 are 0.5, 0.6, 0.7, 0.8, 0.9, then 1.0.
    fn ramped(k: u32, factor: f64) -> Duration {
        let speed = if k >= 5 {
            1.0
        } else {
            0.5 + 0.1 * f64::from(k)
        };
        ms(200).mul_f64(factor / speed)
    }

    /// Ticks exactly at each deadline until the state changes or `steps`
    /// run out; returns the time of the last tick.
    fn run_until(p: &mut Player, mut now: Instant, state: State, steps: usize) -> Instant {
        for _ in 0..steps {
            if p.state() == state {
                break;
            }
            let Some(d) = p.next_deadline() else { break };
            now = d;
            p.tick(now);
        }
        now
    }

    #[test]
    fn starts_paused_on_the_first_shown_unit() {
        let p = player(vec![para(), word("aaaa"), word("bbbb")]);
        assert_eq!(p.state(), State::Paused);
        assert_eq!(p.position(), 1);
        assert_eq!(p.next_deadline(), None);
        assert_eq!(p.view(), View::Unit(&word("aaaa")));
    }

    #[test]
    fn empty_document_is_finished() {
        let mut p = player(vec![]);
        assert_eq!(p.state(), State::Finished);
        assert_eq!(p.view(), View::Nothing);
        p.play(Instant::now());
        assert_eq!(p.state(), State::Finished);
        assert_eq!(player(vec![para()]).state(), State::Finished);
    }

    #[test]
    fn advances_at_each_deadline_with_the_ramp() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb"), word("cccc")]);
        p.play(t0);
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.next_deadline(), Some(t0 + ramped(0, 1.0)));

        assert!(!p.tick(t0 + ramped(0, 1.0) - ms(1)));
        assert_eq!(p.position(), 0);

        assert!(p.tick(t0 + ramped(0, 1.0)));
        assert_eq!(p.position(), 1);
        assert_eq!(
            p.next_deadline(),
            Some(t0 + ramped(0, 1.0) + ramped(1, 1.0))
        );
    }

    #[test]
    fn late_ticks_do_not_drift() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb"), word("cccc")]);
        p.play(t0);
        p.tick(t0 + ramped(0, 1.0) + ms(30));
        assert_eq!(
            p.next_deadline(),
            Some(t0 + ramped(0, 1.0) + ramped(1, 1.0))
        );
    }

    #[test]
    fn long_stall_resyncs_and_advances_one_step() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb"), word("cccc")]);
        p.play(t0);
        let late = t0 + Duration::from_secs(10);
        assert!(p.tick(late));
        assert_eq!(p.position(), 1, "one step per tick, no racing ahead");
        assert_eq!(p.next_deadline(), Some(late + ramped(1, 1.0)));
    }

    #[test]
    fn pause_stops_and_resume_restarts_the_ramp() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb"), word("cccc")]);
        p.play(t0);
        p.tick(t0 + ramped(0, 1.0));
        p.pause();
        assert_eq!(p.state(), State::Paused);
        assert_eq!(p.next_deadline(), None);
        assert!(!p.tick(t0 + Duration::from_secs(60)));
        assert_eq!(p.position(), 1);

        let t1 = t0 + Duration::from_secs(60);
        p.toggle(t1);
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.position(), 1, "resume replays the current word");
        assert_eq!(p.next_deadline(), Some(t1 + ramped(0, 1.0)));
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
        // `aaaa` is followed by a paragraph break: 1.0 × (1 + 1.5).
        let first = ramped(0, 2.5);
        assert_eq!(p.next_deadline(), Some(t0 + first));
        p.tick(t0 + first);
        assert_eq!(p.position(), 3);
    }

    #[test]
    fn finishes_after_the_last_unit() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), para()]);
        p.play(t0);
        assert!(p.tick(t0 + ramped(0, 2.5)));
        assert_eq!(p.state(), State::Finished);
        assert_eq!(p.position(), 0, "the last word stays on screen");
        assert_eq!(p.next_deadline(), None);
        p.toggle(t0 + ms(2000));
        assert_eq!(p.state(), State::Finished);
    }

    #[test]
    fn pause_policy_shows_a_cue_then_opens_the_panel() {
        let t0 = Instant::now();
        let block = code(&["a", "b"]);
        let mut p = player(vec![word("aaaa"), block.clone(), word("bbbb")]);
        p.play(t0);

        let t1 = t0 + ramped(0, 1.0);
        p.tick(t1);
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.view(), View::Cue(BlockKind::Code));
        assert_eq!(
            p.next_deadline(),
            Some(t1 + ramped(1, 1.0)),
            "one word interval"
        );

        let t2 = t1 + ramped(1, 1.0);
        p.tick(t2);
        assert_eq!(p.state(), State::InBlock);
        let Unit::Block(b) = &block else {
            unreachable!()
        };
        assert_eq!(p.view(), View::Panel(b));
        assert_eq!(p.next_deadline(), None, "pause waits for Space");
        assert!(!p.tick(t2 + Duration::from_secs(600)));

        let t3 = t2 + Duration::from_secs(5);
        p.toggle(t3);
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.position(), 2);
        assert_eq!(
            p.next_deadline(),
            Some(t3 + ramped(0, 1.0)),
            "ramp restarts"
        );
    }

    #[test]
    fn cue_can_be_turned_off() {
        let t0 = Instant::now();
        let blocks = BlockSettings {
            cue: false,
            ..BlockSettings::default()
        };
        let mut p = player_with(vec![word("aaaa"), code(&["a"])], blocks);
        p.play(t0);
        p.tick(t0 + ramped(0, 1.0));
        assert_eq!(p.state(), State::InBlock);
    }

    #[test]
    fn timed_policy_counts_down_then_moves_on() {
        let t0 = Instant::now();
        let block = code(&["fn main() {", "    go();", "}"]);
        let mut p = player_with(
            vec![word("aaaa"), block, word("bbbb")],
            with_code_policy(Policy::Timed),
        );
        p.play(t0);
        let t2 = run_until(&mut p, t0, State::InBlock, 5);
        // 3 lines, 5 tokens: 1500 + 1200 + 200 ms.
        let countdown = ms(2900);
        assert_eq!(p.next_deadline(), Some(t2 + countdown));
        assert!(p.tick(t2 + countdown));
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.position(), 2);
        // Playback continued without a resume, so the ramp keeps counting.
        assert_eq!(p.next_deadline(), Some(t2 + countdown + ramped(2, 1.0)));
    }

    #[test]
    fn scrolling_freezes_the_countdown_and_space_leaves() {
        let t0 = Instant::now();
        let mut p = player_with(
            vec![code(&["x"]), word("bbbb")],
            with_code_policy(Policy::Timed),
        );
        p.play(t0);
        let t1 = run_until(&mut p, t0, State::InBlock, 3);
        assert!(p.next_deadline().is_some());
        p.freeze_countdown();
        assert_eq!(p.next_deadline(), None);
        assert!(!p.tick(t1 + Duration::from_secs(60)));
        assert_eq!(p.state(), State::InBlock);
        p.toggle(t1 + Duration::from_secs(60));
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.position(), 1);
    }

    #[test]
    fn freeze_only_affects_open_blocks() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb")]);
        p.play(t0);
        p.freeze_countdown();
        assert!(p.next_deadline().is_some());
    }

    #[test]
    fn lines_policy_plays_each_line_by_token_count() {
        let t0 = Instant::now();
        let block = code(&["let x = 1;", "", "go();"]);
        let Unit::Block(b) = &block else {
            unreachable!()
        };
        let mut p = player_with(
            vec![block.clone(), word("bbbb")],
            with_code_policy(Policy::Lines),
        );
        p.play(t0);
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.view(), View::Line { block: b, index: 0 });
        // 4 tokens, first step after resume.
        let t1 = t0 + ramped(0, 4.0);
        assert_eq!(p.next_deadline(), Some(t1));

        p.tick(t1);
        assert_eq!(p.view(), View::Line { block: b, index: 1 });
        let t2 = t1 + ramped(1, 0.5);
        assert_eq!(p.next_deadline(), Some(t2), "blank line: half an interval");

        p.tick(t2);
        assert_eq!(p.view(), View::Line { block: b, index: 2 });
        let t3 = t2 + ramped(2, 1.0);
        p.tick(t3);
        assert_eq!(p.position(), 1);
        assert_eq!(p.view(), View::Unit(&word("bbbb")));
    }

    #[test]
    fn pausing_in_lines_mode_replays_the_current_line() {
        let t0 = Instant::now();
        let mut p = player_with(
            vec![code(&["a b", "c d e"])],
            with_code_policy(Policy::Lines),
        );
        p.play(t0);
        p.tick(t0 + ramped(0, 2.0));
        p.pause();
        let t1 = t0 + Duration::from_secs(10);
        p.play(t1);
        let Some(Unit::Block(b)) = p.current().cloned() else {
            unreachable!()
        };
        assert_eq!(
            p.view(),
            View::Line {
                block: &b,
                index: 1
            }
        );
        assert_eq!(p.next_deadline(), Some(t1 + ramped(0, 3.0)));
    }

    #[test]
    fn empty_block_in_lines_mode_is_passed_over() {
        let t0 = Instant::now();
        let mut p = player_with(
            vec![code(&[]), word("bbbb")],
            with_code_policy(Policy::Lines),
        );
        p.play(t0);
        assert_eq!(p.position(), 1);
        assert_eq!(p.state(), State::Playing);
    }

    #[test]
    fn skip_policy_shows_a_placeholder_for_600_ms() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), image(), word("bbbb")]);
        p.play(t0);
        let t1 = t0 + ramped(0, 1.0);
        p.tick(t1);
        assert!(matches!(p.view(), View::Placeholder(_)));
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.next_deadline(), Some(t1 + SKIP_PLACEHOLDER));
        p.tick(t1 + SKIP_PLACEHOLDER);
        assert_eq!(p.position(), 2);
    }

    #[test]
    fn e_expands_the_last_skipped_block_until_the_next_block() {
        let t0 = Instant::now();
        let mut p = player(vec![image(), word("aaaa"), word("bbbb"), code(&["x"])]);
        p.play(t0);
        p.tick(t0 + SKIP_PLACEHOLDER);
        assert_eq!(p.position(), 1, "past the image");

        assert!(p.expand_skipped());
        assert_eq!(p.state(), State::InBlock);
        assert_eq!(p.position(), 0);
        assert!(matches!(p.view(), View::Panel(Block::Image { .. })));
        assert_eq!(p.next_deadline(), None, "expanded blocks wait like pause");
        assert!(!p.expand_skipped(), "only once");

        p.toggle(t0 + Duration::from_secs(3));
        assert_eq!(p.position(), 1, "leaving resumes after the block");

        // Reaching the next block ends the chance to expand.
        let mut p = player(vec![image(), word("aaaa"), code(&["x"])]);
        p.play(t0);
        run_until(&mut p, t0, State::InBlock, 10);
        assert!(!p.expand_skipped());
    }

    #[test]
    fn b_cycles_the_current_block_policy_and_restarts_it() {
        let t0 = Instant::now();
        let mut p = player(vec![
            word("aaaa"),
            code(&["a b", "c"]),
            word("bbbb"),
            code(&["x"]),
        ]);
        p.play(t0);
        let t1 = run_until(&mut p, t0, State::InBlock, 5);

        // pause -> timed: the panel stays open and starts counting down.
        assert_eq!(p.cycle_policy(t1), Some((BlockKind::Code, Policy::Timed)));
        assert_eq!(p.state(), State::InBlock);
        assert!(p.next_deadline().is_some());

        // timed -> lines: plays line by line, no cue.
        assert_eq!(p.cycle_policy(t1), Some((BlockKind::Code, Policy::Lines)));
        assert_eq!(p.state(), State::Playing);
        assert!(matches!(p.view(), View::Line { index: 0, .. }));

        // lines -> skip: placeholder.
        assert_eq!(p.cycle_policy(t1), Some((BlockKind::Code, Policy::Skip)));
        assert!(matches!(p.view(), View::Placeholder(_)));

        // The new policy applies to later code blocks too.
        run_until(&mut p, t1, State::Finished, 10);
        assert_eq!(p.block_settings().code, Policy::Skip);

        // Not on a block: nothing happens.
        let mut p = player(vec![word("aaaa")]);
        assert_eq!(p.cycle_policy(t0), None);
        assert_eq!(p.block_settings(), &BlockSettings::default());
    }

    #[test]
    fn block_first_and_last() {
        let t0 = Instant::now();
        let mut p = player(vec![code(&["x"])]);
        assert_eq!(p.position(), 0);
        p.play(t0);
        assert_eq!(p.view(), View::Cue(BlockKind::Code));
        run_until(&mut p, t0, State::InBlock, 3);
        p.toggle(t0 + Duration::from_secs(1));
        assert_eq!(p.state(), State::Finished);
    }

    #[test]
    fn quote_depth_follows_the_position() {
        let t0 = Instant::now();
        let mut p = player(vec![
            word("aaaa"),
            Unit::Break(BreakKind::QuoteStart),
            word("bbbb"),
            Unit::Break(BreakKind::QuoteEnd),
            word("cccc"),
        ]);
        assert_eq!(p.quote_depth(), 0);
        p.play(t0);
        let t1 = t0 + ramped(0, 1.0);
        p.tick(t1);
        assert_eq!((p.position(), p.quote_depth()), (2, 1));
        p.tick(t1 + ramped(1, 1.0));
        assert_eq!((p.position(), p.quote_depth()), (4, 0));
    }

    /// "One two. Three four.¶Five six." with a heading, built through the
    /// Markdown parser so the index is real.
    fn nav_player() -> Player {
        let units = crate::parse::markdown::units(
            "# Start\n\nOne two. Three four.\n\n## Next\n\nFive six.",
            &crate::normalize::NormalizeOptions::default(),
        );
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        Player::new(doc, Timing::default(), BlockSettings::default(), 300)
    }

    fn text(p: &Player) -> String {
        match p.current() {
            Some(Unit::Word(w)) => w.text.clone(),
            Some(Unit::Heading { text, .. }) => format!("# {text}"),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn word_seek_steps_over_hidden_breaks() {
        let t0 = Instant::now();
        let mut p = nav_player();
        assert_eq!(text(&p), "# Start");
        assert!(p.seek(Seek::Word, true, t0));
        assert_eq!(text(&p), "One", "paragraph break stepped over");
        assert!(p.seek(Seek::Word, false, t0));
        assert_eq!(text(&p), "# Start");
        assert!(!p.seek(Seek::Word, false, t0), "nothing before the start");
    }

    #[test]
    fn sentence_seek_back_twice_goes_one_further() {
        let t0 = Instant::now();
        let mut p = nav_player();
        p.seek(Seek::Sentence, true, t0);
        p.seek(Seek::Sentence, true, t0);
        assert_eq!(text(&p), "Three");
        p.seek(Seek::Word, true, t0);
        assert_eq!(text(&p), "four.");
        p.seek(Seek::Sentence, false, t0);
        assert_eq!(text(&p), "Three", "back to the start of this sentence");
        p.seek(Seek::Sentence, false, t0);
        assert_eq!(text(&p), "One", "then the one before");
    }

    #[test]
    fn paragraph_and_heading_seek() {
        let t0 = Instant::now();
        let mut p = nav_player();
        p.seek(Seek::Paragraph, true, t0);
        assert_eq!(text(&p), "One");
        p.seek(Seek::Paragraph, true, t0);
        assert_eq!(text(&p), "# Next");
        p.seek(Seek::Heading, false, t0);
        assert_eq!(text(&p), "# Start");
        p.seek(Seek::Heading, true, t0);
        assert_eq!(text(&p), "# Next");
        assert!(
            !p.seek(Seek::Heading, true, t0),
            "no heading after the last"
        );
    }

    #[test]
    fn seeking_while_playing_keeps_playing_and_restarts_the_ramp() {
        let t0 = Instant::now();
        let mut p = nav_player();
        p.play(t0);
        let t1 = run_until(&mut p, t0, State::Finished, 3);
        assert_eq!(p.state(), State::Playing);
        p.seek(Seek::Paragraph, true, t1);
        assert_eq!(p.state(), State::Playing);
        // Heading: 2.0 base intervals, first step after the seek.
        assert_eq!(p.next_deadline(), Some(t1 + ramped(0, 2.0)));
    }

    #[test]
    fn seeking_while_paused_stays_paused() {
        let t0 = Instant::now();
        let mut p = nav_player();
        p.seek(Seek::Sentence, true, t0);
        assert_eq!(p.state(), State::Paused);
        assert_eq!(p.next_deadline(), None);
    }

    #[test]
    fn seeking_into_a_block_while_playing_opens_it_by_policy() {
        let t0 = Instant::now();
        let mut p = player(vec![
            word("aaaa"),
            para(),
            code(&["x"]),
            para(),
            word("bbbb"),
        ]);
        p.play(t0);
        p.seek(Seek::Word, true, t0);
        assert_eq!(p.position(), 2);
        assert_eq!(
            p.view(),
            View::Cue(BlockKind::Code),
            "pause policy: cue first"
        );

        // Out of an open block by seeking: paused there.
        let t1 = run_until(&mut p, t0, State::InBlock, 3);
        p.seek(Seek::Word, true, t1);
        assert_eq!((p.position(), p.state()), (4, State::Paused));
    }

    #[test]
    fn seeking_back_from_the_end_pauses_there() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb")]);
        p.play(t0);
        run_until(&mut p, t0, State::Finished, 5);
        assert_eq!(p.state(), State::Finished);
        p.seek(Seek::Word, false, t0);
        assert_eq!((p.position(), p.state()), (0, State::Paused));
    }

    #[test]
    fn jump_to_clamps_to_shown_units() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), para(), word("bbbb"), para()]);
        p.jump_to(1, t0);
        assert_eq!(p.position(), 2, "hidden break: next shown unit");
        p.jump_to(99, t0);
        assert_eq!(p.position(), 2, "past the end: last shown unit");
        p.jump_to(0, t0);
        assert_eq!(p.position(), 0);
    }

    #[test]
    fn percent_and_jump_to_percent() {
        let t0 = Instant::now();
        let words: Vec<Unit> = (0..200).map(|_| word("aaaa")).collect();
        let mut p = player(words);
        assert_eq!(p.percent(), 0);
        p.jump_to_percent(42, t0);
        assert_eq!((p.position(), p.percent()), (84, 42));
        p.jump_to_percent(100, t0);
        assert_eq!(p.position(), 199, "100% is the last unit");
        p.jump_to_percent(250, t0);
        assert_eq!(p.position(), 199, "clamped");
        p.jump_to_percent(0, t0);
        assert_eq!(p.position(), 0);
        assert_eq!(player(vec![]).percent(), 0);
    }

    #[test]
    fn peek_pauses_and_returns_to_playing() {
        let t0 = Instant::now();
        let mut p = nav_player();
        p.play(t0);
        let t1 = run_until(&mut p, t0, State::Finished, 2);
        let pos = p.position();
        p.peek();
        assert_eq!(p.state(), State::Peek);
        assert_eq!(p.next_deadline(), None);
        assert!(
            !p.tick(t1 + Duration::from_secs(60)),
            "paused while peeking"
        );
        p.peek();
        assert_eq!(p.state(), State::Peek, "peeking twice is harmless");

        let t2 = t1 + Duration::from_secs(60);
        p.unpeek(t2);
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.position(), pos);
        assert!(p.next_deadline().unwrap() > t2, "current word replays");
    }

    #[test]
    fn peek_returns_to_paused_finished_or_an_open_block() {
        let t0 = Instant::now();
        let mut p = nav_player();
        p.peek();
        p.unpeek(t0);
        assert_eq!(p.state(), State::Paused);

        let mut p = player_with(
            vec![code(&["x"]), word("bbbb")],
            with_code_policy(Policy::Timed),
        );
        p.play(t0);
        let t1 = run_until(&mut p, t0, State::InBlock, 3);
        p.peek();
        p.unpeek(t1);
        assert_eq!(p.state(), State::InBlock);
        assert_eq!(p.next_deadline(), None, "timed countdown stays stopped");

        p.unpeek(t1);
        assert_eq!(
            p.state(),
            State::InBlock,
            "unpeek without peek does nothing"
        );
    }

    #[test]
    fn peek_view_is_the_current_paragraph() {
        let t0 = Instant::now();
        let mut p = nav_player();
        p.seek(Seek::Paragraph, true, t0); // "One"
        p.seek(Seek::Sentence, true, t0); // "Three"
        p.peek();
        let View::Peek { units, current } = p.view() else {
            panic!("expected peek view");
        };
        let words: Vec<&str> = units
            .iter()
            .filter_map(|u| match u {
                Unit::Word(w) => Some(w.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(words, ["One", "two.", "Three", "four."]);
        assert!(matches!(&units[current], Unit::Word(w) if w.text == "Three"));
    }

    #[test]
    fn time_left_follows_position_and_speed() {
        let t0 = Instant::now();
        // Four 4-letter words: 1.0 base interval each.
        let mut p = player(vec![
            word("aaaa"),
            word("bbbb"),
            code(&["x"]),
            word("cccc"),
            word("dddd"),
        ]);
        assert_eq!(
            p.time_left(),
            ms(800),
            "4 × 200 ms; the block counts as zero"
        );
        p.jump_to(3, t0);
        assert_eq!(p.time_left(), ms(400));
        p.set_wpm(600);
        assert_eq!(p.time_left(), ms(200));
        assert_eq!(player(vec![]).time_left(), Duration::ZERO);
    }

    #[test]
    fn section_path_tracks_sections() {
        let units = crate::parse::markdown::units(
            "# Book\n\nA\n\n## Ch 1\n\nB\n\n### Sec\n\nC\n\n## Ch 2\n\nD",
            &crate::normalize::NormalizeOptions::default(),
        );
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        let mut p = Player::new(doc, Timing::default(), BlockSettings::default(), 300);
        let t0 = Instant::now();
        let at = |p: &mut Player, word: &str| {
            let i = p
                .document()
                .units
                .iter()
                .position(|u| matches!(u, Unit::Word(w) if w.text == word))
                .unwrap();
            p.jump_to(i, t0);
            p.section_path().join(" › ")
        };
        assert_eq!(at(&mut p, "A"), "Book");
        assert_eq!(at(&mut p, "B"), "Book › Ch 1");
        assert_eq!(at(&mut p, "C"), "Book › Ch 1 › Sec");
        assert_eq!(at(&mut p, "D"), "Book › Ch 2", "Sec is dropped");
        assert!(player(vec![word("aaaa")]).section_path().is_empty());
    }

    #[test]
    fn hold_and_release() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb")]);
        p.play(t0);
        p.hold();
        assert_eq!(p.state(), State::Paused);
        p.release(t0);
        assert_eq!(p.state(), State::Playing, "resumed: the hold paused it");

        p.pause();
        p.hold();
        p.release(t0);
        assert_eq!(p.state(), State::Paused, "was already paused: stays paused");

        let mut p = player_with(
            vec![code(&["x"]), word("bbbb")],
            with_code_policy(Policy::Timed),
        );
        p.play(t0);
        run_until(&mut p, t0, State::InBlock, 3);
        p.hold();
        assert_eq!((p.state(), p.next_deadline()), (State::InBlock, None));
        p.release(t0);
        assert_eq!(p.state(), State::InBlock);
    }

    #[test]
    fn progress_reaches_100_percent_at_the_end() {
        let t0 = Instant::now();
        // Trailing hidden breaks too: the last shown unit is not the last unit.
        let mut p = player(vec![word("aaaa"), word("bbbb"), word("cccc"), para()]);
        p.play(t0);
        run_until(&mut p, t0, State::Finished, 10);
        assert_eq!(p.state(), State::Finished);
        assert_eq!(p.percent(), 100);
        // Seeking back from the end shows real progress again.
        p.seek(Seek::Word, false, t0);
        assert!(p.percent() < 100);
    }

    #[test]
    fn chapter_time_left_runs_to_the_next_chapter() {
        let t0 = Instant::now();
        // Chapter A: heading + 2 words; chapter B: heading + 1 word.
        let units = vec![
            Unit::Heading {
                level: 1,
                text: "A".into(),
            },
            word("aaaa"),
            word("bbbb"),
            Unit::Heading {
                level: 1,
                text: "B".into(),
            },
            word("cccc"),
        ];
        let mut p = player(units);
        // From the first word of A: 2 words × 200 ms.
        p.jump_to(1, t0);
        assert_eq!(p.chapter_time_left(), Some(ms(400)));
        // In B: heading excluded once past it; one word left.
        p.jump_to(4, t0);
        assert_eq!(p.chapter_time_left(), Some(ms(200)));
        // No chapters at all.
        assert_eq!(player(vec![word("aaaa")]).chapter_time_left(), None);
    }

    /// "# Pre" one word, "# One" one word, "## Sub" one word, "# Two" one word.
    fn chaptered() -> Player {
        let units = crate::parse::markdown::units(
            "# Pre\n\naaaa\n\n# One\n\nbbbb\n\n## Sub\n\ncccc\n\n# Two\n\ndddd",
            &crate::normalize::NormalizeOptions::default(),
        );
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        Player::new(doc, Timing::default(), BlockSettings::default(), 300)
    }

    /// Plays until the state is `state`, returning the time.
    fn play_until(p: &mut Player, now: Instant, state: State) -> Instant {
        run_until(p, now, state, 50)
    }

    #[test]
    fn playback_stops_on_a_card_at_each_new_chapter() {
        let t0 = Instant::now();
        let mut p = chaptered();
        p.play(t0);
        assert!(!p.on_chapter_card(), "no card for where reading starts");
        let t1 = play_until(&mut p, t0, State::Paused);
        assert!(p.on_chapter_card());
        assert_eq!(
            p.view(),
            View::ChapterCard {
                number: 2,
                total: 3,
                title: "One"
            }
        );
        assert_eq!(p.next_deadline(), None);
        assert!(matches!(p.current(), Some(Unit::Heading { text, .. }) if text == "One"));

        // Space continues into the chapter's heading.
        p.toggle(t1);
        assert!(!p.on_chapter_card());
        assert_eq!(p.state(), State::Playing);
        assert!(matches!(p.view(), View::Unit(Unit::Heading { .. })));

        // A sub-section is not a chapter: no card until "Two".
        let t2 = play_until(&mut p, t1, State::Paused);
        assert!(p.on_chapter_card());
        assert!(matches!(
            p.view(),
            View::ChapterCard {
                number: 3,
                title: "Two",
                ..
            }
        ));
        p.toggle(t2);
        play_until(&mut p, t2, State::Finished);
    }

    #[test]
    fn seeking_never_shows_a_card() {
        let t0 = Instant::now();
        let mut p = chaptered();
        p.play(t0);
        p.seek(Seek::Heading, true, t0);
        assert!(!p.on_chapter_card());
        assert_eq!(p.state(), State::Playing);
        // A card in view is cleared by a seek.
        let mut p = chaptered();
        p.play(t0);
        play_until(&mut p, t0, State::Paused);
        p.seek(Seek::Word, true, t0);
        assert!(!p.on_chapter_card());
        assert!(matches!(p.view(), View::Unit(_)));
    }

    #[test]
    fn chapter_pause_can_be_turned_off() {
        let t0 = Instant::now();
        let mut p = chaptered();
        p.set_chapter_pause(false);
        p.play(t0);
        play_until(&mut p, t0, State::Paused);
        assert_eq!(p.state(), State::Finished, "played straight through");
    }

    #[test]
    fn leaving_a_card_through_a_block_clears_it() {
        // `e` on a card opens the skipped image; after it, a pause is an
        // ordinary pause, not the card again.
        let units = crate::parse::markdown::units(
            "# One\n\n![img](a.png)\n\nsome words here.\n\n# Two\n\nmore.",
            &crate::normalize::NormalizeOptions::default(),
        );
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        let mut p = Player::new(doc, Timing::default(), BlockSettings::default(), 300);
        let t0 = Instant::now();
        p.play(t0);
        let t1 = play_until(&mut p, t0, State::Paused);
        assert!(p.on_chapter_card());
        assert!(p.expand_skipped());
        assert!(!p.on_chapter_card());
        p.toggle(t1);
        assert_eq!(p.state(), State::Playing);
        p.toggle(t1);
        assert_eq!(p.state(), State::Paused);
        assert!(!p.on_chapter_card());
        assert!(matches!(p.view(), View::Unit(_)));
    }

    #[test]
    fn peek_from_a_card_returns_to_it() {
        let t0 = Instant::now();
        let mut p = chaptered();
        p.play(t0);
        play_until(&mut p, t0, State::Paused);
        p.peek();
        assert!(matches!(p.view(), View::Peek { .. }));
        p.unpeek(t0);
        assert!(p.on_chapter_card());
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
    fn new_wpm_applies_from_the_next_step() {
        let t0 = Instant::now();
        let mut p = player(vec![word("aaaa"), word("bbbb")]);
        p.play(t0);
        p.set_wpm(600);
        assert_eq!(p.next_deadline(), Some(t0 + ramped(0, 1.0)));
        p.tick(t0 + ramped(0, 1.0));
        // Base is now 100 ms; second step after resume runs at 0.6×.
        assert_eq!(
            p.next_deadline(),
            Some(t0 + ramped(0, 1.0) + ms(100).div_f64(0.6))
        );
    }
}
