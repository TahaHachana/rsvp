# rsvp

A terminal speed reader: it plays plain text, Markdown and PDF files one
word at a time, with the pivot letter of every word fixed in one place.
Code, tables, math and images get their own presentation instead of being
read word by word. See [spec.md](spec.md) for the full design.

```
cargo install --path .
rsvp notes.md
```

Press `?` while reading to see the keys.

## License

The rsvp source code is licensed under the [MIT License](LICENSE).

PDF support uses [MuPDF](https://mupdf.com/), which is licensed under the
AGPL-3.0. It is enabled by the `pdf` cargo feature, which is on by default,
so **binaries built with default features are covered by the AGPL-3.0**. To
build an MIT-only binary without PDF support:

```
cargo install --path . --no-default-features
```
