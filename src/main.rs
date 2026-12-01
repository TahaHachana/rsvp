//! CLI entry point and wiring.

use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{bail, Context};
use clap::{Parser, ValueEnum};

use rsvp::blocks::BlockSettings;
use rsvp::model::Format;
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

    /// Input format. Defaults to the file extension.
    #[arg(long, value_enum)]
    format: Option<CliFormat>,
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
    let mut player = Player::new(doc, Timing::default(), BlockSettings::default(), cli.wpm);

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
