//! The interactive shell: a rustyline prompt with history and tab completion. Each line is
//! split like a POSIX shell would (shlex) and parsed with the same clap [`Command`] enum as the
//! command line, so `create --name 'Ada Lovelace' -e ada@example.com` works the same in both.

use std::fs;

use anyhow::{Context as _, Result, anyhow};
use clap::{CommandFactory, Parser};
use rustyline::completion::{Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{Context, Editor, Helper};

use crate::app::App;
use crate::cli::{Command, DisplayArgs, STYLES};
use crate::config::KEYS;
use crate::session::{self, Session, format_duration};
use crate::ui;

/// Words the shell handles itself, before clap sees the line.
pub const BUILTINS: &[&str] = &["exit", "quit", "clear"];

const SHELL_HELP: &str = "\
Shell commands:
  exit, quit    Leave the shell (or press Ctrl-D)
  clear         Clear the screen
  help <cmd>    Show help for one command

Tab completes command names, flags, and `config set` keys. Quote values with spaces:
  create --name 'Ada Lovelace' --email ada@example.com";

/// One line typed in the shell. (`about` is set explicitly because clap would otherwise show
/// this comment as the help text.)
#[derive(Debug, Parser)]
#[command(
    name = "users-cli",
    about = "Commands for the users-cli shell. Type a command, or `help <command>` for its options.",
    // Already in the shell, so starting another one makes no sense here.
    mut_subcommand("shell", |sub| sub.hide(true)),
    no_binary_name = true,
    disable_version_flag = true,
    subcommand_required = true,
    arg_required_else_help = true,
    override_usage = "<COMMAND> [OPTIONS]",
    after_help = SHELL_HELP,
    styles = STYLES
)]
pub struct ShellLine {
    #[command(flatten)]
    pub display: DisplayArgs,

    #[command(subcommand)]
    pub command: Command,
}

/// What a line asks for.
#[derive(Debug)]
pub enum Parsed {
    /// Nothing (blank or a comment).
    Empty,
    Exit,
    Clear,
    /// The line can't be split into words (for example an unclosed quote).
    Invalid(String),
    /// clap's error, help, or usage output.
    Clap(clap::Error),
    Run(Box<ShellLine>),
}

/// Splits and parses one line.
pub fn parse_line(line: &str) -> Parsed {
    let Some(words) = shlex::split(line) else {
        return Parsed::Invalid("unbalanced quotes or a trailing backslash".to_owned());
    };
    match words.as_slice() {
        [] => Parsed::Empty,
        [word] if matches!(word.as_str(), "exit" | "quit") => Parsed::Exit,
        [word] if word == "clear" => Parsed::Clear,
        _ => match ShellLine::try_parse_from(words) {
            Ok(line) => Parsed::Run(Box::new(line)),
            Err(err) => Parsed::Clap(err),
        },
    }
}

/// Runs the shell until `exit`, `quit`, or Ctrl-D. Errors from single commands are printed and
/// the shell keeps going.
pub async fn run(app: &mut App) -> Result<()> {
    let mut editor: Editor<ShellHelper, DefaultHistory> =
        Editor::new().context("could not start the interactive shell")?;
    editor.set_helper(Some(ShellHelper));
    let history = app.paths().history.clone();
    // A missing or unreadable history file only means no history yet.
    let _ = editor.load_history(&history);

    print_banner(app);
    loop {
        let painter = app.output().err;
        let prompt = (
            "users> ".to_owned(),
            format!("{} ", painter.accent("users>")),
        );
        let line = match editor.readline(&prompt) {
            Ok(line) => line,
            // Ctrl-C drops the current line, like a shell.
            Err(ReadlineError::Interrupted) => continue,
            Err(ReadlineError::Eof) => break,
            Err(err) => return Err(err).context("could not read from the terminal"),
        };
        let line = line.trim();
        if !line.is_empty() {
            let _ = editor.add_history_entry(line);
        }
        match parse_line(line) {
            Parsed::Empty => {}
            Parsed::Exit => break,
            Parsed::Clear => {
                let _ = editor.clear_screen();
            }
            Parsed::Invalid(message) => ui::print_error(painter, &anyhow!(message)),
            Parsed::Clap(err) => {
                let _ = err.print();
            }
            Parsed::Run(line) => {
                let ShellLine { display, command } = *line;
                app.apply_line_display(&display);
                if let Err(err) = app.execute(command).await {
                    ui::print_error(app.output().err, &err);
                }
                app.apply_line_display(&DisplayArgs::default());
            }
        }
    }

    if let Some(dir) = history.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Err(err) = editor.save_history(&history) {
        ui::warn(
            app.output().err,
            format!("could not save the history to {}: {err}", history.display()),
        );
    }
    Ok(())
}

fn print_banner(app: &App) {
    let painter = app.output().err;
    eprintln!(
        "{} {}",
        painter.accent("users-cli"),
        painter.dim(format!(
            "{} · type `help` for commands, `exit` to leave",
            env!("CARGO_PKG_VERSION")
        ))
    );
    let config = app.config();
    if config.api.url.is_none() || config.cognito.client_id.is_none() {
        ui::warn(
            painter,
            "not configured yet: run `config init --from-terraform`",
        );
        return;
    }
    let now = session::now_unix();
    match Session::load(&app.paths().session) {
        Ok(Some(session)) if !session.is_expired(now) => ui::note(
            painter,
            format!(
                "Signed in as {} (access token valid for {})",
                ui::clean(&session.username),
                format_duration(session.remaining(now))
            ),
        ),
        Ok(Some(session)) if session.refresh_token.is_some() => ui::note(
            painter,
            format!(
                "Signed in as {} (the access token refreshes on the next call)",
                ui::clean(&session.username)
            ),
        ),
        Ok(_) => ui::note(painter, "Not signed in: run `login`."),
        Err(err) => ui::warn(painter, err),
    }
}

/// Tab completion for the shell.
pub struct ShellHelper;

impl Completer for ShellHelper {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _ctx: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let (start, words) = completions(&line[..pos]);
        let pairs = words
            .into_iter()
            .map(|word| Pair {
                display: word.clone(),
                replacement: word,
            })
            .collect();
        Ok((start, pairs))
    }
}

impl Hinter for ShellHelper {
    type Hint = String;
}

impl Highlighter for ShellHelper {}

impl Validator for ShellHelper {}

impl Helper for ShellHelper {}

/// Completion candidates for the text before the cursor: where the word being completed
/// starts, and the sorted candidates that begin with it.
pub fn completions(before_cursor: &str) -> (usize, Vec<String>) {
    let start = before_cursor
        .rfind(char::is_whitespace)
        .map_or(0, |index| index + 1);
    let current = &before_cursor[start..];
    let previous: Vec<&str> = before_cursor[..start].split_whitespace().collect();

    let root = ShellLine::command();
    let mut candidates: Vec<String> = match previous.as_slice() {
        [] => root
            .get_subcommands()
            .filter(|sub| !sub.is_hide_set())
            .flat_map(|sub| {
                std::iter::once(sub.get_name().to_owned())
                    .chain(sub.get_visible_aliases().map(str::to_owned))
            })
            .chain(BUILTINS.iter().map(|word| (*word).to_owned()))
            .collect(),
        [.., "--output" | "-o"] => vec!["table".to_owned(), "json".to_owned()],
        [.., "--color"] => ["auto", "always", "never"].map(str::to_owned).to_vec(),
        ["config", "set"] => KEYS.iter().map(|(key, _)| (*key).to_owned()).collect(),
        ["config"] => subcommand_names(&root, "config"),
        ["help"] => root
            .get_subcommands()
            .filter(|sub| !sub.is_hide_set())
            .map(|sub| sub.get_name().to_owned())
            .collect(),
        [first, rest @ ..] if current.starts_with('-') => {
            let mut command = root.find_subcommand(first).cloned();
            if let (Some(parent), Some(second)) = (&command, rest.first())
                && let Some(child) = parent.find_subcommand(second)
            {
                command = Some(child.clone());
            }
            let mut flags: Vec<String> = command
                .iter()
                .flat_map(|command| command.get_arguments())
                .filter_map(|arg| arg.get_long())
                .map(|long| format!("--{long}"))
                .collect();
            flags.extend(["--output", "--color", "--help"].map(str::to_owned));
            flags
        }
        _ => Vec::new(),
    };
    candidates.retain(|candidate| candidate.starts_with(current));
    candidates.sort();
    candidates.dedup();
    (start, candidates)
}

fn subcommand_names(root: &clap::Command, name: &str) -> Vec<String> {
    root.find_subcommand(name)
        .map(|sub| {
            sub.get_subcommands()
                .map(|child| child.get_name().to_owned())
                .collect()
        })
        .unwrap_or_default()
}
