//! Terminal output with owo-colors: messages, tables, and prompts.
//!
//! Status messages go to stderr and data to stdout, so `users-cli list -o json | jq` stays clean.

use std::borrow::Cow;
use std::fmt::Display;
use std::io::{self, BufRead, IsTerminal, Write};

use anyhow::{Result, bail};
use owo_colors::{OwoColorize, Stream, Style};
use unicode_width::UnicodeWidthStr;

use crate::api::User;
use crate::config::ColorChoice;
use crate::error::hint_of;

/// Applies owo-colors styles when colors are on, and returns plain text when they're off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Painter {
    enabled: bool,
}

impl Painter {
    pub const PLAIN: Self = Self { enabled: false };
    pub const COLORED: Self = Self { enabled: true };

    /// Decides for one stream. `auto` defers to owo-colors' detection, which checks for a
    /// terminal and honors `NO_COLOR`, `FORCE_COLOR`, and `CLICOLOR_FORCE`.
    pub fn for_stream(choice: ColorChoice, stream: Stream) -> Self {
        let enabled = match choice {
            ColorChoice::Always => true,
            ColorChoice::Never => false,
            ColorChoice::Auto => {
                let probe = "x".if_supports_color(stream, |text| text.red()).to_string();
                probe != "x"
            }
        };
        Self { enabled }
    }

    pub fn is_enabled(self) -> bool {
        self.enabled
    }

    pub fn paint(self, text: impl Display, style: Style) -> String {
        if self.enabled {
            text.style(style).to_string()
        } else {
            text.to_string()
        }
    }

    pub fn success(self, text: impl Display) -> String {
        self.paint(text, Style::new().green().bold())
    }

    pub fn error(self, text: impl Display) -> String {
        self.paint(text, Style::new().red().bold())
    }

    pub fn warning(self, text: impl Display) -> String {
        self.paint(text, Style::new().yellow().bold())
    }

    pub fn info(self, text: impl Display) -> String {
        self.paint(text, Style::new().blue().bold())
    }

    pub fn bold(self, text: impl Display) -> String {
        self.paint(text, Style::new().bold())
    }

    pub fn dim(self, text: impl Display) -> String {
        self.paint(text, Style::new().dimmed())
    }

    pub fn id(self, text: impl Display) -> String {
        self.paint(text, Style::new().cyan())
    }

    pub fn accent(self, text: impl Display) -> String {
        self.paint(text, Style::new().magenta().bold())
    }
}

/// Prints `✔ message` to stderr.
pub fn success(painter: Painter, message: impl Display) {
    eprintln!("{} {message}", painter.success("✔"));
}

/// Prints `! message` to stderr.
pub fn warn(painter: Painter, message: impl Display) {
    eprintln!("{} {message}", painter.warning("!"));
}

/// Prints a dimmed note to stderr.
pub fn note(painter: Painter, message: impl Display) {
    eprintln!("{}", painter.dim(message));
}

/// Prints an error, its causes, and its hint to stderr.
pub fn print_error(painter: Painter, err: &anyhow::Error) {
    eprintln!("{} {err}", painter.error("error:"));
    for cause in err.chain().skip(1) {
        eprintln!("  {} {cause}", painter.dim("caused by:"));
    }
    if let Some(hint) = hint_of(err) {
        eprintln!("  {} {hint}", painter.info("hint:"));
    }
}

/// Replaces control characters (such as terminal escape sequences) in API data.
pub fn clean(text: &str) -> Cow<'_, str> {
    if text.chars().any(char::is_control) {
        Cow::Owned(
            text.chars()
                .map(|c| if c.is_control() { '\u{FFFD}' } else { c })
                .collect(),
        )
    } else {
        Cow::Borrowed(text)
    }
}

fn pad(text: &str, width: usize) -> String {
    let fill = width.saturating_sub(text.width());
    format!("{text}{}", " ".repeat(fill))
}

/// A table of users with a count line.
pub fn users_table(users: &[User], painter: Painter) -> String {
    if users.is_empty() {
        return format!("{}\n", painter.dim("No users found."));
    }
    let headers = ["USERID", "NAME", "EMAIL", "CREATED", "UPDATED"];
    let rows: Vec<[Cow<'_, str>; 5]> = users
        .iter()
        .map(|user| {
            [
                clean(&user.userid),
                clean(&user.name),
                clean(&user.email),
                clean(&user.created_at),
                clean(&user.updated_at),
            ]
        })
        .collect();
    let mut widths = headers.map(UnicodeWidthStr::width);
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.width());
        }
    }
    let styles = [
        Style::new().cyan(),
        Style::new().bold(),
        Style::new(),
        Style::new().dimmed(),
        Style::new().dimmed(),
    ];
    let last = headers.len() - 1;
    let mut out = String::new();
    let header: Vec<String> = headers
        .iter()
        .enumerate()
        .map(|(i, title)| {
            let text = if i == last {
                (*title).to_owned()
            } else {
                pad(title, widths[i])
            };
            painter.paint(text, Style::new().bold().underline())
        })
        .collect();
    out.push_str(&header.join("  "));
    out.push('\n');
    for row in &rows {
        let cells: Vec<String> = row
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                let text = if i == last {
                    cell.to_string()
                } else {
                    pad(cell, widths[i])
                };
                painter.paint(text, styles[i])
            })
            .collect();
        out.push_str(&cells.join("  "));
        out.push('\n');
    }
    let noun = if users.len() == 1 { "user" } else { "users" };
    out.push_str(&painter.dim(format!("{} {noun}", users.len())));
    out.push('\n');
    out
}

/// One user as aligned `field  value` lines.
pub fn user_details(user: &User, painter: Painter) -> String {
    let fields = [
        ("userid", painter.id(clean(&user.userid))),
        ("name", painter.bold(clean(&user.name))),
        ("email", clean(&user.email).into_owned()),
        ("createdAt", painter.dim(clean(&user.created_at))),
        ("updatedAt", painter.dim(clean(&user.updated_at))),
    ];
    fields
        .iter()
        .map(|(label, value)| format!("  {}  {value}\n", painter.dim(pad(label, 9))))
        .collect()
}

/// Pretty JSON followed by a newline.
pub fn to_json<T: serde::Serialize + ?Sized>(value: &T) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string_pretty(value)?))
}

/// Whether a person can answer prompts (stdin and stderr are terminals).
pub fn is_interactive() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

/// Asks for one line on stderr. An empty answer returns `default` (or an empty string).
pub fn prompt(painter: Painter, label: &str, default: Option<&str>) -> Result<String> {
    let mut stderr = io::stderr().lock();
    match default {
        Some(value) => write!(
            stderr,
            "{} {label} {}: ",
            painter.info("?"),
            painter.dim(format!("[{}]", clean(value)))
        )?,
        None => write!(stderr, "{} {label}: ", painter.info("?"))?,
    }
    stderr.flush()?;
    drop(stderr);
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line)? == 0 {
        eprintln!();
        bail!("input closed before an answer was given");
    }
    let answer = line.trim();
    Ok(if answer.is_empty() {
        default.unwrap_or_default().to_owned()
    } else {
        answer.to_owned()
    })
}

/// Asks until the answer is not empty.
pub fn prompt_required(painter: Painter, label: &str, default: Option<&str>) -> Result<String> {
    loop {
        let answer = prompt(painter, label, default)?;
        if !answer.is_empty() {
            return Ok(answer);
        }
        warn(painter, "a value is required");
    }
}

/// Asks a yes/no question; an empty answer returns `default`.
pub fn confirm(painter: Painter, question: &str, default: bool) -> Result<bool> {
    let choices = if default { "Y/n" } else { "y/N" };
    loop {
        let answer = prompt(
            painter,
            &format!("{question} {}", painter.dim(choices)),
            None,
        )?;
        match answer.to_ascii_lowercase().as_str() {
            "" => return Ok(default),
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => warn(painter, "answer y or n"),
        }
    }
}

/// Reads a password from the terminal without echoing it.
pub fn prompt_password(painter: Painter, label: &str) -> Result<String> {
    Ok(rpassword::prompt_password(format!(
        "{} {label}: ",
        painter.info("?")
    ))?)
}
