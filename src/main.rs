//! CLI entry point and wiring.

use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{bail, Context};
use clap::{Parser, ValueEnum};

use rsvp::blocks::{BlockSettings, Policy};
use rsvp::model::{BlockKind, Format};
use rsvp::normalize::NormalizeOptions;
use rsvp::parse::{self, Input};
use rsvp::player::Player;
use rsvp::timing::Timing;
use rsvp::ui::Theme;

/// Speed-read a document one word at a time.
#[derive(Debug, Parser)]
#[command(version)]
struct Cli {
    /// File to read. `-`, or no file with piped input, reads stdin as plain text.
    file: Option<PathBuf>,

    /// Words per minute.
    #[arg(long, default_value_t = 300)]
    wpm: u32,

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
    /// Block settings: defaults, overridden by any policy flags.
    fn block_settings(&self) -> BlockSettings {
        let mut blocks = BlockSettings::default();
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
    let blocks = cli.block_settings();
    let input = resolve_input(cli.file, std::io::stdin().is_terminal())?;
    let doc = parse::load(
        &input,
        cli.format.map(Format::from),
        &NormalizeOptions::default(),
    )
    .with_context(|| match &input {
        Input::File(path) => format!("could not open {}", path.display()),
        Input::Stdin => "could not read stdin".to_owned(),
    })?;
    let mut player = Player::new(doc, Timing::default(), blocks, cli.wpm);
    if let Some(percent) = cli.from {
        player.jump_to_percent(percent, std::time::Instant::now());
    }

    // `init` also installs a panic hook that restores the terminal first.
    let mut terminal = ratatui::try_init().context("could not set up the terminal")?;
    let result = rsvp::app::run(&mut terminal, &mut player, &Theme::default());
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
        assert_eq!(cli.wpm, 450);
        assert_eq!(cli.format, Some(CliFormat::Txt));

        let cli = Cli::try_parse_from(["rsvp"]).unwrap();
        assert_eq!((cli.file, cli.wpm, cli.format), (None, 300, None));

        assert!(Cli::try_parse_from(["rsvp", "--format", "epub"]).is_err());
    }

    #[test]
    fn policy_flags_override_defaults() {
        let cli =
            Cli::try_parse_from(["rsvp", "a.md", "--code", "lines", "--images", "pause"]).unwrap();
        let blocks = cli.block_settings();
        assert_eq!(blocks.code, Policy::Lines);
        assert_eq!(blocks.image, Policy::Pause);
        assert_eq!(blocks.table, Policy::Pause, "default kept");
        assert_eq!(blocks.math, Policy::Pause, "default kept");

        let cli =
            Cli::try_parse_from(["rsvp", "a.md", "--tables", "skip", "--math", "timed"]).unwrap();
        let blocks = cli.block_settings();
        assert_eq!((blocks.table, blocks.math), (Policy::Skip, Policy::Timed));

        assert!(Cli::try_parse_from(["rsvp", "--code", "wrap"]).is_err());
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
