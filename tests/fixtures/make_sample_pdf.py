#!/usr/bin/env python3
"""Writes the PDF parser's test fixtures: sample.pdf and blank.pdf.

Run from the repo root: python3 tests/fixtures/make_sample_pdf.py

It uses only the standard PDF fonts (Times-Roman for body text,
Helvetica-Bold for headings, Courier for code), so nothing is embedded
and the output is byte-for-byte reproducible. Each page has a running
header and a page number, to exercise noise removal; page 1 has a word
hyphenated across lines and a code block indented by x offset, the way
real PDF generators lay out code. blank.pdf has a drawing and no text,
like a scanned page, for the "needs OCR" error.
"""

import pathlib

HERE = pathlib.Path(__file__).parent

FONTS = {"F1": "Times-Roman", "F2": "Helvetica-Bold", "F3": "Courier"}

# Courier is 0.6 em wide: at 10 pt one character is 6 pt.
CODE_SIZE = 10
CODE_CHAR = 0.6 * CODE_SIZE


def esc(text):
    return text.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")


def line(font, size, x, y, text):
    return f"BT /{font} {size} Tf {x:.1f} {y:.1f} Td ({esc(text)}) Tj ET"


def page(number, body):
    ops = [
        # Running header and page number: noise to drop.
        line("F1", 9, 72, 760, "RSVP Sample Book"),
        line("F1", 9, 300, 40, str(number)),
    ]
    ops += body
    return "\n".join(ops)


def code(x, y, lines):
    """Code lines, indentation given as leading spaces but drawn as an x offset."""
    ops = []
    for i, text in enumerate(lines):
        indent = len(text) - len(text.lstrip(" "))
        ops.append(line("F3", CODE_SIZE, x + indent * CODE_CHAR, y - i * 12, text.lstrip(" ")))
    return ops


PAGE_1 = page(1, [
    line("F2", 18, 72, 700, "Getting Started"),
    line("F1", 11, 72, 670, "Rapid serial visual presentation shows one word at a"),
    line("F1", 11, 72, 656, "time in the same place, so the eyes never move. This"),
    line("F1", 11, 72, 642, "makes reading faster for many people, though compre-"),
    line("F1", 11, 72, 628, "hension needs pauses at the right moments."),
    line("F1", 11, 72, 596, "A small program shows the idea:"),
    *code(90, 572, [
        "fn main() {",
        "    for word in text.split_whitespace() {",
        "        show(word);",
        "    }",
        "}",
    ]),
    line("F1", 11, 72, 496, "Each word stays on screen for a moment, then the next"),
    line("F1", 11, 72, 482, "one replaces it."),
])

PAGE_2 = page(2, [
    line("F2", 14, 72, 700, "Timing"),
    line("F1", 11, 72, 674, "Longer words and punctuation get extra time. A full"),
    line("F1", 11, 72, 660, "stop pauses longer than a comma."),
])


# A filled rectangle and nothing else.
BLANK = "0.8 0.8 0.8 rg 100 300 400 300 re f"


def build(contents):
    objects = []

    def add(body):
        objects.append(body)
        return len(objects)

    font_ids = {name: add(f"<< /Type /Font /Subtype /Type1 /BaseFont /{base} >>") for name, base in FONTS.items()}
    resources = "<< /Font << " + " ".join(f"/{n} {i} 0 R" for n, i in font_ids.items()) + " >> >>"
    # The pages object comes after each page's content and page objects.
    pages_id = len(objects) + 1 + 2 * len(contents)
    page_ids = []
    for content in contents:
        data = content.encode("latin-1")
        content_id = add(f"<< /Length {len(data)} >>\nstream\n{content}\nendstream")
        page_ids.append(add(
            f"<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 612 792] "
            f"/Resources {resources} /Contents {content_id} 0 R >>"
        ))
    kids = " ".join(f"{i} 0 R" for i in page_ids)
    assert add(f"<< /Type /Pages /Kids [{kids}] /Count {len(page_ids)} >>") == pages_id
    catalog_id = add(f"<< /Type /Catalog /Pages {pages_id} 0 R >>")

    out = bytearray(b"%PDF-1.4\n")
    offsets = []
    for number, body in enumerate(objects, start=1):
        offsets.append(len(out))
        out += f"{number} 0 obj\n{body}\nendobj\n".encode("latin-1")
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode()
    for offset in offsets:
        out += f"{offset:010d} 00000 n \n".encode()
    out += f"trailer\n<< /Size {len(objects) + 1} /Root {catalog_id} 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    return bytes(out)


if __name__ == "__main__":
    for name, contents in [("sample.pdf", [PAGE_1, PAGE_2]), ("blank.pdf", [BLANK])]:
        out = HERE / name
        out.write_bytes(build(contents))
        print(f"wrote {out} ({out.stat().st_size} bytes)")
