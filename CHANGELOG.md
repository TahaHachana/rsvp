# Changelog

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
