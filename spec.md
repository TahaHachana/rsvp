# RSVP Speed-Reading TUI — Spec

Nov 30, 2026 · @Taha Hachana

## Overview

Build a terminal app, working name `rsvp`, that plays a document one word at a time in the centre of the screen (rapid serial visual presentation). Prose is shown word by word. Structured blocks such as code and tables are not: they get their own presentation, set by a per-block policy.

### Goals

- Read plain text, Markdown and PDF files from the CLI: `rsvp <file>`.
- Show each word with its optimal recognition point (ORP) pinned to a fixed column and highlighted.
- Adjust speed live (default 300 WPM), with extra time for long words and punctuation.
- Handle code, tables, math and images through configurable policies: `pause`, `timed`, `lines`, `skip`.
- Let the reader rewind and skip by word, sentence and paragraph, and peek at context without losing their place.
- Remember the reading position per file and resume from it.

### Non-goals (v1)

- EPUB, HTML and DOCX input (the parser design should allow them later).
- OCR for scanned PDFs.
- Editing documents, annotations or sync across machines.
- A GUI or web front end.

## Architecture and data model

Every input format is parsed into one shared intermediate representation: a flat `Vec<Unit>`. The player, timing and rendering code only ever see units, never the source format. Adding a format means writing one parser and nothing else.

Pipeline: **parser** (per format) → **normalizer** (tokenize, compute ORP and pauses) → **document** (`Vec<Unit>` plus an index of sentences, paragraphs and headings) → **player** (state machine and clock) → **renderer** (ratatui).

### Core types

```rust
pub enum Unit {
    Word(Word),
    Heading { level: u8, text: String },
    Block(Block),
    Break(BreakKind),
}

pub struct Word {
    pub text: String,
    pub orp: usize,          // grapheme index into `text` of the pivot letter (see ORP)
    pub pause: Pause,        // extra delay after this word
    pub style: InlineStyle,  // bold, italic, inline code, link
}

pub enum Pause {
    None,
    Comma,     // ends with `,`
    Clause,    // ends with `;` `:` `—` `–`
    Sentence,  // ends with `.` `!` `?` `…`
}

pub enum BreakKind { Paragraph, Section, ListItem, QuoteStart, QuoteEnd }

pub enum Block {
    Code  { lang: Option<String>, lines: Vec<String> },
    Table { header: Vec<String>, rows: Vec<Vec<String>> },
    Math  { tex: String, display: bool },
    Image { alt: String, src: Option<String> },
}

pub struct Document {
    pub units: Vec<Unit>,
    pub sentences: Vec<usize>,   // unit index where each sentence starts
    pub paragraphs: Vec<usize>,
    pub headings: Vec<(usize, u8, String)>,
    pub source: SourceMeta,      // path, format, content hash
}
```

### Rules

- Parsers return `Result<Document, ParseError>` and must not panic on malformed input.
- Inline code (`` `foo` ``) stays a `Word` with `InlineStyle::Code`. Only fenced or indented code becomes `Block::Code`.
- Words over 13 characters (grapheme clusters) may be split, each piece but the last ending in a hyphen. A word with hyphens splits at them; otherwise it splits into equal chunks of at most 10 characters. URLs and inline code are never split. This is a config option, off by default.
- The document index is built once after parsing (in `Document::new`), so navigation is a binary search:
  - A paragraph starts at the first word after a paragraph or section break (or at the start), and at every heading, block and list-item cue, so `[`/`]` step through a list item by item.
  - A sentence starts at every paragraph start and at the word after one that ends a sentence (`Pause::Sentence`). A list item's sentence starts at its `•` cue.
  - Quote markers neither start nor end anything.
- `units` is strictly flat: no unit contains other units. A unit index is the only position used for seeking, the index and resume state.
- Block quotes are delimited by `Break(QuoteStart)` and `Break(QuoteEnd)` markers. They may nest; the renderer tracks the depth.
- `Pause` is detected after stripping trailing closing quotes and brackets, so `end."` and `(see above).` both count as `Sentence`.

### Tokenizing

- Text splits into words on whitespace, and punctuation stays attached to its word. Contractions (`don't`), URLs and numbers (`3.14`) stay whole.
- No-break spaces (U+00A0, U+202F) do not split, so `10 km` written with one is a single word.
- A word joined to the next by an em dash (`this—that`) splits after the dash: `this—`, `that`. URLs are exempt.
- A dash standing alone (`word — word`, also `–` or `-`) is not shown. It raises the previous word's pause to at least `Clause`.
- These abbreviations do not end a sentence: `Mr.` `Mrs.` `Ms.` `Dr.` `vs.` `e.g.` `i.e.` `cf.` (case-insensitive). `etc.` still does, because it often ends one.
- Inline code is shown exactly as written, with no pause and no splitting. The dash rules above do not apply inside it: `` `a - b` `` shows `a`, `-`, `b`, and `` `x—y` `` stays one word. Code is still split on whitespace, one word per token.

## Input parsers

The format comes from the file extension (case-insensitive: `.txt`/`.text`, `.md`/`.markdown`, `.pdf`), overridable with `--format`. Stdin and unknown extensions are read as plain text. Text input must be UTF-8; a leading byte-order mark is dropped, and invalid UTF-8 is a clear error rather than a lossy guess. Control characters other than whitespace (such as BEL or ESC) are dropped from every format, including PDF text and bookmark titles: they have no glyph, and printed raw they could upset the terminal. Whitespace controls (tab, line feed, carriage return, form feed) are kept, since they separate words and lines. In a PDF, a dropped character also doesn't set its line's font or position; *Magical Haskell* has a decorative space whose `/ActualText` is U+0007 before a heading.

| Format | Crate | Structure detection |
| --- | --- | --- |
| Plain text (`.txt`, stdin) | none | Blank line = paragraph break. A run of 2+ lines indented 4+ columns (tabs advance to the next multiple of 4) = `Block::Code`; blank lines inside the run belong to it, as in Markdown. Code lines have tabs expanded and their common indentation removed. A single indented line is prose. |
| Markdown (`.md`) | `pulldown-cmark` (with tables, math and strikethrough options) | Map events directly: fenced/indented code, tables, display math, images, headings, lists, quotes. Details below. |
| PDF (`.pdf`) | `mupdf` (MuPDF built into the binary) | Heuristics on text spans, below. |

### Markdown mapping

- A paragraph is tokenized as a whole, and each word takes the style at its first letter. Punctuation after styled text stays on its word, so `**bold**,` is one bold word with a comma pause.
- Inline code (`` `x` ``) and inline math (`$x$`) are words in the code style, shown as written. Their pause comes only from punctuation after the code: `` `foo`, `` pauses for the comma, `` `a.b.` `` does not pause.
- Links keep only their anchor text. Strikethrough, superscript and subscript text is shown plain.
- Headings keep their text only, with inline markup removed. Empty headings are dropped.
- A fenced code block's language is the first word of its info string (` ```rust title ` gives `rust`).
- Table cells keep their text only. Display math (`$$…$$`) and images become blocks even inside a paragraph, which splits the paragraph around them. Inside a heading they follow the heading, so a badge in a title doesn't play before it; inside a table cell they keep only their alt text or TeX, like the rest of the cell.
- A top-level list starts a new paragraph; a nested list does not, since each item already has its `•` cue. Paragraphs inside loose list items add no extra breaks.
- A thematic break (`---`) is `Break(Section)`, replacing the paragraph break before it. Paragraph and section breaks look past quote markers, so content after a quote still gets its break.
- Front matter (YAML `---` or TOML `+++`), raw HTML, HTML comments and footnote references are dropped. Task-list markers stay as text (`[ ]`, `[x]`).

### PDF heuristics

PDFs have no semantic structure, so the parser works from text spans with font and position data.

1. **Code:** consecutive lines set entirely in a monospace font (every visible character; a font counts if it has the fixed-pitch flag or its name contains `mono`, `courier`, `consolas`, `menlo` or `code`) become one `Block::Code`. The run stays together across vertical gaps and page breaks. Line breaks are kept, indentation is rebuilt from each line's x offset over the character width (relative to the leftmost line), and a gap of n line spacings inside the block becomes n − 1 blank lines. The language is unknown, so code from PDFs is not highlighted.
2. **Headings:** the body size is the most common font size among proportional lines, weighted by the amount of text. Lines at least 1.15 × and 1 pt above it become `Heading`s; consecutive lines of the same heading size are one heading. Distinct heading sizes, largest first, give levels 1, 2, 3… (capped at 6).
3. **Paragraphs:** a vertical gap larger than 1.5 × line height means a paragraph break. Line height is the document's typical baseline-to-baseline distance (the lower median of the gaps between lines on a page), so double-spaced text still reads as paragraphs. A change of font size (over 1 pt) or between monospace and proportional text also breaks. At a page break, or when text jumps back up (a new column), the paragraph continues unless its last line ended a sentence.
4. **Noise:** drop running headers, footers and page numbers, before paragraphs are built. A running header or footer is text in the top or bottom 15% of the page that repeats within 2 pt of the same height on more than half the pages (and at least two); digits are ignored when comparing, so `Page 3 of 10` matches `Page 4 of 10`. Text repeated mid-page is kept. A lone page number (digits or roman numerals, optionally `Page 3` or `- 3 -`) in the top or bottom 10% is dropped even in a one-page document.
5. **Hyphenation:** join a word split by a hyphen at the end of a line when the hyphen follows a letter and the next line starts in lowercase (`compre-` + `hension`). Before a capital (`Franco-` + `Prussian`) the hyphen is kept.
6. **Tables:** not detected in v1. They come through as words.
7. **Hidden text:** MuPDF honours `/ActualText`, which replaces drawn glyphs with their real spelling (small caps, ligatures, drop caps). MuPDF applies it from marked-content spans and from the structure elements that own the content. Some tagged PDFs misuse it and hide whole paragraphs: *Magical Haskell* (Adobe PDF Library 10) gives each body line's structure element an empty ActualText, so only text without one, such as a link, survives, and about 5% of the book is lost. A span around a paragraph whose ActualText is a short label does the same. So each page is read twice, with ActualText and without, and compared per MuPDF text block: each line of the first reading belongs to the block of the second that it overlaps most (or the nearest). A block missing at least 20 visible characters, and at least 25% of its own, uses the reading without ActualText; on such a page the second reading's blocks set the order. Correct ActualText changes the length by a few characters at most, so it is kept. Reading every page twice costs about 0.3 ms a page.
8. **Table of contents:** the PDF's bookmarks (its outline) when it has any. Each bookmark points at a page and usually a top, which MuPDF reports in the same top-down space as line baselines; it maps to the first paragraph on that page at or below the top (within 2 pt), or the page's first paragraph if there's no top, or the first paragraph on a later page. Bookmarks past the end of the text are dropped. Nesting gives the level (capped at 6), and the bookmark's own title is used. Without bookmarks, or if the outline can't be read, the detected headings are the table of contents.

`--no-detect` turns off steps 1 and 2 when the heuristics get it wrong. A PDF with no extractable text exits with a clear error that mentions OCR is unsupported. It changes the units, so for PDFs the resume parse key includes it (`…;detect=false`).

## Block handling

Code is not read in a straight line, so it is never played word by word. Every block type has a policy, set per type in config and switchable at runtime.

| Policy | Behaviour | Default for |
| --- | --- | --- |
| `pause` | Playback stops. The block appears in a centred, bordered panel (code is syntax-highlighted with `syntect`). Space resumes. | Code, tables, math |
| `timed` | Same panel, but it moves on by itself after `base_ms + per_line_ms × lines + per_token_ms × tokens`. Scrolling freezes the countdown, and the panel then behaves like `pause`. Space leaves the block at any time. Other keys keep their usual meaning and don't touch the countdown. | none |
| `lines` | One line at a time, centred as a block (by its widest line) so indentation lines up. Each line shows for one word interval per whitespace token, half an interval if blank, with the speed ramp applied. An empty block is passed over. | none |
| `skip` | Shows a placeholder such as `⟨code · rust · 14 lines⟩` for 600 ms, whatever the WPM. `e` expands the most recently skipped block into `pause` mode, both during the placeholder and afterwards until playback reaches the next block. Leaving the expanded block resumes right after it. | Images |

### Panel details

- The panel is centred and sized to its content, up to the full screen. Its top border shows the block kind, language and line count on the left (e.g. `code · rust · 14 lines`) and a `Space ▸` hint on the right.
- Blocks taller than the terminal scroll with `j`/`k` or `↑`/`↓`, one line per press. A scrollbar appears on the right border when needed. Scrolling past either end is clamped, and each newly opened block starts at the top.
- Wide lines scroll horizontally with `h`/`l`, four columns per press, with a scrollbar on the bottom border when needed. They are not wrapped, because wrapping breaks code. Tabs are expanded to 4-column stops; a wide character cut by an edge shows as spaces so columns stay aligned.
- Code with a known language (matched by syntect's token lookup, e.g. `rust`, `rs`, `py`) is highlighted with the `base16-ocean.dark` theme, foreground colours only, so the terminal background shows through. Code without a language, or with an unknown one, is plain. Syntaxes load once, on the first highlighted block.
- Tables render with column alignment: cells padded to their column's display width, two spaces between columns, and a `─` rule under the header. `lines` mode uses the same text. Math shows the raw TeX in v1.
- Before a `pause` or `timed` block, the word display shows a short cue (`▸ code`) for one word interval so the stop doesn't jar. The `▸` sits on the pivot column. This can be turned off (`block_cue = false`).
- Leaving a block with Space restarts the speed ramp, like any resume. A `timed` block that closes by itself does not: playback never stopped.

### Inline elements

- Inline code: shown as a word in the code colour.
- Links: only the anchor text is shown, underlined.
- List items: a `•` cue at the pivot column and a short pause before each item.
- Quotes: everything shown between `QuoteStart` and `QuoteEnd` (words, headings, cues, block lines) has a dim `▌` marker per nesting level at the left edge of the reading line: two columns apart, three rows tall, and never reaching the pivot column.
- Headings: shown as their own unit, centred, bold and in the accent colour, held for 2× the normal interval. A heading wider than the line ends in `…`.

## Playback engine

The player is a state machine driven by a monotonic clock, separate from rendering so it can be tested without a terminal.

### States

`Playing` → `Paused` (user) · `Playing` → `InBlock` (a block with `pause`/`timed` policy) → `Playing` (resume or timer) · any state → `Peek` (context view) → previous state · `Playing` → `Finished` at the end of the document.

- The player starts `Paused` on the first shown unit (`Finished` if the document has none), and the app starts playback as soon as it opens. Paragraph, section and quote markers are never on screen; playback steps over them.
- Resuming replays the current unit with its full time and restarts the speed ramp.
- WPM is clamped to 50–2000. A WPM change applies from the next unit; the one on screen keeps its deadline.
- At the end, the last unit stays on screen and `Space` does nothing.
- When playback crosses into a new chapter by itself, it stops on a card (`3 of 12`, the title, `Space ▸ continue`; not "Chapter 3", since the count includes a Preface or appendices); `Space` continues into the chapter. Opening a document, seeking and jumping never show the card, and a seek clears it. `chapter_pause = false` turns this off. The bottom bar's state reads `chapter` meanwhile.
- The player reads no clock: every time-dependent call takes `now`, so tests drive it with exact instants.

### Timing

Base interval = `base = 60_000 / wpm` ms. A word's display time is:

```
duration = base × length × (1 + punctuation + break) ÷ ramp
```

| Term | Value |
| --- | --- |
| `length` | By letter count (as in ORP): 1–3 → 0.9, 4–7 → 1.0, 8–11 → 1.2, 12+ → 1.5 |
| `punctuation` | From `Pause`: `None` 0, `Comma` +0.5, `Clause` +0.75, `Sentence` +1.0 |
| `break` | +1.5 if the next unit is a `Paragraph` or `Section` break, else 0. Quote markers in between are skipped, so a word ending a quoted paragraph still gets it |
| `ramp` | For the k-th unit shown after a resume or seek (k = 0 … `ramp_words` − 1): `0.5 + 0.5 × k / ramp_words`, then 1.0. Words, headings and list cues all count. `ramp_words = 0` turns the ramp off |

The additive terms are summed before multiplying, so they never compound. For example, `sentence.` (8 letters) before a paragraph break shows for `base × 1.2 × (1 + 1.0 + 1.5) = 4.2 × base`.

Other units:

- `Heading`: `base × heading` (default 2.0) ÷ `ramp`, with no length or punctuation terms.
- `Break(ListItem)`: shows the `•` cue for `base × list_item` (default 0.5).
- `Break(Paragraph | Section | QuoteStart | QuoteEnd)`: no display time of its own. Paragraph and section pauses are charged to the preceding word through the `break` term.
- `Block`: timed by its policy (spec › Block handling), not by this formula.

All factors live in config (`[timing]`), including the length factors. WPM is at least 1. The ramp-up stops a resume from feeling abrupt. Scheduling uses `Instant` deadlines, not accumulated sleeps, so timing doesn't drift: each deadline counts from the previous one, not from when the tick ran. At most one unit advances per tick, so every unit is on screen for at least one frame, and after a stall longer than 250 ms (a suspended laptop) the next unit is timed from now instead of racing to catch up.

### ORP

The word is split into grapheme clusters, and the "letters" are its alphanumeric graphemes; leading and trailing punctuation is ignored. Pivot position among the letters, by letter count: 1 → 0, 2–5 → 1, 6–9 → 2, 10–13 → 3, 14+ → 4. `Word::orp` stores that letter's grapheme index in the full `text`. For example, `"Hello,` has 5 letters, so the pivot is the 2nd letter, `e`, and `orp = 2`. The pivot letter is drawn in the accent colour at a fixed column, the middle of the reading line (width / 2, rounded down), with the rest of the word laid out around it by display width, so wide characters such as CJK keep the pivot in place. Headings are centred on the same middle, so the eye doesn't jump sideways between a heading and the text after it. A word too wide for the line is cut from its start on the left and its end on the right; the pivot is never moved. Faint guide marks (`╷` above, `╵` below) mark the pivot column and are on by default.

### Navigation

- Seek by word, sentence or paragraph, backward and forward, using the document index. Seeking back goes to the start of the current sentence or paragraph if the reader is past it, otherwise to the previous one, like a media player's back button.
- Jump to the next or previous heading, and to a percentage (`g` then digits). Percentages count units through the document, the same measure the progress bar uses; `--from PERCENT` takes the same path at startup.
- Seeking while playing keeps playing, with the speed ramp restarted, and seeking into a block opens it according to its policy (cue first for `pause`/`timed`). Seeking while paused, from an open block, or from the end leaves the player paused at the target; a block there shows its label until Space. Word seeks step over paragraph and quote markers.
- **Peek:** shows the current paragraph as wrapped text with the current word highlighted (accent, bold, underlined), in a centred column at most 72 wide under a `peek · p or Esc to return` title. Headings, list cues and block labels appear inline as text. A paragraph taller than the screen scrolls so the current word's line stays in the middle. Playback is paused while peeking, and only `p`, `Esc` and quitting work. Closing peek returns to the previous state: playing resumes with the current word replayed, and an open `timed` block stays open with its countdown stopped.

### Sections

Long documents such as books need the reader to know where they are and to jump around by section.

- **Table of contents:** every document has one. For PDFs it is the bookmarks (PDF heuristics, step 8), falling back to the detected headings; for Markdown and text it is the headings. It is kept beside the units and doesn't add to them, so section titles are never read twice.
- **Chapters** are the entries at the smallest level present: level 1 normally, level 2 in a Markdown file whose top headings are `##`. A Preface or an appendix counts as a chapter like any other.
- **Where am I:** the top bar shows the section path and `(n/total)` chapters; the bottom bar adds the time left in the chapter. Both appear only with two or more chapters.
- **Chapter pause:** playback stops on a card at each new chapter (Playback engine › States). `chapter_pause = false` turns it off.
- **Jumping:** `t` opens the table of contents (Keybindings); `{`/`}` step through its entries.

## TUI, keybindings, CLI and config

### Layout

- **Centre:** the reading line, vertically centred, with the pivot guide marks. Block panels replace it when open.
- **Top bar (dim):** file name (`stdin` for piped input) and the current section path from the table of contents, e.g. ` rust.pdf · Ch. 3 Ownership › 3.2 Borrowing  (3/12)`. The path lists the last entry of each level above the current unit, and is cut from the left with `…` if it doesn't fit. `(n/total)` is the chapter's position, shown when there are two or more chapters.
- **Bottom bar:** state on the left (`▶` playing, `‖` paused, the block kind such as `code` in an open block, `peek`, `end`), a progress bar (`━` done, `─` to go), and `42% · 300 wpm · 6m in chapter · 2h 10m left` on the right (without the chapter part when the document has fewer than two chapters, where it would repeat the total, or when it would leave the bar under 10 columns). Progress counts units, like the percentage jump, and reads 100% once the document is finished. Both times are the remaining display time at the current WPM without the ramp; blocks count as zero, since how long they stay open is up to the reader. The `g` prompt and status messages replace the progress bar while showing.
- **Context lines** (off by default, `c` toggles, `context = true` starts with them on): the text around the current word, in the dim colour, wrapped in a centred column at most 72 wide like peek. The line holding the current word is drawn twice: two rows above the reading line with only the words before it, and two rows below with only the words after it. The rest of each copy is left blank, so both copies keep their columns and the current word's slot is a gap. Earlier lines stack upward and later lines downward. A blank line goes before a paragraph that follows a paragraph or section break, and around headings and blocks, but not between list items. Each paragraph is wrapped from its own start, so a line's breaks don't shift while it is being read. Lines two or more rows out from the current one are drawn fainter. Headings, list cues and block labels appear as text, as in peek. Context lines show with the reading line only: not under an open panel, peek, a chapter card or `lines` mode. The idea comes from rsvp-term.
- `f` toggles focus mode, which hides both bars; the reader, panel and peek then use the full height, and the `g` prompt and messages show alone on the bottom row.
- Minimum terminal size is 40×10. Smaller sizes show a resize message with the current and needed size instead of crashing. Rendering is safe at any size, down to 0×0.

### Keybindings

| Key | Action |
| --- | --- |
| `Space` | Play / pause; leave a block and resume |
| `+` / `-` | WPM ±25 (`=` also works as `+`, so no Shift is needed) |
| `↑` / `↓` | WPM ±25; in a block panel, scroll instead |
| `←` / `→` | Back / forward one word (one sentence with `Shift`) |
| `[` / `]` | Previous / next paragraph |
| `{` / `}` | Previous / next heading |
| `g` + digits + `Enter` | Jump to a percentage. The prompt shows on the bottom row; up to 3 digits, over 100 means the end, `Backspace` edits, `Esc` cancels, and any other key cancels and then acts as usual |
| `t` | Table of contents: every section in a centred box over the current screen, indented by level, with its start % on the right; the section being read is marked `▸` and selected. `j`/`k`/`↑`/`↓` move, `PgUp`/`PgDn` page, `Home`/`End` go to the ends, `Enter` jumps there (playing carries on from it; paused stays paused there), `t`/`Esc` close. It pauses playback while open, like help. A document without sections says so instead |
| `p` | Peek at the current paragraph |
| `e` | Expand the most recently skipped block (see `skip`) |
| `b` | On a block, switch its type to the next policy (pause → timed → lines → skip) for this session. The block restarts under the new policy at once, without the cue, and playback resumes if paused |
| `j` / `k`, `h` / `l` | Scroll inside a block panel |
| `c` | Context lines above and below the reading line |
| `f` | Focus mode |
| `?` | Help overlay: every key in a centred box over the current screen. It pauses playback (and a `timed` block's countdown) while open; only `?`, `Esc` and quitting work, and closing it resumes playback if opening it paused it. On a short terminal the last row says more keys didn't fit |
| `Esc` | Close the help overlay or peek, or cancel the `g` prompt; does nothing otherwise |
| `q` / `Ctrl+C` | Quit from any state (saves position) |

Keys depend on state: in `InBlock`, `↑`/`↓` scroll the panel, and `+`/`-` are the only WPM keys.

`b` and `e` confirm what they did, or say why they did nothing, in a dim message for 1.5 s (e.g. `code: timed`, `no skipped block to expand`), shown in the bottom bar.

### CLI

```
rsvp <FILE> [--wpm N] [--format txt|md|pdf] [--from PERCENT]
            [--code POLICY] [--tables POLICY] [--math POLICY] [--images POLICY]
            [--no-detect] [--no-resume] [--theme NAME] [--config PATH]

POLICY = pause | timed | lines | skip
```

If `FILE` is `-` or absent and stdin is piped, read stdin as plain text. Keys are still read from the terminal (`/dev/tty`). With no `FILE` and nothing piped, exit with an error pointing to `--help`. Errors opening or parsing the input are reported before the terminal is taken over.

### Config

TOML at `$XDG_CONFIG_HOME/rsvp/config.toml`, or the file given with `--config PATH`. CLI flags win over config.

- Every key is optional and defaults to the value shown below. A missing default file means all defaults; a missing `--config` file is an error.
- Unknown keys are errors (so `wmp = 400` is caught), as are wrong types, unknown policies and colours, `wpm` outside 50–2000, and timing factors outside 0–100 (a huge factor would overflow a word's duration). Errors name the file and, for TOML problems, the line.
- `ramp_words` and `block_cue` are top-level keys even though they belong to timing and blocks.
- Colours are names (`red`, `light-blue`, `dark-gray`), `#rrggbb`, or 0–255 palette indexes.
- Themes: `default` (red accent, cyan code, dark-gray dim), `light` for light backgrounds, `solarized` and `gruvbox`. Each also picks a matching syntect theme for highlighted code. The theme is `--theme NAME`, else `[theme] name`, else `default`; the `[theme]` colours then apply on top of it.

```toml
wpm = 300
ramp_words = 5
split_long_words = false
block_cue = true
chapter_pause = true   # stop on a card at each new chapter
context = false        # start with context lines on

[timing]
short_word = 0.9       # length factor, 1–3 letters
long_word = 1.2        # 8–11 letters
very_long_word = 1.5   # 12+ letters
comma = 0.5
clause = 0.75
sentence = 1.0
paragraph = 1.5
heading = 2.0
list_item = 0.5

[blocks]
code = "pause"
table = "pause"
math = "pause"
image = "skip"

[blocks.timed]
base_ms = 1500
per_line_ms = 400
per_token_ms = 40

[theme]
name = "default"       # default, light, solarized, gruvbox
accent = "red"         # pivot letter, headings, cues
code = "cyan"          # inline code, math
dim = "dark-gray"      # guides, bars, placeholders
```

### Resume state

Store resume state in `$XDG_STATE_HOME/rsvp/positions.json`. Each entry holds:

- `content_hash` and the canonical `path`
- `unit_index`, `wpm` and `last_read`
- `parse_key`: parser version + format + options that change units (`--no-detect`, `split_long_words`)
- `anchor`: the text of the next 8 words from the saved position

Lookup:

1. **Exact:** same `content_hash` and `parse_key`. Resume at `unit_index`.
2. **Re-anchor:** the content hash matches but the `parse_key` differs, or the hash differs but the path matches (the file was edited). Search for `anchor` and resume at the match nearest the old relative position.
3. **Fallback:** if the anchor isn't found, resume at the same percentage, and say so in the bottom bar.

Prune entries older than 180 days.

- The parse key is `v<parser version>;<format>;split=<bool>`, plus `;detect=<bool>` for PDFs. Bump the parser version whenever a parser change could move unit indices. Re-anchoring takes the anchor match nearest the old relative position, so repeated text doesn't jump elsewhere.
- Only files are saved; stdin has nothing stable to key by. Reading a document to the end removes its entry, so it starts from the top next time.
- On open, `--from` beats the saved position, and `--wpm` beats the saved WPM, which beats the config's `wpm`. `--no-resume` starts from the beginning but still saves the place on quit.
- The bottom bar says how reading resumed for 3 s: `resumed at 42%`, `resumed at 42% (file changed; found your place)`, or `resumed near 42% (file changed)`.
- The file is written to a temporary file and renamed, so a crash never leaves it half-written. A missing file is an empty list. An unreadable or corrupt file is reported on stderr and ignored, never blocking reading; a failed save is reported after the terminal is restored.

## Stack, layout and milestones

### Stack

Rust (stable, 2021 edition). `ratatui` + `crossterm` for the TUI, `pulldown-cmark` for Markdown, `syntect` for highlighting, `mupdf` for PDF, `clap` (derive) for the CLI, `serde` + `toml` + `serde_json` for config and state, `directories` for XDG paths, `unicode-segmentation` + `unicode-width` for word splitting and display width, `thiserror` / `anyhow` for errors.

### Project layout

```
src/
  main.rs          # CLI, wiring
  app.rs           # event loop, key handling
  config.rs
  state.rs         # resume positions
  model.rs         # Unit, Word, Block, Document
  normalize.rs     # tokenizing, ORP, pauses, index
  timing.rs        # display time per unit, ramp
  blocks.rs        # block policies, timed/lines timing, block text
  parse/{mod,text,markdown,pdf}.rs
  player.rs        # state machine + clock, no terminal code
  ui/{mod,reader,panel,peek,toc,bars,help}.rs
tests/fixtures/    # sample .txt, .md, .pdf
```

Put PDF support behind a cargo feature (`pdf`, on by default) so the crate builds without MuPDF.

### Licensing

The rsvp source is MIT-licensed. PDF support uses MuPDF (`mupdf` crate), which is AGPL-3.0, so binaries built with the default `pdf` feature are AGPL-3.0; `--no-default-features` builds an MIT-only binary without PDF support. MuPDF was chosen over `pdfium-render` (RSVP-30) because it is compiled into the binary, so `cargo install` works with no runtime library to find, and its structured text (per-character font, size, monospace and bold flags, positions) maps directly onto the PDF heuristics. Building it needs a C compiler; the first build takes under a minute on a multi-core machine.

### Milestones

1. **M1, plain-text RSVP:** model, normalizer, player, reader view, WPM and pause keys.
2. **M2, Markdown and blocks:** Markdown parser, all four block policies, panel with highlighting, headings and lists.
3. **M3, navigation:** document index, sentence, paragraph and heading seek, peek, percentage jump, progress bar.
4. **M4, persistence:** config file, resume state, themes, help overlay.
5. **M5, PDF:** span extraction, code and heading detection, noise removal, `--no-detect`.

### Testing

- Unit tests for ORP, timing multipliers, tokenizing (Unicode, contractions, URLs, numbers like `3.14`).
- Snapshot tests (`insta`) of the `Vec<Unit>` from each fixture file.
- Player tests with a fake clock: feed time, assert the current unit and state.
- Render tests with ratatui's `TestBackend` for the reader line, panel and bars.

### Acceptance criteria

- [x] `tests/fixtures/accept_300.txt` (300 words, 20 sentences, 4 paragraphs) at 300 WPM plays in 60–75 s with the fake clock, including punctuation pauses and the resume ramp. *(66.2 s; `tests/acceptance.rs` › `three_hundred_words_at_300_wpm_take_60_to_75_seconds`)*
- [x] The pivot letter stays in the same terminal column for every word. *(`src/ui/reader.rs` › `pivot_stays_in_one_column_for_every_word`, at three sizes)*
- [x] A Markdown file with a fenced code block pauses on it and shows it highlighted, scrollable, with indentation intact. *(`tests/acceptance.rs` › `fenced_code_block_pauses_and_is_highlighted_scrollable_and_indented`)*
- [x] The policy for each block type (code, table, math, image) can be set from the CLI, the config and the `b` key. *(`src/main.rs` › `policy_flags_override_defaults`; `tests/acceptance.rs` › `every_block_policy_is_settable_from_config_and_b`)*
- [x] Quitting and reopening a file resumes at the same unit. After a small edit to the file, it resumes at the same passage. *(`tests/acceptance.rs` › `quitting_and_reopening_resumes_at_the_same_place`; also checked on the real binary)*
- [x] A PDF with code in a monospace font gives a `Block::Code` with its line breaks kept. *(`tests/acceptance.rs` › `pdf_monospace_code_becomes_a_code_block_with_its_lines`)*
- [x] Resizing the terminal during playback never panics. *(`src/ui/mod.rs` › `any_size_renders_without_panicking` for every size up to 90×14, and `resizing_a_live_terminal_never_panics`)*
- [x] In a PDF with bookmarks, the top bar shows the current section and chapter position, playback stops on a card at each new chapter, and the table of contents jumps to any section. *(`tests/acceptance.rs` › `book_sections_chapter_cards_and_toc_jumps`; also checked on the real binary)*
- [x] `cargo clippy -- -D warnings` and `cargo test` pass, with and without the `pdf` feature (also with `--all-targets`).

### Decisions on former open questions

- **Binary name:** `rsvp`. It matches the repository and is free on crates.io, so `cargo install rsvp` would work if published.
- **Ideas from rsvp-term not taken up yet:** a left gutter showing the kind of text (`#`, `>`, `|`); GitHub callouts (`> [!NOTE]`) read as a labelled quote rather than the word `[!NOTE]`; EPUB input, which is still a v1 non-goal.
- **`lines` for short blocks:** not the default. Every block type keeps its configured policy whatever its length, so behaviour stays predictable. Short code can still play line by line with `--code lines`, `code = "lines"` in the config, or `b`. Worth revisiting after reading real documents.
