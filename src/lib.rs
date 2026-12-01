//! `rsvp`: a terminal speed reader that plays documents one word at a time.
//!
//! The library holds everything except CLI wiring, so integration and
//! snapshot tests under `tests/` can use it.

pub mod app;
pub mod blocks;
pub mod config;
pub mod model;
pub mod normalize;
pub mod parse;
pub mod player;
pub mod state;
pub mod timing;
pub mod ui;
