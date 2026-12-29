# Changelog

## 0.3.3 (2026-12-29)

- The pivot letter and its guide marks are now in the middle of the screen
  instead of 40% across, in line with headings, so your eyes don't jump
  sideways between a heading and the text after it.

## 0.3.2 (2026-12-13)

- A saved-positions file that can't be read is no longer overwritten when
  you quit, which used to lose every other document's place. rsvp warns
  again after the screen is restored that your place wasn't saved.
- After `e` or `b` on a chapter card, the next pause shows the current
  word instead of a chapter card.
- A code block in a PDF no longer fills with blank lines when two of its
  lines sit a fraction of a point apart.
- `lines` mode keeps tab indentation in code, as the block panel does.
- Timing factors in the config must be between 0 and 100; a huge value
  used to crash rsvp instead of being reported.
- In Markdown, an image inside a heading (such as a badge in a title) now
  comes after the heading instead of before it, in the previous chapter.
  An image in a table cell shows its alt text in the cell.
- The README opens with a demo GIF instead of a text mock-up.

## 0.3.1 (2026-12-12)

- PDFs whose tagging hides paragraphs with `/ActualText` (for example an
  empty ActualText on each line, leaving only a figure link like `1-10`)
  now read the whole paragraph. Correct ActualText, such as small caps and
  ligatures, is still used.
- Inline code keeps its dashes: in `` `a - b` `` or `` `--` `` the dash is
  now shown instead of dropped, and an em dash inside code no longer splits
  it into two words.
- Control characters such as BEL or ESC no longer reach the reader. Some
  PDFs put them in through `/ActualText` (a heading came out as
  `\u{7}How FunTypical!`); they are now dropped from PDF text and bookmark
  titles, and from plain-text and Markdown input too.

## 0.3.0 (2026-12-02)

- `c` shows context lines: the text you've just read, faint, above the
  word, and the text coming next below it, so you can see where you are
  in the passage without pausing. Off by default; `context = true` in the
  config turns it on at startup.
- The README's install section says `cargo install` needs a Rust
  toolchain and points to rustup.rs.

## 0.2.1 (2026-12-01)

- PDF support no longer needs the fontconfig development files to build:
  rsvp now builds only the parts of MuPDF it uses (text extraction and the
  standard PDF fonts). Building is faster and the binary is about a
  quarter smaller.
- The README is now a full user guide.

## 0.2.0 (2026-12-01)

- Every document has a table of contents: a PDF's bookmarks when it has
  them, otherwise its headings.
- The top bar shows the current section and the chapter's position, e.g.
  `Chapter 1: Getting Going  (2/3)`; the bottom bar adds the time left in
  the chapter.
- Playback stops on a card at the start of each new chapter; `Space`
  continues. Turn it off with `chapter_pause = false` in the config.
- `t` opens the table of contents to jump to any section.
- The total time in the bottom bar now reads "… left".

## 0.1.1 (2026-12-01)

- Fixed: the progress shown in the bottom bar now reaches 100% at the end
  of a document. It used to stop short (98% on a short PDF), and the bar
  never filled.
- The README explains the C compiler and libclang needed for PDF support,
  and how to install without it.

## 0.1.0 (2026-12-01)

First release: plain text, Markdown and PDF input; code, tables, math and
images shown by policy (`pause`, `timed`, `lines`, `skip`); seeking by
word, sentence, paragraph, heading and percentage; peek; saved reading
positions; config file, themes and a help overlay.
