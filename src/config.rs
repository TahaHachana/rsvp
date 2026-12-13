//! Config file loading and defaults (spec › Config).
//!
//! TOML at `$XDG_CONFIG_HOME/rsvp/config.toml`, or a path given with
//! `--config`. Every key is optional and defaults to the spec's value.
//! Unknown keys are errors, so a typo is reported instead of ignored.
//! Command-line flags win over the file; `main` applies them.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use ratatui::style::Color;
use serde::Deserialize;

use crate::blocks::BlockSettings;
use crate::normalize::NormalizeOptions;
use crate::player::{MAX_WPM, MIN_WPM};
use crate::timing::Timing;
use crate::ui::Theme;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub wpm: u32,
    pub ramp_words: usize,
    pub split_long_words: bool,
    pub block_cue: bool,
    /// Pause at the start of each new chapter.
    pub chapter_pause: bool,
    /// Show context lines around the reading line at startup.
    pub context: bool,
    pub timing: Timing,
    pub blocks: BlockSettings,
    pub theme: ThemeConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            wpm: 300,
            ramp_words: Timing::default().ramp_words,
            split_long_words: false,
            block_cue: true,
            chapter_pause: true,
            context: false,
            timing: Timing::default(),
            blocks: BlockSettings::default(),
            theme: ThemeConfig::default(),
        }
    }
}

/// The `[theme]` table: a built-in theme name, and colour overrides on
/// top of it. Colours are names (`red`, `light-blue`), `#rrggbb` or 0–255
/// indexes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeConfig {
    pub name: Option<String>,
    pub accent: Option<String>,
    pub code: Option<String>,
    pub dim: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid config in {}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: Box<toml::de::Error>,
    },
    #[error("invalid config in {}: {message}", path.display())]
    Invalid { path: PathBuf, message: String },
}

/// The largest timing factor accepted.
const MAX_FACTOR: f64 = 100.0;

impl Config {
    /// The default config path: `$XDG_CONFIG_HOME/rsvp/config.toml`.
    pub fn default_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "rsvp").map(|d| d.config_dir().join("config.toml"))
    }

    /// Loads the config. With `path`, the file must exist. Without, the
    /// default path is used if it exists, else the defaults.
    pub fn load(path: Option<&Path>) -> Result<Self, ConfigError> {
        match path {
            Some(path) => Self::from_file(path),
            None => match Self::default_path() {
                Some(path) if path.exists() => Self::from_file(&path),
                _ => Ok(Self::default()),
            },
        }
    }

    fn from_file(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_owned(),
            source,
        })?;
        Self::parse(&text).map_err(|e| e.at(path))
    }

    /// Parses and checks config text.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let config: Config = toml::from_str(text).map_err(|e| ParseError::Toml(Box::new(e)))?;
        config.validate().map_err(ParseError::Invalid)?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), String> {
        if !(MIN_WPM..=MAX_WPM).contains(&self.wpm) {
            return Err(format!(
                "wpm must be between {MIN_WPM} and {MAX_WPM}, got {}",
                self.wpm
            ));
        }
        let t = &self.timing;
        for (name, value) in [
            ("short_word", t.short_word),
            ("long_word", t.long_word),
            ("very_long_word", t.very_long_word),
            ("comma", t.comma),
            ("clause", t.clause),
            ("sentence", t.sentence),
            ("paragraph", t.paragraph),
            ("heading", t.heading),
            ("list_item", t.list_item),
        ] {
            // The bound keeps every word's time far below what `Duration`
            // and `Instant` can hold: a huge factor would otherwise panic.
            if !(0.0..=MAX_FACTOR).contains(&value) {
                return Err(format!(
                    "timing.{name} must be between 0 and {MAX_FACTOR}, got {value}"
                ));
            }
        }
        if let Some(name) = &self.theme.name {
            if Theme::named(name).is_none() {
                return Err(format!(
                    "theme.name: unknown theme {name:?} (one of {})",
                    Theme::NAMES.join(", ")
                ));
            }
        }
        for (name, value) in [
            ("accent", &self.theme.accent),
            ("code", &self.theme.code),
            ("dim", &self.theme.dim),
        ] {
            if let Some(value) = value {
                parse_color(value).map_err(|e| format!("theme.{name}: {e}"))?;
            }
        }
        Ok(())
    }

    /// Timing factors, with `ramp_words` from the top level.
    pub fn timing(&self) -> Timing {
        Timing {
            ramp_words: self.ramp_words,
            ..self.timing.clone()
        }
    }

    /// Block settings, with `block_cue` from the top level.
    pub fn block_settings(&self) -> BlockSettings {
        BlockSettings {
            cue: self.block_cue,
            ..self.blocks.clone()
        }
    }

    pub fn normalize_options(&self) -> NormalizeOptions {
        NormalizeOptions {
            split_long_words: self.split_long_words,
            ..NormalizeOptions::default()
        }
    }

    /// The theme: `name` if given (as by `--theme`), else the config's
    /// `[theme] name`, else the default; with the `[theme]` colours applied
    /// on top. Config names and colours were checked when it was parsed;
    /// an unknown `name` falls back to the default.
    pub fn theme(&self, name: Option<&str>) -> Theme {
        let mut theme = name
            .or(self.theme.name.as_deref())
            .and_then(Theme::named)
            .unwrap_or_default();
        let set = |slot: &mut Color, value: &Option<String>| {
            if let Some(c) = value.as_deref().and_then(|v| parse_color(v).ok()) {
                *slot = c;
            }
        };
        set(&mut theme.accent, &self.theme.accent);
        set(&mut theme.code, &self.theme.code);
        set(&mut theme.dim, &self.theme.dim);
        theme
    }
}

/// A config text error, before the file path is known.
#[derive(Debug)]
pub enum ParseError {
    Toml(Box<toml::de::Error>),
    Invalid(String),
}

impl ParseError {
    fn at(self, path: &Path) -> ConfigError {
        let path = path.to_owned();
        match self {
            ParseError::Toml(source) => ConfigError::Parse { path, source },
            ParseError::Invalid(message) => ConfigError::Invalid { path, message },
        }
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Toml(e) => write!(f, "{e}"),
            ParseError::Invalid(m) => write!(f, "{m}"),
        }
    }
}

fn parse_color(value: &str) -> Result<Color, String> {
    Color::from_str(value).map_err(|_| {
        format!("unknown colour {value:?} (use a name like \"red\", \"#rrggbb\" or 0-255)")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::Policy;

    /// The example from spec › Config.
    const SPEC_EXAMPLE: &str = r#"
wpm = 300
ramp_words = 5
split_long_words = false
block_cue = true

[timing]
comma = 0.5
sentence = 1.0
paragraph = 1.5
heading = 2.0

[blocks]
code = "pause"
table = "pause"
math = "pause"
image = "skip"

[blocks.timed]
base_ms = 1500
per_line_ms = 400
per_token_ms = 40

[theme]
accent = "red"
"#;

    #[test]
    fn empty_config_is_the_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn spec_example_matches_the_defaults() {
        let config = Config::parse(SPEC_EXAMPLE).unwrap();
        assert_eq!(config.timing(), Timing::default());
        assert_eq!(config.block_settings(), BlockSettings::default());
        assert_eq!(config.wpm, 300);
        assert_eq!(config.theme(None).accent, Color::Red);
    }

    #[test]
    fn partial_config_overrides_only_what_it_sets() {
        let config = Config::parse(
            "wpm = 450\nramp_words = 0\nblock_cue = false\nsplit_long_words = true\n\
             [timing]\nsentence = 2.0\n[blocks]\ncode = \"lines\"\n[blocks.timed]\nbase_ms = 900\n\
             [theme]\naccent = \"#ff8800\"\ndim = \"244\"",
        )
        .unwrap();
        assert_eq!(config.wpm, 450);
        let timing = config.timing();
        assert_eq!(
            (timing.ramp_words, timing.sentence, timing.comma),
            (0, 2.0, 0.5)
        );
        let blocks = config.block_settings();
        assert_eq!(
            (blocks.code, blocks.image, blocks.cue),
            (Policy::Lines, Policy::Skip, false)
        );
        assert_eq!((blocks.timed.base_ms, blocks.timed.per_line_ms), (900, 400));
        assert!(config.normalize_options().split_long_words);
        let theme = config.theme(None);
        assert_eq!(theme.accent, Color::Rgb(0xff, 0x88, 0x00));
        assert_eq!(theme.dim, Color::Indexed(244));
        assert_eq!(theme.code, Theme::default().code);
    }

    #[test]
    fn theme_by_name_with_overrides_and_cli_precedence() {
        let config = Config::parse("[theme]\nname = \"solarized\"\ndim = \"white\"").unwrap();
        let theme = config.theme(None);
        assert_eq!(theme.accent, Theme::named("solarized").unwrap().accent);
        assert_eq!(
            theme.dim,
            Color::White,
            "override on top of the named theme"
        );
        let theme = config.theme(Some("light"));
        assert_eq!(theme.syntax, "InspiredGitHub", "the flag's theme wins");
        assert_eq!(theme.dim, Color::White, "config colours still apply");
        assert_eq!(Config::default().theme(None), Theme::default());
        assert!(error("[theme]\nname = \"neon\"").starts_with("theme.name: unknown theme \"neon\""));
    }

    #[test]
    fn chapter_pause_defaults_on_and_can_be_turned_off() {
        assert!(Config::default().chapter_pause);
        assert!(
            !Config::parse("chapter_pause = false")
                .unwrap()
                .chapter_pause
        );
    }

    #[test]
    fn context_defaults_off_and_can_be_turned_on() {
        assert!(!Config::default().context);
        assert!(Config::parse("context = true").unwrap().context);
    }

    fn error(text: &str) -> String {
        Config::parse(text).unwrap_err().to_string()
    }

    #[test]
    fn typos_and_bad_values_are_errors() {
        assert!(
            error("wmp = 400").contains("unknown field `wmp`"),
            "{}",
            error("wmp = 400")
        );
        assert!(error("[timing]\ncomas = 1.0").contains("unknown field `comas`"));
        assert!(error("[blocks]\ncode = \"wrap\"").contains("unknown variant `wrap`"));
        assert!(error("wpm = \"fast\"").contains("invalid type"));
        assert_eq!(error("wpm = 10"), "wpm must be between 50 and 2000, got 10");
        assert_eq!(
            error("[timing]\ncomma = -1.0"),
            "timing.comma must be between 0 and 100, got -1"
        );
        assert_eq!(
            error("[timing]\nheading = 1e20"),
            "timing.heading must be between 0 and 100, got 100000000000000000000"
        );
        assert!(error("[timing]\nsentence = nan").contains("timing.sentence"));
        assert!(error("[theme]\naccent = \"chartreuse-ish\"")
            .starts_with("theme.accent: unknown colour"));
        // The ramp is top level, not under [timing].
        assert!(error("[timing]\nramp_words = 3").contains("unknown field `ramp_words`"));
        assert!(error("[blocks]\ncue = false").contains("unknown field `cue`"));
    }

    #[test]
    fn load_reads_a_given_path_and_reports_it() {
        let dir = std::env::temp_dir().join(format!("rsvp-config-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.toml");
        std::fs::write(&good, "wpm = 420").unwrap();
        assert_eq!(Config::load(Some(&good)).unwrap().wpm, 420);

        let bad = dir.join("bad.toml");
        std::fs::write(&bad, "wpm = 1").unwrap();
        let e = Config::load(Some(&bad)).unwrap_err().to_string();
        assert!(e.contains("bad.toml") && e.contains("wpm must be"), "{e}");

        let missing = dir.join("missing.toml");
        let e = Config::load(Some(&missing)).unwrap_err().to_string();
        assert!(
            e.starts_with("could not read") && e.contains("missing.toml"),
            "{e}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn default_path_is_under_the_config_dir() {
        // XDG on Linux, Application Support on macOS, AppData on Windows:
        // always config.toml in a directory named for rsvp.
        let path = Config::default_path().unwrap();
        assert_eq!(path.file_name().unwrap(), "config.toml");
        assert!(
            path.components()
                .any(|c| c.as_os_str().to_string_lossy().contains("rsvp")),
            "{}",
            path.display()
        );
    }
}
