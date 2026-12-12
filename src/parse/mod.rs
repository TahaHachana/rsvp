//! Input parsers. Each format turns into a `Document`.

pub mod markdown;
#[cfg(feature = "pdf")]
pub mod pdf;
pub mod text;

use std::borrow::Cow;
use std::io::Read;
use std::path::PathBuf;

use crate::model::{Document, Format, ParseError, SourceMeta};
use crate::normalize::{self, NormalizeOptions};

/// Where the document comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    File(PathBuf),
    Stdin,
}

/// Reads `input` and parses it.
///
/// The format is `format` if given, else the file extension. Stdin and
/// unknown extensions are read as plain text.
pub fn load(
    input: &Input,
    format: Option<Format>,
    opts: &NormalizeOptions,
) -> Result<Document, ParseError> {
    let (bytes, path) = match input {
        Input::File(path) => (std::fs::read(path)?, Some(path.clone())),
        Input::Stdin => {
            let mut bytes = Vec::new();
            std::io::stdin().read_to_end(&mut bytes)?;
            (bytes, None)
        }
    };
    let format = format
        .or_else(|| path.as_deref().and_then(Format::from_path))
        .unwrap_or(Format::Text);
    parse(&bytes, path, format, opts)
}

/// Parses raw input bytes in a known format.
pub fn parse(
    bytes: &[u8],
    path: Option<PathBuf>,
    format: Format,
    opts: &NormalizeOptions,
) -> Result<Document, ParseError> {
    let source = SourceMeta::new(path, format, bytes);
    match format {
        Format::Text => {
            let text = decode(bytes)?;
            Ok(Document::new(text::units(&text, opts), source))
        }
        Format::Markdown => {
            let text = decode(bytes)?;
            Ok(Document::new(markdown::units(&text, opts), source))
        }
        #[cfg(feature = "pdf")]
        Format::Pdf => {
            let parsed = pdf::parse(bytes, opts)?;
            Ok(Document::with_toc(parsed.units, source, parsed.toc))
        }
        #[cfg(not(feature = "pdf"))]
        Format::Pdf => Err(ParseError::PdfUnsupported),
    }
}

/// Decodes UTF-8 text, dropping a leading byte-order mark and stray control
/// characters ([`normalize::is_stray_control`]).
fn decode(bytes: &[u8]) -> Result<Cow<'_, str>, ParseError> {
    let text = std::str::from_utf8(bytes).map_err(|_| ParseError::InvalidUtf8)?;
    Ok(normalize::strip_controls(
        text.strip_prefix('\u{feff}').unwrap_or(text),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Unit;

    fn parse_text(bytes: &[u8]) -> Result<Document, ParseError> {
        parse(bytes, None, Format::Text, &NormalizeOptions::default())
    }

    #[test]
    fn strips_byte_order_mark() {
        let doc = parse_text("\u{feff}Hello".as_bytes()).unwrap();
        let Unit::Word(word) = &doc.units[0] else {
            panic!("expected a word, got {:?}", doc.units[0]);
        };
        assert_eq!(word.text, "Hello");
    }

    #[test]
    fn strips_control_characters_but_keeps_tabs() {
        let doc = parse_text("\u{7}Hello\u{1b} world\tagain".as_bytes()).unwrap();
        let words: Vec<_> = doc
            .units
            .iter()
            .filter_map(|u| match u {
                Unit::Word(w) => Some(w.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(words, ["Hello", "world", "again"]);
    }

    #[test]
    fn invalid_utf8_is_an_error() {
        assert!(matches!(
            parse_text(b"caf\xe9"),
            Err(ParseError::InvalidUtf8)
        ));
    }

    #[test]
    fn source_meta_records_format_and_hash() {
        let doc = parse(b"hi", None, Format::Markdown, &NormalizeOptions::default()).unwrap();
        assert_eq!(doc.source.format, Format::Markdown);
        assert_eq!(doc.source.content_hash, crate::model::content_hash(b"hi"));
        assert_eq!(doc.source.path, None);
    }

    #[test]
    fn missing_file_is_an_io_error() {
        let input = Input::File(PathBuf::from("/nonexistent/rsvp-test.txt"));
        assert!(matches!(
            load(&input, None, &NormalizeOptions::default()),
            Err(ParseError::Io(_))
        ));
    }
}
