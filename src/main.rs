//! CLI entry point and wiring.

use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{bail, Context};
use clap::{Parser, ValueEnum};

use rsvp::blocks::{BlockSettings, Policy};
use rsvp::config::Config;
use rsvp::model::{BlockKind, Format};
use rsvp::parse::{self, Input};
use rsvp::player::{Player, State};
use rsvp::state::{self, Found, Positions};
use rsvp::ui::Theme;

/// Speed-read a document one word at a time.
#[derive(Debug, Parser)]
#[command(version)]
struct Cli {
    /// File to read. `-`, or no file with piped input, reads stdin as plain text.
    file: Option<PathBuf>,

    /// Words per minute [default: 300, or `wpm` in the config].
    #[arg(long, value_parser = clap::value_parser!(u32).range(50..=2000))]
    wpm: Option<u32>,

    /// PDF: don't detect code blocks and headings from fonts; read all
    /// text as words.
    #[arg(long)]
    no_detect: bool,

    /// Start from the beginning instead of where you left off. Your place
    /// is still saved when you quit.
    #[arg(long)]
    no_resume: bool,

    /// Colour theme [default: the config's, else default].
    #[arg(long, value_name = "NAME", value_parser = clap::builder::PossibleValuesParser::new(Theme::NAMES))]
    theme: Option<String>,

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
    let mut opts = config.normalize_options();
    if cli.no_detect {
        opts.detect_structure = false;
    }
    let input = resolve_input(cli.file, std::io::stdin().is_terminal())?;
    let doc =
        parse::load(&input, cli.format.map(Format::from), &opts).with_context(|| match &input {
            Input::File(path) => format!("could not open {}", path.display()),
            Input::Stdin => "could not read stdin".to_owned(),
        })?;

    // Saved positions. A broken state file never stops reading, and is
    // left as it is: saving over it would lose every other position.
    let mut state_path = state::default_path();
    let mut load_error = None;
    let mut positions = match state_path.as_deref().map(Positions::load) {
        Some(Ok(positions)) => positions,
        Some(Err(e)) => {
            let e = format!("{:#}", anyhow::Error::from(e));
            eprintln!("rsvp: ignoring saved positions: {e}");
            load_error = Some(e);
            state_path = None;
            Positions::default()
        }
        None => Positions::default(),
    };
    let key = state::parse_key(doc.source.format, &opts);
    let resume = if cli.no_resume || cli.from.is_some() {
        None
    } else {
        positions.find(&doc, &key)
    };

    // WPM: the flag, else where you left off, else the config.
    let wpm = cli.wpm.or(resume.map(|r| r.wpm)).unwrap_or(config.wpm);
    let mut player = Player::new(doc, config.timing(), blocks, wpm);
    player.set_chapter_pause(config.chapter_pause);
    let now = std::time::Instant::now();
    let mut message = None;
    if let Some(percent) = cli.from {
        player.jump_to_percent(percent, now);
    } else if let Some(r) = resume {
        player.jump_to(r.index, now);
        message = Some(resume_message(r.found, player.percent()));
    }

    // `init` also installs a panic hook that restores the terminal first.
    let mut terminal = ratatui::try_init().context("could not set up the terminal")?;
    let result = rsvp::app::run(
        &mut terminal,
        &mut player,
        &config.theme(cli.theme.as_deref()),
        message,
        config.context,
    );
    ratatui::restore();
    if let Some(e) = load_error {
        eprintln!("rsvp: your place was not saved, as saved positions could not be read: {e}");
    }

    // Save the place; a document read to the end starts over next time.
    if let Some(path) = &state_path {
        let doc = player.document();
        if player.state() == State::Finished {
            positions.forget(doc);
        } else {
            positions.record(
                doc,
                &key,
                player.position(),
                player.wpm(),
                state::now_secs(),
            );
        }
        positions.prune(state::now_secs());
        if let Err(e) = positions.save(path) {
            eprintln!("rsvp: {:#}", anyhow::Error::from(e));
        }
    }
    result.context("terminal error")
}

fn resume_message(found: Found, percent: u8) -> String {
    match found {
        Found::Exact => format!("resumed at {percent}%"),
        Found::Anchored => format!("resumed at {percent}% (file changed; found your place)"),
        Found::Percent => format!("resumed near {percent}% (file changed)"),
    }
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
    fn no_resume_flag_and_messages() {
        assert!(
            Cli::try_parse_from(["rsvp", "a.txt", "--no-resume"])
                .unwrap()
                .no_resume
        );
        assert!(!Cli::try_parse_from(["rsvp", "a.txt"]).unwrap().no_resume);
        assert_eq!(resume_message(Found::Exact, 42), "resumed at 42%");
        assert_eq!(
            resume_message(Found::Percent, 7),
            "resumed near 7% (file changed)"
        );
    }

    #[test]
    fn theme_flag_accepts_only_built_in_names() {
        let cli = Cli::try_parse_from(["rsvp", "a.txt", "--theme", "gruvbox"]).unwrap();
        assert_eq!(cli.theme.as_deref(), Some("gruvbox"));
        assert!(Cli::try_parse_from(["rsvp", "a.txt", "--theme", "neon"]).is_err());
    }

    #[test]
    fn no_detect_flag() {
        assert!(
            Cli::try_parse_from(["rsvp", "a.pdf", "--no-detect"])
                .unwrap()
                .no_detect
        );
        assert!(!Cli::try_parse_from(["rsvp", "a.pdf"]).unwrap().no_detect);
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
