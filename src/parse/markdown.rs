//! Markdown parser (pulldown-cmark), spec › Input parsers.
//!
//! Maps parser events straight to units:
//!
//! - Paragraphs become words, separated by `Break(Paragraph)`. A paragraph is
//!   tokenized as a whole, so punctuation after styled text stays on its word.
//! - Headings become `Heading`, thematic breaks `Break(Section)`, list items a
//!   `Break(ListItem)` cue, and block quotes `QuoteStart`/`QuoteEnd` markers.
//! - Fenced and indented code, tables, display math and images become blocks.
//!   Images are inline in Markdown, so one splits its paragraph.
//! - Inline code and inline math stay words in the code style; links keep
//!   only their anchor text.
//! - Front matter and raw HTML are dropped.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::model::{Block, BreakKind, InlineStyle, Unit};
use crate::normalize::{self, NormalizeOptions};

/// Turns Markdown into units. Never fails: any string is valid Markdown.
pub fn units(text: &str, opts: &NormalizeOptions) -> Vec<Unit> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_MATH
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS;
    let mut b = Builder::new(opts);
    for event in Parser::new_ext(text, options) {
        b.event(event);
    }
    b.flush();
    b.units
}

/// A table being collected.
#[derive(Default)]
struct TableState {
    header: Vec<String>,
    rows: Vec<Vec<String>>,
    row: Vec<String>,
    cell: String,
    in_head: bool,
}

struct Builder<'o> {
    opts: &'o NormalizeOptions,
    units: Vec<Unit>,
    /// Prose of the current paragraph, and `(offset, style)` wherever the
    /// style changes, in offset order.
    para: String,
    spans: Vec<(usize, InlineStyle)>,
    bold: u32,
    italic: u32,
    link: u32,
    heading: Option<(u8, String)>,
    code: Option<(Option<String>, String)>,
    table: Option<TableState>,
    image: Option<(String, Option<String>)>,
    /// Blocks met inside a heading, added after it.
    after_heading: Vec<Block>,
    metadata: bool,
    html: bool,
    /// Depth of nested lists.
    lists: u32,
}

impl<'o> Builder<'o> {
    fn new(opts: &'o NormalizeOptions) -> Self {
        Self {
            opts,
            units: Vec::new(),
            para: String::new(),
            spans: Vec::new(),
            bold: 0,
            italic: 0,
            link: 0,
            heading: None,
            code: None,
            table: None,
            image: None,
            after_heading: Vec::new(),
            metadata: false,
            html: false,
            lists: 0,
        }
    }

    fn style(&self) -> InlineStyle {
        InlineStyle {
            bold: self.bold > 0,
            italic: self.italic > 0,
            code: false,
            link: self.link > 0,
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => self.text(&t, self.style()),
            Event::Code(t) | Event::InlineMath(t) => {
                let style = InlineStyle {
                    code: true,
                    ..self.style()
                };
                self.text(&t, style);
            }
            Event::DisplayMath(tex) => self.inline_block(Block::Math {
                tex: tex.trim().to_owned(),
                display: true,
            }),
            Event::SoftBreak | Event::HardBreak => self.text(" ", self.style()),
            Event::Rule => self.section(),
            Event::TaskListMarker(done) => {
                self.text(if done { "[x] " } else { "[ ] " }, self.style())
            }
            Event::Html(_) | Event::InlineHtml(_) | Event::FootnoteReference(_) => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => self.flush(),
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = Some((heading_level(level), String::new()));
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.separate();
                self.units.push(Unit::Break(BreakKind::QuoteStart));
            }
            Tag::CodeBlock(kind) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().map(str::to_owned)
                    }
                    CodeBlockKind::Indented => None,
                };
                self.code = Some((lang, String::new()));
            }
            Tag::Item => {
                self.flush();
                self.units.push(Unit::Break(BreakKind::ListItem));
            }
            Tag::Table(_) => {
                self.flush();
                self.table = Some(TableState::default());
            }
            Tag::TableHead => {
                if let Some(t) = &mut self.table {
                    t.in_head = true;
                }
            }
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Link { .. } => self.link += 1,
            Tag::Image { dest_url, .. } => {
                let src = (!dest_url.is_empty()).then(|| dest_url.to_string());
                self.image = Some((String::new(), src));
            }
            Tag::MetadataBlock(_) => self.metadata = true,
            Tag::HtmlBlock => self.html = true,
            Tag::List(_) => {
                self.flush();
                // A list starts a new paragraph, but a nested list does not:
                // items already pause at their `•` cue.
                if self.lists == 0 {
                    self.separate();
                }
                self.lists += 1;
            }
            Tag::TableRow
            | Tag::TableCell
            | Tag::Strikethrough
            | Tag::Superscript
            | Tag::Subscript
            | Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Item => self.flush(),
            TagEnd::Heading(_) => {
                if let Some((level, text)) = self.heading.take() {
                    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !text.is_empty() {
                        self.separate();
                        self.units.push(Unit::Heading { level, text });
                    }
                }
                for block in std::mem::take(&mut self.after_heading) {
                    self.block(block);
                }
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.units.push(Unit::Break(BreakKind::QuoteEnd));
            }
            TagEnd::CodeBlock => {
                if let Some((lang, text)) = self.code.take() {
                    let lines = text.lines().map(str::to_owned).collect();
                    self.block(Block::Code { lang, lines });
                }
            }
            TagEnd::TableCell => {
                if let Some(t) = &mut self.table {
                    let cell = std::mem::take(&mut t.cell).trim().to_owned();
                    t.row.push(cell);
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = &mut self.table {
                    t.header = std::mem::take(&mut t.row);
                    t.in_head = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(t) = &mut self.table {
                    let row = std::mem::take(&mut t.row);
                    t.rows.push(row);
                }
            }
            TagEnd::Table => {
                if let Some(t) = self.table.take() {
                    self.block(Block::Table {
                        header: t.header,
                        rows: t.rows,
                    });
                }
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Link => self.link = self.link.saturating_sub(1),
            TagEnd::Image => {
                if let Some((alt, src)) = self.image.take() {
                    let alt = alt.trim().to_owned();
                    self.inline_block(Block::Image { alt, src });
                }
            }
            TagEnd::MetadataBlock(_) => self.metadata = false,
            TagEnd::HtmlBlock => self.html = false,
            TagEnd::List(_) => {
                self.flush();
                self.lists = self.lists.saturating_sub(1);
            }
            TagEnd::Strikethrough
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::FootnoteDefinition
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition => {}
        }
    }

    /// Routes text to whatever is being collected.
    fn text(&mut self, text: &str, style: InlineStyle) {
        if self.metadata || self.html {
            return;
        }
        if let Some((_, code)) = &mut self.code {
            code.push_str(text);
        } else if let Some((alt, _)) = &mut self.image {
            alt.push_str(text);
        } else if let Some(t) = &mut self.table {
            t.cell.push_str(text);
        } else if let Some((_, heading)) = &mut self.heading {
            heading.push_str(text);
        } else {
            if self.spans.last().is_none_or(|&(_, s)| s != style) {
                self.spans.push((self.para.len(), style));
            }
            self.para.push_str(text);
        }
    }

    /// Emits the buffered paragraph as words.
    fn flush(&mut self) {
        if self.para.is_empty() {
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        let style_at = |offset: usize| {
            let i = spans.partition_point(|&(start, _)| start <= offset);
            spans[i.saturating_sub(1)].1
        };
        let words = normalize::words_with(&self.para, style_at, self.opts);
        self.para.clear();
        if words.is_empty() {
            return;
        }
        self.separate();
        self.units.extend(words.into_iter().map(Unit::Word));
    }

    /// A block found inline: an image or display math. In a table cell it
    /// keeps only its text, as cells do; in a heading it follows the
    /// heading, so it neither lands in the chapter before nor splits it.
    fn inline_block(&mut self, block: Block) {
        if let Some(t) = &mut self.table {
            let text = match &block {
                Block::Image { alt, .. } => alt.as_str(),
                Block::Math { tex, .. } => tex.as_str(),
                _ => "",
            };
            t.cell.push_str(text);
        } else if self.heading.is_some() {
            self.after_heading.push(block);
        } else {
            self.block(block);
        }
    }

    /// Ends the current paragraph and adds a block in its own paragraph.
    fn block(&mut self, block: Block) {
        self.flush();
        self.separate();
        self.units.push(Unit::Block(block));
    }

    /// Adds a paragraph break before new content, unless there is no content
    /// yet or the last content already ends with a break. Quote markers are
    /// looked past, so a paragraph after a quote still gets its break.
    fn separate(&mut self) {
        if self.after_content() {
            self.units.push(Unit::Break(BreakKind::Paragraph));
        }
    }

    /// A thematic break: a section break, replacing a paragraph break that
    /// would sit just before it.
    fn section(&mut self) {
        self.flush();
        if matches!(self.units.last(), Some(Unit::Break(BreakKind::Paragraph))) {
            self.units.pop();
        }
        if self.after_content() {
            self.units.push(Unit::Break(BreakKind::Section));
        }
    }

    /// Whether the last unit, looking past quote markers, is content rather
    /// than a break (or nothing at all).
    fn after_content(&self) -> bool {
        self.units
            .iter()
            .rev()
            .find(|u| !matches!(u, Unit::Break(BreakKind::QuoteStart | BreakKind::QuoteEnd)))
            .is_some_and(|u| !matches!(u, Unit::Break(_)))
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Pause;

    fn parse(text: &str) -> Vec<Unit> {
        units(text, &NormalizeOptions::default())
    }

    /// Compact view: words as text with style marks (`*b`, `/i`, `_l`,
    /// `` `c ``), breaks as symbols, headings and blocks in short form.
    fn shape(units: &[Unit]) -> Vec<String> {
        units
            .iter()
            .map(|u| match u {
                Unit::Word(w) => {
                    let mut s = w.text.clone();
                    for (on, mark) in [
                        (w.style.bold, "*b"),
                        (w.style.italic, "/i"),
                        (w.style.link, "_l"),
                        (w.style.code, "`c"),
                    ] {
                        if on {
                            s.push_str(mark);
                        }
                    }
                    s
                }
                Unit::Heading { level, text } => format!("h{level}:{text}"),
                Unit::Break(BreakKind::Paragraph) => "¶".to_owned(),
                Unit::Break(BreakKind::Section) => "§".to_owned(),
                Unit::Break(BreakKind::ListItem) => "•".to_owned(),
                Unit::Break(BreakKind::QuoteStart) => "<q".to_owned(),
                Unit::Break(BreakKind::QuoteEnd) => "q>".to_owned(),
                Unit::Block(b) => format!("{b:?}"),
            })
            .collect()
    }

    fn word_at(units: &[Unit], i: usize) -> &crate::model::Word {
        match &units[i] {
            Unit::Word(w) => w,
            other => panic!("expected a word, got {other:?}"),
        }
    }

    #[test]
    fn empty_input() {
        assert!(parse("").is_empty());
        assert!(parse("\n\n   \n").is_empty());
    }

    #[test]
    fn paragraphs_and_soft_breaks() {
        assert_eq!(
            shape(&parse("One\ntwo.\n\nThree  \nfour.")),
            ["One", "two.", "¶", "Three", "four."]
        );
    }

    #[test]
    fn inline_styles_and_punctuation_after_them() {
        let u = parse("A **bold**, *it*. [link](https://x.org) and `code()`, ok");
        assert_eq!(
            shape(&u),
            ["A", "bold,*b", "it./i", "link_l", "and", "code(),`c", "ok"]
        );
        assert_eq!(word_at(&u, 1).pause, Pause::Comma, "comma after bold");
        assert_eq!(word_at(&u, 2).pause, Pause::Sentence);
        assert_eq!(word_at(&u, 5).pause, Pause::Comma, "comma after code");
    }

    #[test]
    fn inline_code_has_no_pause_of_its_own() {
        let u = parse("see `a.b.` here");
        assert_eq!(word_at(&u, 1).text, "a.b.");
        assert_eq!(word_at(&u, 1).pause, Pause::None);
    }

    #[test]
    fn inline_code_keeps_its_dashes() {
        let u = parse("try `a - b` or `--` or `x—y`, then stop");
        assert_eq!(
            shape(&u),
            ["try", "a`c", "-`c", "b`c", "or", "--`c", "or", "x—y,`c", "then", "stop"]
        );
        assert_eq!(
            word_at(&u, 1).pause,
            Pause::None,
            "no pause before the minus"
        );
    }

    #[test]
    fn nested_and_mixed_emphasis() {
        assert_eq!(
            shape(&parse("***both*** and **bold *both***")),
            ["both*b/i", "and", "bold*b", "both*b/i"]
        );
    }

    #[test]
    fn headings() {
        assert_eq!(
            shape(&parse(
                "# Title with `code`\n\nText.\n\n## Next *part*\nMore"
            )),
            [
                "h1:Title with code",
                "¶",
                "Text.",
                "¶",
                "h2:Next part",
                "¶",
                "More"
            ]
        );
        assert!(parse("#\n").is_empty(), "empty heading is dropped");
    }

    #[test]
    fn fenced_and_indented_code() {
        let u = parse(
            "Run:\n\n```rust title\nfn main() {\n    go();\n}\n```\n\n    plain\n    code\n\nDone",
        );
        assert_eq!(
            shape(&u),
            [
                "Run:",
                "¶",
                r#"Code { lang: Some("rust"), lines: ["fn main() {", "    go();", "}"] }"#,
                "¶",
                r#"Code { lang: None, lines: ["plain", "code"] }"#,
                "¶",
                "Done"
            ]
        );
        assert_eq!(
            shape(&parse("```\n```")),
            [r#"Code { lang: None, lines: [] }"#]
        );
    }

    #[test]
    fn lists() {
        assert_eq!(
            shape(&parse("Items:\n\n- one\n- two *a*\n  1. nested\n\nAfter")),
            ["Items:", "¶", "•", "one", "•", "two", "a/i", "•", "nested", "¶", "After"]
        );
        // Loose list: paragraphs inside items don't add breaks after the cue.
        assert_eq!(shape(&parse("- one\n\n- two\n")), ["•", "one", "•", "two"]);
    }

    #[test]
    fn quotes_are_marked_and_paragraphs_around_them_break() {
        assert_eq!(
            shape(&parse("Before\n\n> Quoted *line*.\n>\n> > Nested\n\nAfter")),
            [
                "Before", "¶", "<q", "Quoted", "line./i", "¶", "<q", "Nested", "q>", "q>", "¶",
                "After"
            ]
        );
    }

    #[test]
    fn tables() {
        let u = parse("| Name | `Size` |\n|:-----|-----:|\n| a | 1 |\n| **b** | 22 |\n\nAfter");
        assert_eq!(
            shape(&u),
            [
                r#"Table { header: ["Name", "Size"], rows: [["a", "1"], ["b", "22"]] }"#,
                "¶",
                "After"
            ]
        );
    }

    #[test]
    fn images_in_headings_and_tables_stay_in_place() {
        assert_eq!(
            shape(&parse("Before\n\n# Intro ![logo](l.png) text\n\nBody")),
            [
                "Before",
                "¶",
                "h1:Intro text",
                "¶",
                r#"Image { alt: "logo", src: Some("l.png") }"#,
                "¶",
                "Body"
            ]
        );
        assert_eq!(
            shape(&parse("| A | B |\n|---|---|\n| ![x](x.png) | 1 |")),
            [r#"Table { header: ["A", "B"], rows: [["x", "1"]] }"#]
        );
    }

    #[test]
    fn math() {
        assert_eq!(
            shape(&parse("Euler: $e^{i\\pi}$ is neat.\n\n$$\nx^2\n$$")),
            [
                "Euler:",
                "e^{i\\pi}`c",
                "is",
                "neat.",
                "¶",
                r#"Math { tex: "x^2", display: true }"#
            ]
        );
    }

    #[test]
    fn images_split_their_paragraph() {
        assert_eq!(
            shape(&parse("See ![a *diagram*](img.png) below.\n\n![](x.svg)")),
            [
                "See",
                "¶",
                r#"Image { alt: "a diagram", src: Some("img.png") }"#,
                "¶",
                "below.",
                "¶",
                r#"Image { alt: "", src: Some("x.svg") }"#
            ]
        );
    }

    #[test]
    fn rules_make_section_breaks() {
        assert_eq!(
            shape(&parse("One\n\n---\n\nTwo\n\n***\n\n---")),
            ["One", "§", "Two", "§"]
        );
        // After a quote, the rule still makes a section break.
        assert_eq!(
            shape(&parse("> Quoted\n\n---\n\nAfter")),
            ["<q", "Quoted", "q>", "§", "After"]
        );
        // A rule with nothing before it adds nothing.
        assert!(parse("---\n\nText")
            .iter()
            .all(|u| !matches!(u, Unit::Break(_))));
    }

    #[test]
    fn front_matter_and_html_are_dropped() {
        let md = "---\ntitle: Hello\ntags: [a]\n---\n\n<div>\nhidden\n</div>\n\nVisible <b>bold</b> <!-- note --> text";
        assert_eq!(shape(&parse(md)), ["Visible", "bold", "text"]);
        let toml = "+++\ntitle = \"x\"\n+++\nBody";
        assert_eq!(shape(&parse(toml)), ["Body"]);
    }

    #[test]
    fn task_list_markers_are_kept_as_text() {
        let u = parse("- [ ] todo\n- [x] done");
        assert_eq!(shape(&u)[0], "•");
        // ENABLE_TASKLISTS is off, so markers arrive as plain text.
        assert!(shape(&u).iter().any(|s| s.contains('[')));
    }

    #[test]
    fn malformed_input_does_not_panic() {
        for md in [
            "**unclosed",
            "```\nunterminated fence",
            "| a |\n|",
            "> > > deep\n> > back",
            "[link](",
            "![img",
            "$$ unbalanced",
            "- \n- \n-",
            "#####",
            "\u{0}\u{feff}text",
        ] {
            let _ = parse(md);
        }
    }
}
