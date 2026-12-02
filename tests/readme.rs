//! Keeps README.md honest: its config parses to the defaults, and every key
//! in the help overlay and every command-line flag is documented.

use std::process::Command;

use rsvp::config::Config;
use rsvp::ui::help::KEYS;

fn readme() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")).unwrap()
}

#[test]
fn readme_config_example_parses_to_the_defaults() {
    let readme = readme();
    let start = readme.find("```toml\n").expect("a toml block") + "```toml\n".len();
    let end = start + readme[start..].find("```").unwrap();
    let config = Config::parse(&readme[start..end]).unwrap_or_else(|e| panic!("{e}"));
    // The README spells out the theme colours the default leaves unset, so
    // compare what the settings come to, not the raw values.
    let default = Config::default();
    assert_eq!(config.wpm, default.wpm);
    assert_eq!(config.chapter_pause, default.chapter_pause);
    assert_eq!(config.context, default.context);
    assert_eq!(config.timing(), default.timing());
    assert_eq!(config.block_settings(), default.block_settings());
    assert_eq!(
        config.normalize_options().split_long_words,
        default.normalize_options().split_long_words
    );
    assert_eq!(config.theme(None), default.theme(None), "theme colours");
}

#[test]
fn readme_documents_every_key() {
    let readme = readme();
    for (keys, what) in KEYS {
        assert!(
            readme.contains(what),
            "README is missing {keys:?}: {what:?}"
        );
    }
}

#[test]
fn readme_documents_every_flag() {
    let help = Command::new(env!("CARGO_BIN_EXE_rsvp"))
        .arg("--help")
        .output()
        .unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    let readme = readme();
    let flags: Vec<&str> = help
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("--"))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|f| !matches!(*f, "help" | "version"))
        .collect();
    assert!(flags.len() >= 10, "parsed flags: {flags:?}");
    for flag in flags {
        assert!(
            readme.contains(&format!("--{flag}")),
            "README is missing --{flag}"
        );
    }
}
