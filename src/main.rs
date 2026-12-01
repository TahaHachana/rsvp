//! CLI entry point and wiring.

use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{bail, Context};
use clap::{Parser, ValueEnum};

use rsvp::blocks::{BlockSettings, Policy};
use rsvp::config::Config;
use rsvp::model::{BlockKind, Format};
use rsvp::parse::{self, Input};
use rsvp::player::Player;

/// Speed-read a document one word at a time.
#[derive(Debug, Parser)]
#[command(version)]
struct Cli {
    /// File to read. `-`, or no file with piped input, reads stdin as plain text.
    file: Option<PathBuf>,

    /// Words per minute [default: 300, or `wpm` in the config].
    #[arg(long, value_parser = clap::value_parser!(u32).range(50..=2000))]
    wpm: Option<u32>,

    /// Config file [default: $XDG_CONFIG_HOME/rsvp/config.toml].
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Start this far into the document, in percent (0–100).
    #[arg(long, value_name = "PERCENT", value_parser = clap::value_parser!(u8).range(0..=100))]
    from: Option<u8>,

    /// Input format. Defaults to the file extension.
    #[arg(long, value_enum)]
    format: Option<CliFormat>,

    /// How to show code blocks [default: pause].
    #[arg(long, value_enum, value_name = "POLICY")]
    code: Option<CliPolicy>,

    /// How to show tables [default: pause].
    #[arg(long, value_enum, value_name = "POLICY")]
    tables: Option<CliPolicy>,

    /// How to show display math [default: pause].
    #[arg(long, value_enum, value_name = "POLICY")]
    math: Option<CliPolicy>,

    /// How to show images [default: skip].
    #[arg(long, value_enum, value_name = "POLICY")]
    images: Option<CliPolicy>,
}

/// Block policy names on the command line (spec › Block handling).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliPolicy {
    /// Stop and show the block until Space.
    Pause,
    /// Show the block, then move on by itself.
    Timed,
    /// Play the block one line at a time.
    Lines,
    /// Show a short placeholder; `e` expands it.
    Skip,
}

impl From<CliPolicy> for Policy {
    fn from(p: CliPolicy) -> Self {
        match p {
            CliPolicy::Pause => Policy::Pause,
            CliPolicy::Timed => Policy::Timed,
            CliPolicy::Lines => Policy::Lines,
            CliPolicy::Skip => Policy::Skip,
        }
    }
}

impl Cli {
    /// Block settings from the config, overridden by any policy flags.
    fn block_settings(&self, config: &Config) -> BlockSettings {
        let mut blocks = config.block_settings();
        for (kind, flag) in [
            (BlockKind::Code, self.code),
            (BlockKind::Table, self.tables),
            (BlockKind::Math, self.math),
            (BlockKind::Image, self.images),
        ] {
            if let Some(policy) = flag {
                blocks.set_policy(kind, policy.into());
            }
        }
        blocks
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliFormat {
    Txt,
    Md,
    Pdf,
}

impl From<CliFormat> for Format {
    fn from(f: CliFormat) -> Self {
        match f {
            CliFormat::Txt => Format::Text,
            CliFormat::Md => Format::Markdown,
            CliFormat::Pdf => Format::Pdf,
        }
    }
}

/// Where to read from, given the FILE argument and whether stdin is a
/// terminal.
fn resolve_input(file: Option<PathBuf>, stdin_is_terminal: bool) -> anyhow::Result<Input> {
    match file {
        Some(path) if path.as_os_str() == "-" => Ok(Input::Stdin),
        Some(path) => Ok(Input::File(path)),
        None if !stdin_is_terminal => Ok(Input::Stdin),
        None => bail!("no file given; pass a FILE or pipe text into rsvp (see --help)"),
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::load(cli.config.as_deref())?;
    let blocks = cli.block_settings(&config);
    let wpm = cli.wpm.unwrap_or(config.wpm);
    let input = resolve_input(cli.file, std::io::stdin().is_terminal())?;
    let doc = parse::load(
        &input,
        cli.format.map(Format::from),
        &config.normalize_options(),
    )
    .with_context(|| match &input {
        Input::File(path) => format!("could not open {}", path.display()),
        Input::Stdin => "could not read stdin".to_owned(),
    })?;
    let mut player = Player::new(doc, config.timing(), blocks, wpm);
    if let Some(percent) = cli.from {
        player.jump_to_percent(percent, std::time::Instant::now());
    }

    // `init` also installs a panic hook that restores the terminal first.
    let mut terminal = ratatui::try_init().context("could not set up the terminal")?;
    let result = rsvp::app::run(&mut terminal, &mut player, &config.theme());
    ratatui::restore();
    result.context("terminal error")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_flags() {
        let cli =
            Cli::try_parse_from(["rsvp", "book.md", "--wpm", "450", "--format", "txt"]).unwrap();
        assert_eq!(cli.file, Some(PathBuf::from("book.md")));
        assert_eq!(cli.wpm, Some(450));
        assert_eq!(cli.format, Some(CliFormat::Txt));

        let cli = Cli::try_parse_from(["rsvp"]).unwrap();
        assert_eq!((cli.file, cli.wpm, cli.format), (None, None, None));

        assert!(Cli::try_parse_from(["rsvp", "--format", "epub"]).is_err());
        assert!(Cli::try_parse_from(["rsvp", "--wpm", "10"]).is_err());
        let cli = Cli::try_parse_from(["rsvp", "--config", "my.toml"]).unwrap();
        assert_eq!(cli.config, Some(PathBuf::from("my.toml")));
    }

    #[test]
    fn policy_flags_override_defaults() {
        let cli =
            Cli::try_parse_from(["rsvp", "a.md", "--code", "lines", "--images", "pause"]).unwrap();
        let blocks = cli.block_settings(&Config::default());
        assert_eq!(blocks.code, Policy::Lines);
        assert_eq!(blocks.image, Policy::Pause);
        assert_eq!(blocks.table, Policy::Pause, "default kept");
        assert_eq!(blocks.math, Policy::Pause, "default kept");

        let cli =
            Cli::try_parse_from(["rsvp", "a.md", "--tables", "skip", "--math", "timed"]).unwrap();
        let blocks = cli.block_settings(&Config::default());
        assert_eq!((blocks.table, blocks.math), (Policy::Skip, Policy::Timed));

        assert!(Cli::try_parse_from(["rsvp", "--code", "wrap"]).is_err());
    }

    #[test]
    fn flags_win_over_the_config() {
        let config =
            Config::parse("block_cue = false\n[blocks]\ncode = \"timed\"\ntable = \"lines\"")
                .unwrap();
        let cli = Cli::try_parse_from(["rsvp", "a.md", "--code", "skip"]).unwrap();
        let blocks = cli.block_settings(&config);
        assert_eq!(blocks.code, Policy::Skip, "flag wins");
        assert_eq!(blocks.table, Policy::Lines, "config kept");
        assert!(!blocks.cue, "config's block_cue kept");
    }

    #[test]
    fn from_flag_takes_a_percentage() {
        let cli = Cli::try_parse_from(["rsvp", "a.txt", "--from", "42"]).unwrap();
        assert_eq!(cli.from, Some(42));
        assert!(Cli::try_parse_from(["rsvp", "a.txt", "--from", "101"]).is_err());
        assert!(Cli::try_parse_from(["rsvp", "a.txt", "--from", "-1"]).is_err());
        assert_eq!(Cli::try_parse_from(["rsvp", "a.txt"]).unwrap().from, None);
    }

    #[test]
    fn input_resolution() {
        let file = |s: &str| Some(PathBuf::from(s));
        assert_eq!(
            resolve_input(file("a.txt"), true).unwrap(),
            Input::File("a.txt".into())
        );
        assert_eq!(resolve_input(file("-"), true).unwrap(), Input::Stdin);
        assert_eq!(resolve_input(None, false).unwrap(), Input::Stdin);
        assert!(resolve_input(None, true).is_err());
    }
}
