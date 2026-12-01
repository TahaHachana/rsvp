# Acceptance

A short introduction before the code.

```rust
use std::collections::HashMap;

/// Counts how often each word appears.
fn count_words(text: &str) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for word in text.split_whitespace() {
        *counts.entry(word.to_lowercase()).or_insert(0) += 1;
    }
    counts
}

fn step_1(input: u32) -> u32 {
    let doubled = input * 2;
    if doubled > 10 {
        doubled - 1
    } else {
        doubled + 1
    }
}

fn step_2(input: u32) -> u32 {
    let doubled = input * 2;
    if doubled > 20 {
        doubled - 2
    } else {
        doubled + 2
    }
}

fn step_3(input: u32) -> u32 {
    let doubled = input * 2;
    if doubled > 30 {
        doubled - 3
    } else {
        doubled + 3
    }
}

fn step_4(input: u32) -> u32 {
    let doubled = input * 2;
    if doubled > 40 {
        doubled - 4
    } else {
        doubled + 4
    }
}

fn step_5(input: u32) -> u32 {
    let doubled = input * 2;
    if doubled > 50 {
        doubled - 5
    } else {
        doubled + 5
    }
}

fn step_6(input: u32) -> u32 {
    let doubled = input * 2;
    if doubled > 60 {
        doubled - 6
    } else {
        doubled + 6
    }
}

fn step_7(input: u32) -> u32 {
    let doubled = input * 2;
    if doubled > 70 {
        doubled - 7
    } else {
        doubled + 7
    }
}

fn step_8(input: u32) -> u32 {
    let doubled = input * 2;
    if doubled > 80 {
        doubled - 8
    } else {
        doubled + 8
    }
}

fn main() {
    let text = "the quick brown fox jumps over the lazy dog and the end of this line is far beyond the right edge of any panel";
    let counts = count_words(text);
    println!("{counts:?}");
}
```

Text after the block.
