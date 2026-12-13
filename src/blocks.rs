//! Block policies and block timing (spec › Block handling).
//!
//! Blocks are never played word by word. Each block type has a [`Policy`]
//! that decides how it is shown.

use std::time::Duration;

use serde::Deserialize;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::model::{Block, BlockKind};

/// How long the `skip` placeholder stays on screen.
pub const SKIP_PLACEHOLDER: Duration = Duration::from_millis(600);

/// Gap between table columns.
const COLUMN_GAP: &str = "  ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    /// Stop and show the block in a panel until Space.
    Pause,
    /// Show the panel, then move on by itself after a computed time.
    Timed,
    /// Play the block one line at a time.
    Lines,
    /// Show a short placeholder and move on.
    Skip,
}

impl Policy {
    /// The next policy in `b`-key order.
    pub fn next(self) -> Self {
        match self {
            Policy::Pause => Policy::Timed,
            Policy::Timed => Policy::Lines,
            Policy::Lines => Policy::Skip,
            Policy::Skip => Policy::Pause,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Policy::Pause => "pause",
            Policy::Timed => "timed",
            Policy::Lines => "lines",
            Policy::Skip => "skip",
        }
    }
}

/// Time for a `timed` block: `base_ms + per_line_ms × lines + per_token_ms × tokens`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TimedSettings {
    pub base_ms: u64,
    pub per_line_ms: u64,
    pub per_token_ms: u64,
}

impl Default for TimedSettings {
    fn default() -> Self {
        Self {
            base_ms: 1500,
            per_line_ms: 400,
            per_token_ms: 40,
        }
    }
}

/// Block settings: a policy per block type, `timed` settings, and whether
/// a cue precedes `pause` and `timed` blocks.
///
/// Read from the `[blocks]` config table; `cue` is the top-level
/// `block_cue` key.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BlockSettings {
    pub code: Policy,
    pub table: Policy,
    pub math: Policy,
    pub image: Policy,
    pub timed: TimedSettings,
    /// Show `▸ code` for one word interval before a `pause` or `timed` block.
    #[serde(skip)]
    pub cue: bool,
}

impl Default for BlockSettings {
    fn default() -> Self {
        Self {
            code: Policy::Pause,
            table: Policy::Pause,
            math: Policy::Pause,
            image: Policy::Skip,
            timed: TimedSettings::default(),
            cue: true,
        }
    }
}

impl BlockSettings {
    pub fn policy(&self, kind: BlockKind) -> Policy {
        match kind {
            BlockKind::Code => self.code,
            BlockKind::Table => self.table,
            BlockKind::Math => self.math,
            BlockKind::Image => self.image,
        }
    }

    pub fn set_policy(&mut self, kind: BlockKind, policy: Policy) {
        match kind {
            BlockKind::Code => self.code = policy,
            BlockKind::Table => self.table = policy,
            BlockKind::Math => self.math = policy,
            BlockKind::Image => self.image = policy,
        }
    }

    /// How long a `timed` block stays open.
    pub fn timed_duration(&self, block: &Block) -> Duration {
        let lines = lines(block);
        let tokens: usize = lines.iter().map(|l| tokens(l)).sum();
        let t = &self.timed;
        Duration::from_millis(
            t.base_ms
                .saturating_add(t.per_line_ms.saturating_mul(lines.len() as u64))
                .saturating_add(t.per_token_ms.saturating_mul(tokens as u64)),
        )
    }
}

pub fn kind_name(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Code => "code",
        BlockKind::Table => "table",
        BlockKind::Math => "math",
        BlockKind::Image => "image",
    }
}

/// Whitespace-separated tokens in a line.
pub fn tokens(line: &str) -> usize {
    line.split_whitespace().count()
}

/// Display time of one line in `lines` mode, in units of the base word
/// interval: one per token, and half an interval for a blank line.
pub fn line_factor(line: &str) -> f64 {
    match tokens(line) {
        0 => 0.5,
        n => n as f64,
    }
}

/// A block as text lines, as shown in `lines` mode and the panel. Tables
/// are laid out in aligned columns with a rule under the header.
pub fn lines(block: &Block) -> Vec<String> {
    match block {
        Block::Code { lines, .. } => lines.iter().map(|l| expand_tabs(l)).collect(),
        Block::Table { header, rows } => table_lines(header, rows),
        Block::Math { tex, .. } => tex.lines().map(str::to_owned).collect(),
        Block::Image { alt, .. } if alt.is_empty() => vec!["image".to_owned()],
        Block::Image { alt, .. } => vec![alt.clone()],
    }
}

/// Tab stops in code, as a terminal would draw them: the panel and the
/// `lines` mode must agree, and a raw tab is dropped when drawn.
const TAB_WIDTH: usize = 4;

fn expand_tabs(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut col = 0;
    for g in line.graphemes(true) {
        if g == "\t" {
            let n = TAB_WIDTH - col % TAB_WIDTH;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push_str(g);
            col += g.width();
        }
    }
    out
}

fn table_lines(header: &[String], rows: &[Vec<String>]) -> Vec<String> {
    let columns = rows
        .iter()
        .map(Vec::len)
        .chain(std::iter::once(header.len()))
        .max()
        .unwrap_or(0);
    let mut widths = vec![0; columns];
    for row in std::iter::once(header).chain(rows.iter().map(Vec::as_slice)) {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(cell.width());
        }
    }
    let format_row = |row: &[String]| {
        let cells: Vec<String> = (0..columns)
            .map(|i| {
                let cell = row.get(i).map_or("", String::as_str);
                format!("{cell}{}", " ".repeat(widths[i] - cell.width()))
            })
            .collect();
        cells.join(COLUMN_GAP).trim_end().to_owned()
    };
    let mut out = Vec::with_capacity(rows.len() + 2);
    if !header.is_empty() {
        out.push(format_row(header));
        let total = widths.iter().sum::<usize>() + COLUMN_GAP.len() * columns.saturating_sub(1);
        out.push("─".repeat(total));
    }
    out.extend(rows.iter().map(|r| format_row(r)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(lines: &[&str]) -> Block {
        Block::Code {
            lang: None,
            lines: lines.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn code_lines_expand_tabs() {
        assert_eq!(expand_tabs("\tx"), "    x");
        assert_eq!(expand_tabs("ab\tc"), "ab  c");
        // Both the panel and `lines` mode draw these, so indentation shows.
        assert_eq!(
            lines(&code(&["func f() {", "\treturn 1", "}"])),
            ["func f() {", "    return 1", "}"]
        );
    }

    #[test]
    fn defaults_follow_the_spec() {
        let s = BlockSettings::default();
        assert_eq!(s.policy(BlockKind::Code), Policy::Pause);
        assert_eq!(s.policy(BlockKind::Table), Policy::Pause);
        assert_eq!(s.policy(BlockKind::Math), Policy::Pause);
        assert_eq!(s.policy(BlockKind::Image), Policy::Skip);
        assert!(s.cue);
    }

    #[test]
    fn policy_cycles_through_all_four() {
        let mut p = Policy::Pause;
        let mut seen = vec![];
        for _ in 0..4 {
            seen.push(p.name());
            p = p.next();
        }
        assert_eq!(seen, ["pause", "timed", "lines", "skip"]);
        assert_eq!(p, Policy::Pause);
    }

    #[test]
    fn set_policy_per_kind() {
        let mut s = BlockSettings::default();
        s.set_policy(BlockKind::Table, Policy::Lines);
        assert_eq!(s.policy(BlockKind::Table), Policy::Lines);
        assert_eq!(s.policy(BlockKind::Code), Policy::Pause);
    }

    #[test]
    fn timed_duration_formula() {
        // 3 lines, 5 tokens: 1500 + 3 × 400 + 5 × 40.
        let block = code(&["fn main() {", "    go();", "}"]);
        assert_eq!(
            BlockSettings::default().timed_duration(&block),
            Duration::from_millis(1500 + 1200 + 200)
        );
    }

    #[test]
    fn line_factor_counts_tokens() {
        assert_eq!(line_factor("    let x = 1;"), 4.0);
        assert_eq!(line_factor(""), 0.5);
        assert_eq!(line_factor("   "), 0.5);
    }

    #[test]
    fn table_lines_are_aligned() {
        let block = Block::Table {
            header: vec!["Policy".into(), "Default for".into()],
            rows: vec![
                vec!["pause".into(), "code, tables".into()],
                vec!["skip".into(), "images".into()],
                vec!["日本".into()],
            ],
        };
        assert_eq!(
            lines(&block),
            [
                "Policy  Default for",
                "────────────────────",
                "pause   code, tables",
                "skip    images",
                "日本",
            ]
        );
    }

    #[test]
    fn headerless_and_empty_tables() {
        let block = Block::Table {
            header: vec![],
            rows: vec![vec!["a".into(), "b".into()]],
        };
        assert_eq!(lines(&block), ["a  b"]);
        let empty = Block::Table {
            header: vec![],
            rows: vec![],
        };
        assert!(lines(&empty).is_empty());
    }

    #[test]
    fn math_and_image_lines() {
        let math = Block::Math {
            tex: "a\nb".into(),
            display: true,
        };
        assert_eq!(lines(&math), ["a", "b"]);
        let image = |alt: &str| Block::Image {
            alt: alt.into(),
            src: None,
        };
        assert_eq!(lines(&image("diagram")), ["diagram"]);
        assert_eq!(lines(&image("")), ["image"]);
    }
}
