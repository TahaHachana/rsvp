mod common;

use std::path::PathBuf;

use rsvp::model::Format;
use rsvp::normalize::NormalizeOptions;
use rsvp::parse::{load, Input};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn sample_txt_units() {
    let doc = load(
        &Input::File(fixture("sample.txt")),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap();
    assert_eq!(doc.source.format, Format::Text);
    insta::assert_snapshot!(common::dump(&doc.units));
}

#[test]
fn sample_md_units() {
    let doc = load(
        &Input::File(fixture("sample.md")),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap();
    assert_eq!(doc.source.format, Format::Markdown);
    insta::assert_snapshot!(common::dump(&doc.units));
}

#[test]
fn sample_md_index() {
    use rsvp::model::{BreakKind, Unit};
    use std::fmt::Write;

    let doc = load(
        &Input::File(fixture("sample.md")),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap();
    let describe = |i: usize| match &doc.units[i] {
        Unit::Word(w) => w.text.clone(),
        Unit::Heading { text, .. } => format!("# {text}"),
        Unit::Block(b) => format!("[{:?}]", b.kind()),
        Unit::Break(BreakKind::ListItem) => "•".to_owned(),
        other => format!("{other:?}"),
    };
    let mut out = String::new();
    for (name, starts) in [("paragraph", &doc.paragraphs), ("sentence", &doc.sentences)] {
        for &i in starts.iter() {
            writeln!(out, "{name} {i:>3}: {}", describe(i)).unwrap();
        }
    }
    for (i, level, text) in &doc.headings {
        writeln!(out, "heading {i:>3}: h{level} {text}").unwrap();
    }
    insta::assert_snapshot!(out);
}
