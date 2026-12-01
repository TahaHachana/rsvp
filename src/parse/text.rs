//! Plain-text parser (spec › Input parsers).
//!
//! A blank line separates paragraphs. A run of two or more lines indented by
//! 4+ columns (a tab counts as indentation to the next multiple of 4) becomes
//! a `Block::Code`. Blank lines inside such a run belong to the block.

use crate::model::{Block, BreakKind, InlineStyle, Unit};
use crate::normalize::{self, NormalizeOptions};

const CODE_INDENT: usize = 4;
const MIN_CODE_LINES: usize = 2;
const TAB_WIDTH: usize = 4;

/// Turns plain text into units. Never fails: any string is valid text.
pub fn units(text: &str, opts: &NormalizeOptions) -> Vec<Unit> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut paragraph = String::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if is_blank(line) {
            flush(&mut paragraph, &mut out, opts);
            i += 1;
            continue;
        }
        if is_indented(line) {
            let end = code_run_end(&lines, i);
            let code_lines = lines[i..end].iter().filter(|l| !is_blank(l)).count();
            if code_lines >= MIN_CODE_LINES {
                flush(&mut paragraph, &mut out, opts);
                separate(&mut out);
                out.push(Unit::Block(code_block(&lines[i..end])));
                i = end;
                continue;
            }
        }
        paragraph.push_str(line);
        paragraph.push('\n');
        i += 1;
    }
    flush(&mut paragraph, &mut out, opts);
    out
}

/// Emits the buffered paragraph as words.
fn flush(paragraph: &mut String, out: &mut Vec<Unit>, opts: &NormalizeOptions) {
    let words = normalize::words(paragraph, InlineStyle::default(), opts);
    paragraph.clear();
    if words.is_empty() {
        return;
    }
    separate(out);
    out.extend(words.into_iter().map(Unit::Word));
}

/// Adds a paragraph break before new content, unless it would lead the
/// document or follow another break.
fn separate(out: &mut Vec<Unit>) {
    if !matches!(out.last(), None | Some(Unit::Break(_))) {
        out.push(Unit::Break(BreakKind::Paragraph));
    }
}

/// End (exclusive) of the indented run starting at `start`. Blank lines are
/// included only when more indented lines follow them.
fn code_run_end(lines: &[&str], start: usize) -> usize {
    let mut last_indented = start;
    for (j, line) in lines.iter().enumerate().skip(start) {
        if is_indented(line) {
            last_indented = j;
        } else if !is_blank(line) {
            break;
        }
    }
    last_indented + 1
}

fn code_block(lines: &[&str]) -> Block {
    let expanded: Vec<String> = lines
        .iter()
        .map(|l| expand_tabs(l).trim_end().to_owned())
        .collect();
    let dedent = expanded
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| indent(l))
        .min()
        .unwrap_or(0);
    let lines = expanded
        .into_iter()
        .map(|l| {
            if l.is_empty() {
                l
            } else {
                // Leading whitespace is ASCII spaces after tab expansion, so
                // slicing at `dedent` bytes is on a char boundary.
                l[dedent..].to_owned()
            }
        })
        .collect();
    Block::Code { lang: None, lines }
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn is_indented(line: &str) -> bool {
    !is_blank(line) && indent(line) >= CODE_INDENT
}

/// Width of the leading spaces and tabs, in columns.
fn indent(line: &str) -> usize {
    let mut col = 0;
    for c in line.chars() {
        match c {
            ' ' => col += 1,
            '\t' => col = next_tab_stop(col),
            _ => break,
        }
    }
    col
}

fn next_tab_stop(col: usize) -> usize {
    (col / TAB_WIDTH + 1) * TAB_WIDTH
}

fn expand_tabs(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut col = 0;
    for c in line.chars() {
        if c == '\t' {
            let stop = next_tab_stop(col);
            out.extend(std::iter::repeat_n(' ', stop - col));
            col = stop;
        } else {
            out.push(c);
            col += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Vec<Unit> {
        units(text, &NormalizeOptions::default())
    }

    /// Compact view: words as their text, breaks as `¶`, code as `code[..]`.
    fn shape(units: &[Unit]) -> Vec<String> {
        units
            .iter()
            .map(|u| match u {
                Unit::Word(w) => w.text.clone(),
                Unit::Break(BreakKind::Paragraph) => "¶".to_owned(),
                Unit::Block(Block::Code { lines, .. }) => format!("code{lines:?}"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn empty_and_blank_input() {
        assert!(parse("").is_empty());
        assert!(parse("\n \n\t\n").is_empty());
    }

    #[test]
    fn blank_lines_separate_paragraphs() {
        assert_eq!(
            shape(&parse("One two\nthree.\n\n\n  Four.\n")),
            ["One", "two", "three.", "¶", "Four."]
        );
    }

    #[test]
    fn crlf_line_endings() {
        assert_eq!(shape(&parse("a\r\n\r\nb\r\n")), ["a", "¶", "b"]);
    }

    #[test]
    fn indented_run_becomes_code() {
        let text = "Example:\n\n    fn main() {\n        run();\n    }\n\nDone.";
        assert_eq!(
            shape(&parse(text)),
            [
                "Example:",
                "¶",
                r#"code["fn main() {", "    run();", "}"]"#,
                "¶",
                "Done."
            ]
        );
    }

    #[test]
    fn code_directly_after_prose_still_breaks_the_paragraph() {
        assert_eq!(
            shape(&parse("Run:\n    a\n    b\nthen stop.")),
            ["Run:", "¶", r#"code["a", "b"]"#, "¶", "then", "stop."]
        );
    }

    #[test]
    fn single_indented_line_is_prose() {
        assert_eq!(
            shape(&parse("    Indented opening line\nof a paragraph.")),
            ["Indented", "opening", "line", "of", "a", "paragraph."]
        );
    }

    #[test]
    fn blank_lines_inside_code_are_kept_and_trailing_ones_dropped() {
        assert_eq!(
            shape(&parse("    a\n\n    b\n\n\nText")),
            [r#"code["a", "", "b"]"#, "¶", "Text"]
        );
    }

    #[test]
    fn tabs_indent_and_expand() {
        assert_eq!(
            shape(&parse("\tif x:\n\t\treturn 1\n")),
            [r#"code["if x:", "    return 1"]"#]
        );
        // Two spaces then a tab reaches column 4.
        assert_eq!(shape(&parse("  \ta\n  \tb")), [r#"code["a", "b"]"#]);
    }

    #[test]
    fn three_spaces_is_not_code() {
        assert_eq!(shape(&parse("   a\n   b")), ["a", "b"]);
    }

    #[test]
    fn dedent_keeps_relative_indentation_and_unicode() {
        assert_eq!(
            shape(&parse("      x = \"é\"\n    y\n")),
            [r#"code["  x = \"é\"", "y"]"#]
        );
    }

    #[test]
    fn dash_only_paragraph_adds_nothing() {
        assert_eq!(shape(&parse("a\n\n—\n\nb")), ["a", "¶", "b"]);
    }
}
