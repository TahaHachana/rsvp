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

#[cfg(feature = "pdf")]
#[test]
fn sample_pdf_units() {
    let doc = load(
        &Input::File(fixture("sample.pdf")),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap();
    assert_eq!(doc.source.format, Format::Pdf);
    insta::assert_snapshot!(common::dump(&doc.units));
}

#[cfg(feature = "pdf")]
#[test]
fn pdf_without_text_says_ocr_is_unsupported() {
    let err = load(
        &Input::File(fixture("blank.pdf")),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(err, rsvp::model::ParseError::NoExtractableText));
    assert!(err.to_string().contains("OCR"), "{err}");
}

/// `(level, title, the text of the unit it starts at)` for each TOC entry.
#[cfg(feature = "pdf")]
fn toc_of(name: &str) -> Vec<(u8, String, String)> {
    use rsvp::model::Unit;
    let doc = load(
        &Input::File(fixture(name)),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap();
    doc.toc
        .iter()
        .map(|s| {
            let at = match &doc.units[s.unit] {
                Unit::Word(w) => w.text.clone(),
                Unit::Heading { text, .. } => format!("# {text}"),
                other => format!("{other:?}"),
            };
            (s.level, s.title.clone(), at)
        })
        .collect()
}

#[cfg(feature = "pdf")]
#[test]
fn book_pdf_toc_comes_from_its_bookmarks() {
    let toc = toc_of("book.pdf");
    let expect = |level, title: &str, at: &str| (level, title.to_owned(), at.to_owned());
    assert_eq!(
        toc,
        [
            expect(1, "Preface", "# Preface"),
            // The bookmark's own wording, not the printed heading's.
            expect(1, "Chapter 1: Getting Going", "# Chapter 1 Getting Going"),
            expect(2, "1.1 First Steps", "# 1.1 First Steps"),
            expect(1, "Chapter 2 Going Further", "# Chapter 2 Going Further"),
        ]
    );
}

#[cfg(feature = "pdf")]
#[test]
fn pdf_without_bookmarks_uses_its_headings() {
    let toc = toc_of("sample.pdf");
    let titles: Vec<(u8, &str)> = toc.iter().map(|(l, t, _)| (*l, t.as_str())).collect();
    assert_eq!(titles, [(1, "Getting Started"), (2, "Timing")]);
}

/// Paragraphs hidden by `/ActualText` come back: one whose structure
/// elements have an empty ActualText (all but a link in it), and one in a
/// span whose ActualText is a short label. A correct ActualText (small caps
/// spelled out) is kept.
#[cfg(feature = "pdf")]
#[test]
fn pdf_text_hidden_by_bad_actualtext_is_recovered() {
    use rsvp::model::Unit;
    let doc = load(
        &Input::File(fixture("actualtext.pdf")),
        None,
        &NormalizeOptions::default(),
    )
    .unwrap();
    let text: Vec<String> = doc
        .units
        .iter()
        .filter_map(|u| match u {
            Unit::Word(w) => Some(w.text.clone()),
            Unit::Heading { text, .. } => Some(format!("# {text}")),
            Unit::Break(_) => Some("|".to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(
        text.join(" "),
        "# Fun Types | This paragraph is tagged so that only the link Figure 1-9 would \
         survive without the fix. | \
         First we are going to need strings, as shown in Figure 1-10, and then a way to \
         print them on the screen so that we can see what our program is doing at each step. | \
         The word Haskell keeps its spelling, and this last paragraph is here too."
    );
}
