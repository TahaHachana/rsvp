//! Helpers shared by integration tests.

use std::fmt::Write;

use rsvp::model::{Block, InlineStyle, Pause, Unit};

/// Renders units one per line for readable snapshots:
/// `word "text" orp=N [pause] [styles]`, `break Kind`, `heading N "text"`,
/// and code blocks with each line prefixed by `|`.
pub fn dump(units: &[Unit]) -> String {
    let mut out = String::new();
    for unit in units {
        match unit {
            Unit::Word(w) => {
                write!(out, "word {:?} orp={}", w.text, w.orp).unwrap();
                if w.pause != Pause::None {
                    write!(out, " {:?}", w.pause).unwrap();
                }
                let InlineStyle {
                    bold,
                    italic,
                    code,
                    link,
                } = w.style;
                for (on, name) in [
                    (bold, "bold"),
                    (italic, "italic"),
                    (code, "code"),
                    (link, "link"),
                ] {
                    if on {
                        write!(out, " +{name}").unwrap();
                    }
                }
                out.push('\n');
            }
            Unit::Heading { level, text } => writeln!(out, "heading {level} {text:?}").unwrap(),
            Unit::Break(kind) => writeln!(out, "break {kind:?}").unwrap(),
            Unit::Block(Block::Code { lang, lines }) => {
                writeln!(out, "code lang={lang:?}").unwrap();
                for line in lines {
                    writeln!(out, "  |{line}").unwrap();
                }
            }
            Unit::Block(other) => writeln!(out, "block {other:?}").unwrap(),
        }
    }
    out
}
