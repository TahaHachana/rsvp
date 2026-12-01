//! Core types: `Unit`, `Word`, `Block`, `Document` (spec › Core types).
//!
//! Every parser produces a [`Document`]. The player, timing and rendering
//! code only ever see these types, never the source format.

use std::path::{Path, PathBuf};

/// One step of playback. `Document::units` is strictly flat: no unit
/// contains other units, so a unit index is the only position anyone needs.
#[derive(Debug, Clone, PartialEq)]
pub enum Unit {
    Word(Word),
    Heading { level: u8, text: String },
    Block(Block),
    Break(BreakKind),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    /// Grapheme index into `text` of the pivot letter (spec › ORP).
    pub orp: usize,
    /// Extra delay after this word.
    pub pause: Pause,
    pub style: InlineStyle,
}

/// Punctuation pause after a word. Detected after stripping trailing
/// closing quotes and brackets, so `end."` is a `Sentence`. Ordered from
/// shortest to longest pause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Pause {
    #[default]
    None,
    /// Ends with `,`.
    Comma,
    /// Ends with `;` `:` `—` `–`.
    Clause,
    /// Ends with `.` `!` `?` `…`.
    Sentence,
}

/// Inline styles. They combine: a link can also be bold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    /// Inline code (`` `foo` ``), shown in the code colour.
    pub code: bool,
    /// Link anchor text, shown underlined.
    pub link: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakKind {
    Paragraph,
    Section,
    ListItem,
    /// Start of a block quote. Quotes may nest; the renderer tracks depth.
    QuoteStart,
    QuoteEnd,
}

/// Structured content that is never played word by word. How it is shown
/// depends on the policy configured for its [`BlockKind`].
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Code {
        lang: Option<String>,
        lines: Vec<String>,
    },
    Table {
        header: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Math {
        tex: String,
        display: bool,
    },
    Image {
        alt: String,
        src: Option<String>,
    },
}

/// The block types that each have their own policy in config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockKind {
    Code,
    Table,
    Math,
    Image,
}

impl Block {
    pub fn kind(&self) -> BlockKind {
        match self {
            Block::Code { .. } => BlockKind::Code,
            Block::Table { .. } => BlockKind::Table,
            Block::Math { .. } => BlockKind::Math,
            Block::Image { .. } => BlockKind::Image,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub units: Vec<Unit>,
    /// Unit index where each sentence starts.
    pub sentences: Vec<usize>,
    /// Unit index where each paragraph starts.
    pub paragraphs: Vec<usize>,
    /// `(unit index, level, text)` for each heading.
    pub headings: Vec<(usize, u8, String)>,
    /// The table of contents, sorted by unit: the headings, or a parser's
    /// better source such as PDF bookmarks.
    pub toc: Vec<Section>,
    pub source: SourceMeta,
}

/// One table-of-contents entry: where a section starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub unit: usize,
    pub level: u8,
    pub title: String,
}

/// The chapter a unit is in: its 1-based number, how many chapters there
/// are, and its table-of-contents entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chapter<'a> {
    pub number: usize,
    pub total: usize,
    pub section: &'a Section,
}

impl Document {
    /// A document from parsed units. Builds the sentence, paragraph and
    /// heading index once, here, so every seek is a binary search. The
    /// table of contents comes from the headings.
    pub fn new(units: Vec<Unit>, source: SourceMeta) -> Self {
        let index = crate::normalize::build_index(&units);
        let toc = index
            .headings
            .iter()
            .map(|(unit, level, title)| Section {
                unit: *unit,
                level: *level,
                title: title.clone(),
            })
            .collect();
        Self {
            units,
            sentences: index.sentences,
            paragraphs: index.paragraphs,
            headings: index.headings,
            toc,
            source,
        }
    }

    /// Like [`Document::new`], with a table of contents from the parser.
    /// An empty `toc` keeps the one built from headings.
    pub fn with_toc(units: Vec<Unit>, source: SourceMeta, mut toc: Vec<Section>) -> Self {
        let mut doc = Self::new(units, source);
        if !toc.is_empty() {
            toc.sort_by_key(|s| s.unit);
            doc.toc = toc;
        }
        doc
    }

    /// Indices into `toc` of the chapters: the entries at the smallest
    /// level present (level 1 normally, 2 if the top headings are `##`).
    pub fn chapter_indices(&self) -> Vec<usize> {
        let Some(top) = self.toc.iter().map(|s| s.level).min() else {
            return Vec::new();
        };
        (0..self.toc.len())
            .filter(|&i| self.toc[i].level == top)
            .collect()
    }

    /// Index into `toc` of the last entry starting at or before unit `pos`.
    pub fn section_at(&self, pos: usize) -> Option<usize> {
        self.toc.partition_point(|s| s.unit <= pos).checked_sub(1)
    }

    /// The chapter unit `pos` is in, or `None` before the first chapter.
    pub fn chapter_at(&self, pos: usize) -> Option<Chapter<'_>> {
        let chapters = self.chapter_indices();
        let n = chapters.partition_point(|&i| self.toc[i].unit <= pos);
        let i = n.checked_sub(1)?;
        Some(Chapter {
            number: i + 1,
            total: chapters.len(),
            section: &self.toc[chapters[i]],
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceMeta {
    /// `None` when reading stdin.
    pub path: Option<PathBuf>,
    pub format: Format,
    /// Hash of the raw input bytes, used to key resume state.
    pub content_hash: u64,
}

impl SourceMeta {
    pub fn new(path: Option<PathBuf>, format: Format, content: &[u8]) -> Self {
        Self {
            path,
            format,
            content_hash: content_hash(content),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Markdown,
    Pdf,
}

impl Format {
    /// Format from a file extension (case-insensitive). Unknown or missing
    /// extensions return `None`; the caller decides the fallback.
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "txt" | "text" => Some(Format::Text),
            "md" | "markdown" => Some(Format::Markdown),
            "pdf" => Some(Format::Pdf),
            _ => None,
        }
    }
}

/// Quote nesting depth at each unit: how many `QuoteStart` markers are
/// open there. A `QuoteStart` counts itself; a `QuoteEnd` does not.
pub fn quote_depths(units: &[Unit]) -> Vec<u8> {
    let mut depth: u8 = 0;
    units
        .iter()
        .map(|u| {
            match u {
                Unit::Break(BreakKind::QuoteStart) => depth = depth.saturating_add(1),
                Unit::Break(BreakKind::QuoteEnd) => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth
        })
        .collect()
}

/// 64-bit FNV-1a. Chosen because, unlike `std`'s `DefaultHasher`, its output
/// is stable across Rust versions, which resume state stored on disk needs.
pub fn content_hash(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    bytes
        .iter()
        .fold(OFFSET, |hash, &b| (hash ^ u64::from(b)).wrapping_mul(PRIME))
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("could not read input")]
    Io(#[from] std::io::Error),
    #[error("input is not valid UTF-8")]
    InvalidUtf8,
    #[error("this build of rsvp has no PDF support (built without the `pdf` feature)")]
    PdfUnsupported,
    #[error("the PDF has no extractable text; scanned PDFs need OCR, which rsvp does not support")]
    NoExtractableText,
    #[error("could not parse PDF: {0}")]
    Pdf(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_hash_matches_fnv1a_reference_values() {
        assert_eq!(content_hash(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(content_hash(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(content_hash(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn format_from_extension() {
        assert_eq!(Format::from_path(Path::new("a.txt")), Some(Format::Text));
        assert_eq!(Format::from_path(Path::new("a.MD")), Some(Format::Markdown));
        assert_eq!(Format::from_path(Path::new("dir/a.pdf")), Some(Format::Pdf));
        assert_eq!(Format::from_path(Path::new("a.epub")), None);
        assert_eq!(Format::from_path(Path::new("README")), None);
    }

    #[test]
    fn quote_depths_track_nesting() {
        use BreakKind::{QuoteEnd, QuoteStart};
        let w = || {
            Unit::Word(Word {
                text: "w".into(),
                orp: 0,
                pause: Pause::None,
                style: InlineStyle::default(),
            })
        };
        let units = [
            w(),
            Unit::Break(QuoteStart),
            w(),
            Unit::Break(QuoteStart),
            w(),
            Unit::Break(QuoteEnd),
            w(),
            Unit::Break(QuoteEnd),
            w(),
            Unit::Break(QuoteEnd), // unbalanced: stays at 0
        ];
        assert_eq!(quote_depths(&units), [0, 1, 1, 2, 2, 1, 1, 0, 0, 0]);
    }

    fn sections(entries: &[(usize, u8, &str)]) -> Vec<Section> {
        entries
            .iter()
            .map(|&(unit, level, title)| Section {
                unit,
                level,
                title: title.into(),
            })
            .collect()
    }

    fn doc_with(toc: &[(usize, u8, &str)]) -> Document {
        let units = vec![Unit::Break(BreakKind::Paragraph); 30];
        Document::with_toc(
            units,
            SourceMeta::new(None, Format::Pdf, b""),
            sections(toc),
        )
    }

    #[test]
    fn toc_defaults_to_the_headings() {
        let units = crate::parse::markdown::units(
            "# One\n\ntext\n\n## Sub\n\nmore",
            &crate::normalize::NormalizeOptions::default(),
        );
        let doc = Document::new(units, SourceMeta::new(None, Format::Markdown, b""));
        assert_eq!(doc.toc, sections(&[(0, 1, "One"), (4, 2, "Sub")]));
        // An empty parser TOC keeps the headings.
        let again = Document::with_toc(doc.units.clone(), doc.source.clone(), vec![]);
        assert_eq!(again.toc, doc.toc);
    }

    #[test]
    fn with_toc_sorts_entries() {
        let doc = doc_with(&[(20, 1, "B"), (5, 1, "A")]);
        assert_eq!(doc.toc, sections(&[(5, 1, "A"), (20, 1, "B")]));
    }

    #[test]
    fn chapters_are_the_top_level_entries() {
        let doc = doc_with(&[
            (2, 2, "Preface"),
            (5, 2, "Ch 1"),
            (8, 3, "1.1"),
            (20, 2, "Ch 2"),
        ]);
        assert_eq!(doc.chapter_indices(), [0, 1, 3], "level 2 is the top here");
        assert_eq!(doc.chapter_at(0), None, "before the first chapter");
        let ch = doc.chapter_at(9).unwrap();
        assert_eq!(
            (ch.number, ch.total, ch.section.title.as_str()),
            (2, 3, "Ch 1")
        );
        assert_eq!(doc.chapter_at(25).unwrap().number, 3);
        assert_eq!(doc.section_at(9), Some(2));
        assert_eq!(doc.section_at(1), None);
        assert!(doc_with(&[]).chapter_indices().is_empty());
    }

    #[test]
    fn block_kind() {
        let code = Block::Code {
            lang: Some("rust".into()),
            lines: vec!["fn main() {}".into()],
        };
        assert_eq!(code.kind(), BlockKind::Code);
        let image = Block::Image {
            alt: "diagram".into(),
            src: None,
        };
        assert_eq!(image.kind(), BlockKind::Image);
    }
}
