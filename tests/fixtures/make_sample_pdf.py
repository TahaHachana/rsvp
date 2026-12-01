#!/usr/bin/env python3
"""Writes the PDF parser's test fixtures: sample.pdf, blank.pdf and book.pdf.

Run from the repo root: python3 tests/fixtures/make_sample_pdf.py

It uses only the standard PDF fonts (Times-Roman for body text,
Helvetica-Bold for headings, Courier for code), so nothing is embedded
and the output is byte-for-byte reproducible. Each page has a running
header and a page number, to exercise noise removal; page 1 has a word
hyphenated across lines and a code block indented by x offset, the way
real PDF generators lay out code. blank.pdf has a drawing and no text,
like a scanned page, for the "needs OCR" error. book.pdf has bookmarks
(an outline) nested two deep, one pointing mid-page, for the table of
contents; one bookmark's wording differs from its printed heading.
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


def body(y, lines):
    """Body text lines from baseline y down, 14 pt apart."""
    return [line("F1", 11, 72, y - i * 14, text) for i, text in enumerate(lines)]


BOOK = [
    page(1, [
        line("F2", 18, 72, 700, "Preface"),
        *body(670, [
            "This short book exists to test the table of contents.",
            "Each part below has a bookmark in the PDF outline.",
        ]),
    ]),
    page(2, [
        line("F2", 18, 72, 700, "Chapter 1 Getting Going"),
        *body(670, [
            "The first chapter starts here and sets the scene for",
            "everything that follows.",
        ]),
        line("F2", 14, 72, 500, "1.1 First Steps"),
        *body(474, [
            "The first section begins halfway down the page.",
        ]),
    ]),
    page(3, [
        *body(700, [
            "This page continues the first section without a",
            "heading of its own.",
        ]),
    ]),
    page(4, [
        line("F2", 18, 72, 700, "Chapter 2 Going Further"),
        *body(670, [
            "The second chapter is the last part of the book.",
        ]),
    ]),
]

# (title, page index, top y in PDF coordinates, children). The tops sit
# just above each heading, as PDF generators place them. Chapter 1's
# bookmark adds a colon its printed heading doesn't have.
BOOK_OUTLINE = [
    ("Preface", 0, 720, []),
    ("Chapter 1: Getting Going", 1, 720, [
        ("1.1 First Steps", 1, 516, []),
    ]),
    ("Chapter 2 Going Further", 3, 720, []),
]


def outline_objects(root_id, page_ids, outline):
    """Bodies for an outline root at root_id and its entries after it."""
    entries = {}
    counter = [root_id + 1]

    def assign(nodes, parent):
        ids = []
        for node in nodes:
            nid = counter[0]
            counter[0] += 1
            ids.append(nid)
            entries[nid] = {"node": node, "parent": parent}
            entries[nid]["kids"] = assign(node[3], nid)
        for i, nid in enumerate(ids):
            entries[nid]["prev"] = ids[i - 1] if i else None
            entries[nid]["next"] = ids[i + 1] if i + 1 < len(ids) else None
        return ids

    top = assign(outline, root_id)
    bodies = [f"<< /Type /Outlines /First {top[0]} 0 R /Last {top[-1]} 0 R /Count {len(entries)} >>"]
    for nid in sorted(entries):
        e = entries[nid]
        title, page_index, y, _ = e["node"]
        parts = [
            f"/Title ({esc(title)})",
            f"/Parent {e['parent']} 0 R",
            f"/Dest [{page_ids[page_index]} 0 R /XYZ 0 {y} null]",
        ]
        if e["prev"]:
            parts.append(f"/Prev {e['prev']} 0 R")
        if e["next"]:
            parts.append(f"/Next {e['next']} 0 R")
        if e["kids"]:
            parts.append(f"/First {e['kids'][0]} 0 R /Last {e['kids'][-1]} 0 R /Count {len(e['kids'])}")
        bodies.append("<< " + " ".join(parts) + " >>")
    return bodies


def build(contents, outline=None):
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
    outlines = ""
    if outline:
        root_id = len(objects) + 1
        for offset, obj in enumerate(outline_objects(root_id, page_ids, outline)):
            assert add(obj) == root_id + offset
        outlines = f" /Outlines {root_id} 0 R"
    catalog_id = add(f"<< /Type /Catalog /Pages {pages_id} 0 R{outlines} >>")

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
    fixtures = [
        ("sample.pdf", [PAGE_1, PAGE_2], None),
        ("blank.pdf", [BLANK], None),
        ("book.pdf", BOOK, BOOK_OUTLINE),
    ]
    for name, contents, outline in fixtures:
        out = HERE / name
        out.write_bytes(build(contents, outline))
        print(f"wrote {out} ({out.stat().st_size} bytes)")
