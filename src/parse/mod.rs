//! Input parsers. Each format turns into a `Document`.

pub mod markdown;
#[cfg(feature = "pdf")]
pub mod pdf;
pub mod text;
