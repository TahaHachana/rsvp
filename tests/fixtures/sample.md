---
title: Sample
tags: [rsvp, test]
---

# Reading *Markdown*

Rapid serial visual presentation shows **one word** at a time. Inline `code()`,
[links](https://example.org) and *emphasis* stay words; the comma after **bold**, stays put.

## Blocks

A fenced block pauses playback:

```rust
fn main() {
    let words = vec!["one", "two"];
    for w in words {
        println!("{w}");
    }
}
```

| Policy | Default for |
|:-------|------------:|
| `pause` | code, tables, math |
| `skip`  | images |

Display math: $$\sum_{i=1}^{n} i = \frac{n(n+1)}{2}$$

![Pipeline diagram](pipeline.png)

## Lists and quotes

Steps:

1. Parse the file.
2. Normalize words
   - with ORP
   - and pauses.

> Reading is to the mind what exercise is to the body.
>
> > Nested quote, with $x^2$ inline math.

<!-- a comment that should vanish -->

---

The end — almost. Indented code also works:

    $ rsvp notes.md --wpm 400
