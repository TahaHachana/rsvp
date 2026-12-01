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
