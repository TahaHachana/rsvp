# rsvp

A terminal speed reader. rsvp plays plain text, Markdown and PDF files one
word at a time in the middle of the screen, with each word's pivot letter
always in the same column, so your eyes never move. Code, tables, math and
images aren't read word by word: they get their own presentation.

```
 book.pdf · Chapter 1: Getting Going  (2/3)

                                ╷
                             presentation
                                ╵

 ▶ ━━━━━━━━━━───────────────────────── 30% · 300 wpm · 8s in chapter · 11s left
```

The top bar shows where you are in the document; the bottom bar shows
progress and how long is left. The pivot letter (the `s` here) is drawn in colour, in the same column
for every word.

- [Install](#install)
- [Quick start](#quick-start)
- [Keys](#keys)
- [Reading books and PDFs](#reading-books-and-pdfs)
- [Code, tables, math and images](#code-tables-math-and-images)
- [Configuration](#configuration)
- [Your place is saved](#your-place-is-saved)
- [License](#license)

## Install

rsvp is installed with Cargo, Rust's package manager, so you need a Rust
toolchain first. If you don't have one, get it from
[rustup.rs](https://rustup.rs/). Then:

```
cargo install rsvp
```

PDF support compiles [MuPDF](https://mupdf.com/), which needs a C compiler
and libclang. On Debian or Ubuntu:

```
sudo apt install build-essential libclang-dev
```

Without them, or on Windows (where PDF support isn't tested yet), install
without PDF support:

```
cargo install rsvp --no-default-features
```

## Quick start

```
rsvp notes.md                 # Markdown
rsvp book.pdf                 # PDF
rsvp article.txt --wpm 400    # plain text, faster
cat notes.txt | rsvp          # piped text
rsvp book.pdf --from 50       # start halfway
```

Playback starts right away. Press `Space` to pause, `?` for the keys and
`q` to quit. The format comes from the file extension; use
`--format txt|md|pdf` to override it.

Each word stays on screen a little longer if it's long or ends a clause,
sentence or paragraph, and the speed ramps up over the first few words
after every pause, so starting again never feels abrupt.

## Keys

Press `?` while reading to see these.

**Reading**

| Key | Action |
| --- | --- |
| `Space` | Play / pause; leave a block |
| `+` / `-` | Faster / slower by 25 wpm (`=` works as `+`) |
| `↑` / `↓` | Same, outside an open block |
| `c` | Context lines above and below |
| `f` | Focus mode (hide the bars) |
| `?` | This help |
| `q` | Quit (saves your place) |

**Moving around**

| Key | Action |
| --- | --- |
| `←` / `→` | Back / forward one word |
| `⇧←` / `⇧→` | Back / forward one sentence |
| `[` / `]` | Previous / next paragraph |
| `{` / `}` | Previous / next heading |
| `g` `42` `⏎` | Jump to 42% |
| `t` | Table of contents |
| `p` | Peek at the paragraph |

Going back first returns to the start of the current sentence or paragraph,
then to the one before, like a media player's back button.

**Blocks** (code, tables, math, images)

| Key | Action |
| --- | --- |
| `j` `k` `↑` `↓` | Scroll an open block |
| `h` `l` | Scroll an open block sideways |
| `b` | Next policy for this block type |
| `e` | Open the last skipped block |

`Esc` closes help, peek, the table of contents or the `g` prompt.

## Reading books and PDFs

**Where you are.** The top bar shows the section you're in and, for
documents with several chapters, which one: `Chapter 1: Getting Going
(2/3)`. The bottom bar adds the time left in the chapter. `t` opens the
table of contents: move with `j`/`k`, press `Enter` to jump.

**Chapters.** Playback stops on a card at the start of each new chapter, so
you can take a break; `Space` continues. To read straight through, set
`chapter_pause = false` in the [config](#configuration).

**Where the structure comes from.** For PDFs, rsvp uses the book's own
bookmarks when it has them, so sections are named as the author named them.
Otherwise it uses the headings: Markdown headings, or for PDFs, lines set
clearly larger than the body text.

**How PDFs are read.** rsvp rebuilds paragraphs from the page layout, joins
words hyphenated across lines, drops running headers, footers and page
numbers, and turns text set in a monospace font into code blocks with their
indentation. If it guesses wrong about code or headings in a particular
PDF, `--no-detect` reads all its text as plain words.

**Limits.** Scanned PDFs have no text to read (rsvp says so; OCR isn't
supported). Tables in PDFs come through as words. Code in PDFs isn't
syntax-highlighted, since the PDF doesn't say what language it is.

**Peek.** If you lose the thread, `p` shows the whole paragraph with the
current word highlighted. `p` or `Esc` takes you back.

## Code, tables, math and images

Code is not read in a straight line, so it's never played word by word.
Each kind of block has a policy:

| Policy | What happens | Default for |
| --- | --- | --- |
| `pause` | Playback stops and the block opens in a panel; `Space` continues | code, tables, math |
| `timed` | The panel closes by itself after a time based on its size; scrolling stops the countdown | |
| `lines` | The block plays one line at a time, indentation kept | |
| `skip` | A short placeholder; `e` opens it | images |

Code with a known language (a fenced Markdown block such as ` ```rust `)
is syntax-highlighted. Long or wide blocks scroll instead of wrapping.

Change a policy for this session with `b` while a block is showing, per run
with `--code`, `--tables`, `--math` and `--images` (e.g. `--code lines`),
or permanently in the [config](#configuration).

## Configuration

rsvp reads `config.toml` from your config folder (on Linux,
`~/.config/rsvp/config.toml`), or the file given with `--config PATH`.
Every key is optional; this is the full set, with the defaults:

```toml
wpm = 300
ramp_words = 5           # words to reach full speed after a pause
split_long_words = false # split words over 13 characters into chunks
block_cue = true         # show "▸ code" just before a block opens
chapter_pause = true     # stop on a card at each new chapter
context = false          # start with context lines on (`c` toggles)

# Extra time, in word intervals, by word length and punctuation.
[timing]
short_word = 0.9       # 1–3 letters
long_word = 1.2        # 8–11 letters
very_long_word = 1.5   # 12+ letters
comma = 0.5
clause = 0.75          # ; : and dashes
sentence = 1.0
paragraph = 1.5
heading = 2.0
list_item = 0.5

# pause, timed, lines or skip
[blocks]
code = "pause"
table = "pause"
math = "pause"
image = "skip"

# How long a timed block stays open: base + per line + per word.
[blocks.timed]
base_ms = 1500
per_line_ms = 400
per_token_ms = 40

[theme]
name = "default"       # default, light, solarized or gruvbox
accent = "red"         # pivot letter, headings, cues
code = "cyan"          # inline code, math
dim = "dark-gray"      # guides, bars, borders
```

Colours are names (`red`, `light-blue`), `#rrggbb` or 0–255. A typo or bad
value is reported with the line it's on, rather than ignored. Command-line
flags win over the config.

**Themes.** `default` suits dark terminals, `light` suits light ones, and
`solarized` and `gruvbox` match those palettes. Each also picks matching
colours for highlighted code. Choose one with `--theme NAME` or
`name = ...` above; the colour keys then adjust it.

## Your place is saved

When you quit, rsvp remembers where you were and at what speed, and opens
the file there next time (the bottom bar says so). If the file has changed
since, it finds your place again by its text. Reading a document to the
end forgets it, so it starts from the top next time. `--no-resume` starts
from the top anyway, and `--from PERCENT` starts wherever you say.

Positions are kept in your state folder (on Linux,
`~/.local/state/rsvp/positions.json`) and forgotten after 180 days unread.
Piped text isn't saved.

## License

The rsvp source code is licensed under the [MIT License](LICENSE).

PDF support uses [MuPDF](https://mupdf.com/), which is licensed under the
AGPL-3.0. It is enabled by the `pdf` cargo feature, which is on by default,
so **binaries built with default features are covered by the AGPL-3.0**. To
build an MIT-only binary without PDF support:

```
cargo install rsvp --no-default-features
```

See [CHANGELOG.md](CHANGELOG.md) for what changed in each release, and
[spec.md](spec.md) for the full design.
