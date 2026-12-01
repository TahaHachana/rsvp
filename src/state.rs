//! Resume positions per file (spec › Resume state).
//!
//! Stored as JSON in `$XDG_STATE_HOME/rsvp/positions.json`. Each entry
//! remembers where reading stopped, plus enough to find that place again
//! if the file or the parser changed:
//!
//! 1. **Exact:** same content hash and parse key: the same unit index.
//! 2. **Re-anchor:** same content but a different parse key, or the same
//!    path with changed content: search for the saved anchor text and take
//!    the match nearest the old relative position.
//! 3. **Fallback:** if the anchor is gone, the same percentage.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::model::{Document, Format, Unit};
use crate::normalize::NormalizeOptions;

/// Bumped whenever a parser change could move unit indices, so saved
/// exact positions are re-anchored instead of trusted.
pub const PARSER_VERSION: u32 = 1;

/// Words of text saved after the position, to find it again.
pub const ANCHOR_WORDS: usize = 8;

/// Entries not read for this long are dropped.
pub const PRUNE_AFTER: Duration = Duration::from_secs(180 * 24 * 60 * 60);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub content_hash: u64,
    /// Canonical path of the file when it was read.
    pub path: PathBuf,
    pub unit_index: usize,
    /// Units in the document then, for the percentage fallback.
    pub unit_count: usize,
    pub wpm: u32,
    /// Seconds since the Unix epoch.
    pub last_read: u64,
    pub parse_key: String,
    pub anchor: String,
}

/// How a saved position was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Exact,
    Anchored,
    Percent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resume {
    pub index: usize,
    pub wpm: u32,
    pub found: Found,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Positions {
    pub entries: Vec<Entry>,
}

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("could not read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not parse {}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("could not save {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// `$XDG_STATE_HOME/rsvp/positions.json`, or the local data directory on
/// systems without a state directory.
pub fn default_path() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "rsvp")?;
    let dir = dirs.state_dir().unwrap_or_else(|| dirs.data_local_dir());
    Some(dir.join("positions.json"))
}

/// What, besides the content, decides the unit indices: the parser
/// version, the format and the options that change units.
pub fn parse_key(format: Format, opts: &NormalizeOptions) -> String {
    let format = match format {
        Format::Text => "txt",
        Format::Markdown => "md",
        Format::Pdf => "pdf",
    };
    let mut key = format!("v{PARSER_VERSION};{format};split={}", opts.split_long_words);
    if format == "pdf" {
        key.push_str(&format!(";detect={}", opts.detect_structure));
    }
    key
}

/// The text of up to [`ANCHOR_WORDS`] words from unit `index` on.
pub fn anchor_at(units: &[Unit], index: usize) -> String {
    units
        .iter()
        .skip(index)
        .filter_map(|u| match u {
            Unit::Word(w) => Some(w.text.as_str()),
            _ => None,
        })
        .take(ANCHOR_WORDS)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where the words of `anchor` appear in a row in `units`, nearest to unit
/// `near`. Returns the unit index of the first matching word.
fn find_anchor(units: &[Unit], anchor: &str, near: usize) -> Option<usize> {
    let wanted: Vec<&str> = anchor.split(' ').filter(|w| !w.is_empty()).collect();
    if wanted.is_empty() {
        return None;
    }
    let words: Vec<(usize, &str)> = units
        .iter()
        .enumerate()
        .filter_map(|(i, u)| match u {
            Unit::Word(w) => Some((i, w.text.as_str())),
            _ => None,
        })
        .collect();
    words
        .windows(wanted.len())
        .filter(|window| window.iter().map(|(_, t)| *t).eq(wanted.iter().copied()))
        .map(|window| window[0].0)
        .min_by_key(|&i| i.abs_diff(near))
}

/// The canonical form of a path, or the path itself if that fails.
fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

impl Positions {
    /// Reads the positions file. A missing file is an empty list.
    pub fn load(path: &Path) -> Result<Self, StateError> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(source) => {
                return Err(StateError::Read {
                    path: path.to_owned(),
                    source,
                })
            }
        };
        serde_json::from_str(&text).map_err(|source| StateError::Parse {
            path: path.to_owned(),
            source,
        })
    }

    /// Writes the positions file, creating its directory. Writes to a
    /// temporary file first, so a crash never leaves a half-written file.
    pub fn save(&self, path: &Path) -> Result<(), StateError> {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let json = serde_json::to_string_pretty(self)?;
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, json)?;
            std::fs::rename(&tmp, path)
        };
        write().map_err(|source| StateError::Write {
            path: path.to_owned(),
            source,
        })
    }

    /// Finds where to resume `doc`, read with `parse_key`. Documents
    /// without a path (stdin) are never resumed.
    pub fn find(&self, doc: &Document, parse_key: &str) -> Option<Resume> {
        let path = canonical(doc.source.path.as_deref()?);
        let hash = doc.source.content_hash;
        let len = doc.units.len();

        if let Some(e) = self
            .entries
            .iter()
            .find(|e| e.content_hash == hash && e.parse_key == parse_key)
        {
            return Some(Resume {
                index: e.unit_index.min(len.saturating_sub(1)),
                wpm: e.wpm,
                found: Found::Exact,
            });
        }

        // Same content read differently, else the same file since edited;
        // the most recently read first.
        let entry = self
            .entries
            .iter()
            .filter(|e| e.content_hash == hash)
            .max_by_key(|e| e.last_read)
            .or_else(|| {
                self.entries
                    .iter()
                    .filter(|e| e.path == path)
                    .max_by_key(|e| e.last_read)
            })?;
        let fraction = entry.unit_index as f64 / entry.unit_count.max(1) as f64;
        let near = (fraction * len as f64) as usize;
        let (index, found) = match find_anchor(&doc.units, &entry.anchor, near) {
            Some(i) => (i, Found::Anchored),
            None => (near.min(len.saturating_sub(1)), Found::Percent),
        };
        Some(Resume {
            index,
            wpm: entry.wpm,
            found,
        })
    }

    /// Saves the position in `doc`, replacing any entry for the same file
    /// or the same content. Documents without a path are not saved.
    pub fn record(&mut self, doc: &Document, parse_key: &str, index: usize, wpm: u32, now: u64) {
        let Some(path) = doc.source.path.as_deref().map(canonical) else {
            return;
        };
        self.forget(doc);
        self.entries.push(Entry {
            content_hash: doc.source.content_hash,
            path,
            unit_index: index,
            unit_count: doc.units.len(),
            wpm,
            last_read: now,
            parse_key: parse_key.to_owned(),
            anchor: anchor_at(&doc.units, index),
        });
    }

    /// Drops any entry for `doc`'s file or content, as when it was read to
    /// the end.
    pub fn forget(&mut self, doc: &Document) {
        let path = doc.source.path.as_deref().map(canonical);
        let hash = doc.source.content_hash;
        self.entries
            .retain(|e| e.content_hash != hash && Some(&e.path) != path.as_ref());
    }

    /// Drops entries last read more than [`PRUNE_AFTER`] before `now`.
    pub fn prune(&mut self, now: u64) {
        let cutoff = now.saturating_sub(PRUNE_AFTER.as_secs());
        self.entries.retain(|e| e.last_read >= cutoff);
    }
}

/// Seconds since the Unix epoch.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SourceMeta;

    const DAY: u64 = 24 * 60 * 60;

    fn doc(text: &str, path: &str) -> Document {
        let units = crate::parse::text::units(text, &NormalizeOptions::default());
        let source = SourceMeta::new(Some(PathBuf::from(path)), Format::Text, text.as_bytes());
        Document::new(units, source)
    }

    fn key() -> String {
        parse_key(Format::Text, &NormalizeOptions::default())
    }

    /// 60 numbered words: "w0 w1 ... w59".
    fn numbered(from: usize, to: usize) -> String {
        (from..to).map(|i| format!("w{i} ")).collect()
    }

    #[test]
    fn exact_position_for_the_same_content_and_key() {
        let d = doc(&numbered(0, 60), "/books/a.txt");
        let mut p = Positions::default();
        p.record(&d, &key(), 30, 420, 1000);
        assert_eq!(
            p.find(&d, &key()),
            Some(Resume {
                index: 30,
                wpm: 420,
                found: Found::Exact
            })
        );
    }

    #[test]
    fn unknown_files_and_stdin_are_not_resumed() {
        let p = Positions::default();
        assert_eq!(p.find(&doc("a b", "/x.txt"), &key()), None);
        let mut d = doc("a b", "/x.txt");
        d.source.path = None;
        let mut p = Positions::default();
        p.record(&d, &key(), 1, 300, 0);
        assert!(p.entries.is_empty(), "stdin is not saved");
        assert_eq!(p.find(&d, &key()), None);
    }

    #[test]
    fn edited_file_is_re_anchored() {
        let before = doc(&numbered(0, 60), "/books/a.txt");
        let mut p = Positions::default();
        p.record(&before, &key(), 30, 300, 0);
        assert_eq!(p.entries[0].anchor, "w30 w31 w32 w33 w34 w35 w36 w37");

        // Ten words inserted at the start: the passage moved by ten.
        let edited = doc(&(numbered(100, 110) + &numbered(0, 60)), "/books/a.txt");
        let r = p.find(&edited, &key()).unwrap();
        assert_eq!((r.index, r.found), (40, Found::Anchored));
    }

    #[test]
    fn changed_parse_key_is_re_anchored() {
        let d = doc(&numbered(0, 60), "/books/a.txt");
        let mut p = Positions::default();
        p.record(&d, "v0;txt;split=false", 30, 300, 0);
        let r = p.find(&d, &key()).unwrap();
        assert_eq!((r.index, r.found), (30, Found::Anchored));
    }

    #[test]
    fn repeated_anchor_text_picks_the_nearest_match() {
        let text = "the same phrase again ".repeat(30);
        let d = doc(&text, "/books/r.txt");
        let mut p = Positions::default();
        p.record(&d, "old-key", 84, 300, 0);
        let r = p.find(&d, &key()).unwrap();
        assert_eq!((r.index, r.found), (84, Found::Anchored));
    }

    #[test]
    fn rewritten_file_falls_back_to_the_percentage() {
        let before = doc(&numbered(0, 100), "/books/a.txt");
        let mut p = Positions::default();
        p.record(&before, &key(), 50, 300, 0);
        let rewritten = doc(&numbered(500, 700), "/books/a.txt");
        let r = p.find(&rewritten, &key()).unwrap();
        assert_eq!((r.index, r.found), (100, Found::Percent), "50% of 200");
    }

    #[test]
    fn record_replaces_and_forget_removes() {
        let d = doc(&numbered(0, 20), "/books/a.txt");
        let mut p = Positions::default();
        p.record(&d, &key(), 3, 300, 0);
        p.record(&d, &key(), 7, 300, 1);
        assert_eq!(p.entries.len(), 1);
        assert_eq!(p.entries[0].unit_index, 7);
        p.record(&doc("other", "/books/b.txt"), &key(), 0, 300, 1);
        assert_eq!(p.entries.len(), 2);
        p.forget(&d);
        assert_eq!(p.entries.len(), 1);
        assert_eq!(p.find(&d, &key()), None);
    }

    #[test]
    fn old_entries_are_pruned() {
        let mut p = Positions::default();
        p.record(&doc("a", "/a.txt"), &key(), 0, 300, 0);
        p.record(&doc("b", "/b.txt"), &key(), 0, 300, 100 * DAY);
        p.prune(181 * DAY);
        let paths: Vec<_> = p.entries.iter().map(|e| e.path.clone()).collect();
        assert_eq!(paths, [PathBuf::from("/b.txt")]);
    }

    #[test]
    fn anchor_takes_up_to_eight_words() {
        let d = doc("a b c", "/x.txt");
        assert_eq!(anchor_at(&d.units, 1), "b c");
        assert_eq!(anchor_at(&d.units, 9), "");
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("rsvp-state-test-{}", std::process::id()));
        let path = dir.join("nested/positions.json");
        let mut p = Positions::default();
        p.record(&doc(&numbered(0, 20), "/books/a.txt"), &key(), 5, 333, 42);
        p.save(&path).unwrap();
        assert_eq!(Positions::load(&path).unwrap(), p);
        assert!(!path.with_extension("json.tmp").exists());

        assert_eq!(
            Positions::load(&dir.join("missing.json")).unwrap(),
            Positions::default()
        );
        std::fs::write(&path, "{ not json").unwrap();
        let e = Positions::load(&path).unwrap_err().to_string();
        assert!(e.starts_with("could not parse"), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parse_key_includes_version_format_and_options() {
        let split = NormalizeOptions {
            split_long_words: true,
            ..NormalizeOptions::default()
        };
        assert_eq!(parse_key(Format::Markdown, &split), "v1;md;split=true");
        let no_detect = NormalizeOptions {
            detect_structure: false,
            ..NormalizeOptions::default()
        };
        assert_eq!(
            parse_key(Format::Pdf, &no_detect),
            "v1;pdf;split=false;detect=false"
        );
        assert_eq!(
            parse_key(Format::Text, &no_detect),
            key(),
            "detect only matters for PDFs"
        );
        assert_ne!(key(), parse_key(Format::Text, &split));
    }
}
