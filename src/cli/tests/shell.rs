//! Argument parsing, the interactive shell's line parser and completion, and terminal output.

mod common;

use clap::{CommandFactory, Parser};
use common::{OTHER_USERID, USERID, user};
use users_cli::cli::{Cli, Command, ConfigCommand};
use users_cli::config::OutputFormat;
use users_cli::error::{hint_of, hinted};
use users_cli::shell::{Parsed, ShellLine, completions, parse_line};
use users_cli::ui::{self, Painter};

#[test]
fn clap_definitions_are_valid() {
    Cli::command().debug_assert();
    ShellLine::command().debug_assert();
}

#[test]
fn command_line_parses_global_flags_anywhere() {
    let cli = Cli::try_parse_from(["users-cli", "list", "-o", "json", "--filter", "ada"]).unwrap();
    assert_eq!(cli.display.output, Some(OutputFormat::Json));
    assert!(
        matches!(cli.command, Some(Command::List(args)) if args.filter.as_deref() == Some("ada"))
    );

    let cli = Cli::try_parse_from(["users-cli", "rm", USERID, "-y"]).unwrap();
    assert!(
        matches!(cli.command, Some(Command::Delete(args)) if args.yes && args.userid == USERID)
    );

    let cli = Cli::try_parse_from(["users-cli"]).unwrap();
    assert!(cli.command.is_none());
}

#[test]
fn from_terraform_defaults_to_the_infrastructure_directory() {
    let cli = Cli::try_parse_from(["users-cli", "config", "init", "--from-terraform"]).unwrap();
    let Some(Command::Config(ConfigCommand::Init(args))) = cli.command else {
        panic!("expected config init");
    };
    assert_eq!(
        args.from_terraform.as_deref(),
        Some(std::path::Path::new("infrastructure"))
    );
}

#[test]
fn config_set_accepts_values_that_look_like_flags() {
    let cli =
        Cli::try_parse_from(["users-cli", "config", "set", "cognito.username", "-x"]).unwrap();
    assert!(matches!(
        cli.command,
        Some(Command::Config(ConfigCommand::Set { key, value })) if key == "cognito.username" && value == "-x"
    ));
}

#[test]
fn shell_builtins_and_blank_lines() {
    assert!(matches!(parse_line(""), Parsed::Empty));
    assert!(matches!(parse_line("   "), Parsed::Empty));
    assert!(matches!(parse_line("# just a comment"), Parsed::Empty));
    assert!(matches!(parse_line("exit"), Parsed::Exit));
    assert!(matches!(parse_line("quit"), Parsed::Exit));
    assert!(matches!(parse_line("clear"), Parsed::Clear));
    assert!(matches!(
        parse_line("create --name 'Ada"),
        Parsed::Invalid(_)
    ));
}

#[test]
fn shell_lines_parse_like_the_command_line() {
    let Parsed::Run(line) = parse_line("create --name 'Ada Lovelace' -e ada@example.com") else {
        panic!("expected a command");
    };
    let Command::Create(args) = line.command else {
        panic!("expected create");
    };
    assert_eq!(args.name.as_deref(), Some("Ada Lovelace"));
    assert_eq!(args.email.as_deref(), Some("ada@example.com"));

    let Parsed::Run(line) = parse_line("ls -o json") else {
        panic!("expected a command");
    };
    assert_eq!(line.display.output, Some(OutputFormat::Json));
    assert!(matches!(line.command, Command::List(_)));

    let Parsed::Run(line) = parse_line("--color never whoami") else {
        panic!("expected a command");
    };
    assert!(matches!(line.command, Command::Status));
}

#[test]
fn shell_reports_clap_errors_and_help() {
    let Parsed::Clap(err) = parse_line("frobnicate") else {
        panic!("expected a clap error");
    };
    assert_eq!(err.kind(), clap::error::ErrorKind::InvalidSubcommand);

    let Parsed::Clap(help) = parse_line("help") else {
        panic!("expected help");
    };
    assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
    assert!(help.to_string().contains("exit, quit"));
    assert!(
        help.to_string()
            .contains("Commands for the users-cli shell")
    );
    assert!(!help.to_string().contains("One line typed"));
    assert!(!help.to_string().contains("Start the interactive shell"));

    let Parsed::Clap(missing) = parse_line("get") else {
        panic!("expected a missing-argument error");
    };
    assert_eq!(
        missing.kind(),
        clap::error::ErrorKind::MissingRequiredArgument
    );
}

#[test]
fn completes_commands_flags_and_keys() {
    let (start, words) = completions("");
    assert_eq!(start, 0);
    for expected in ["list", "ls", "create", "config", "exit", "quit", "clear"] {
        assert!(
            words.iter().any(|word| word == expected),
            "{expected} in {words:?}"
        );
    }

    assert!(
        !words.iter().any(|word| word == "shell"),
        "shell is hidden in the shell"
    );
    assert_eq!(completions("li"), (0, vec!["list".to_owned()]));
    assert_eq!(
        completions("config "),
        (
            7,
            ["init", "path", "set", "show"].map(str::to_owned).to_vec()
        )
    );
    assert_eq!(
        completions("config set output."),
        (
            11,
            vec!["output.color".to_owned(), "output.format".to_owned()]
        )
    );
    assert_eq!(completions("list --f"), (5, vec!["--filter".to_owned()]));
    assert!(completions("delete abc --").1.contains(&"--yes".to_owned()));
    assert!(
        completions("config init --f")
            .1
            .contains(&"--from-terraform".to_owned())
    );
    assert_eq!(completions("list -o j"), (8, vec!["json".to_owned()]));
    assert!(completions("get ").1.is_empty());
}

#[test]
fn users_table_is_aligned_and_counted() {
    let users = [
        user(USERID, "Ada Lovelace", "ada@example.com"),
        user(OTHER_USERID, "Grace", "grace@example.com"),
    ];
    let table = ui::users_table(&users, Painter::PLAIN);
    let lines: Vec<&str> = table.lines().collect();
    assert_eq!(lines.len(), 4);
    assert!(lines[0].starts_with("USERID"));
    let email_column = lines[0].find("EMAIL").unwrap();
    assert_eq!(lines[1].find("ada@example.com"), Some(email_column));
    assert_eq!(lines[2].find("grace@example.com"), Some(email_column));
    assert_eq!(lines[3], "2 users");
    assert!(!table.contains('\u{1b}'), "no colors when plain");

    assert_eq!(ui::users_table(&[], Painter::PLAIN), "No users found.\n");
    let one = ui::users_table(&users[..1], Painter::PLAIN);
    assert!(one.ends_with("1 user\n"));
}

#[test]
fn api_text_cannot_inject_terminal_escapes() {
    let evil = user(USERID, "Ada\u{1b}[31m", "ada@example.com\n");
    let table = ui::users_table(std::slice::from_ref(&evil), Painter::PLAIN);
    assert!(!table.contains('\u{1b}'));
    let details = ui::user_details(&evil, Painter::PLAIN);
    assert!(!details.contains('\u{1b}'));
    assert!(details.contains("Ada\u{FFFD}[31m"));
    assert_eq!(ui::clean("plain"), "plain");
}

#[test]
fn colored_painter_adds_ansi_codes() {
    assert_eq!(Painter::PLAIN.success("ok"), "ok");
    assert!(Painter::COLORED.success("ok").contains('\u{1b}'));
    assert!(Painter::COLORED.is_enabled());
}

#[test]
fn json_output_uses_the_api_field_names() {
    let json = ui::to_json(&user(USERID, "Ada", "ada@example.com")).unwrap();
    assert!(json.contains("\"createdAt\""));
    assert!(json.ends_with("}\n"));
}

#[test]
fn hints_are_found_in_the_error_chain() {
    let err = hinted("not signed in", "run `login` first").context("listing users");
    assert_eq!(hint_of(&err), Some("run `login` first"));
    assert_eq!(hint_of(&anyhow::anyhow!("plain")), None);
}
