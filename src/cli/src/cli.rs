//! Command-line arguments (clap derive). The interactive shell parses each line with the same
//! [`Command`] enum, so every command works the same way in both modes.

use std::path::PathBuf;

use clap::builder::Styles;
use clap::builder::styling::AnsiColor;
use clap::{Args, Parser, Subcommand};
use clap_complete::Shell;

use crate::config::{ColorChoice, OutputFormat};

/// Colors for clap's help and error output.
pub const STYLES: Styles = Styles::styled()
    .header(AnsiColor::Green.on_default().bold())
    .usage(AnsiColor::Green.on_default().bold())
    .literal(AnsiColor::Cyan.on_default().bold())
    .placeholder(AnsiColor::Cyan.on_default())
    .valid(AnsiColor::Green.on_default())
    .invalid(AnsiColor::Yellow.on_default().bold())
    .error(AnsiColor::Red.on_default().bold());

const EXAMPLES: &str = "\
Examples:
  users-cli config init --from-terraform infrastructure
  users-cli login --username you@example.com
  users-cli create --name 'Ada Lovelace' --email ada@example.com
  users-cli list --filter ada
  users-cli list -o json | jq '.[].email'
  users-cli                      (no command in a terminal: start the interactive shell)";

/// Interactive client for the Users Service API.
#[derive(Debug, Parser)]
#[command(
    name = "users-cli",
    version,
    about,
    long_about = "Interactive client for the Users Service API: sign in with Cognito, then list, \
                  read, create, update, and delete users. Settings live in a TOML file \
                  (see `users-cli config path`).",
    after_help = EXAMPLES,
    styles = STYLES,
    propagate_version = true
)]
pub struct Cli {
    /// Configuration file (TOML)
    #[arg(
        long,
        short = 'c',
        global = true,
        env = "USERS_CLI_CONFIG",
        value_name = "FILE"
    )]
    pub config: Option<PathBuf>,

    #[command(flatten)]
    pub display: DisplayArgs,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Output options shared by every command.
#[derive(Clone, Debug, Default, Args)]
pub struct DisplayArgs {
    /// Output format [default: output.format from the config file, else table]
    #[arg(long, short = 'o', global = true, value_enum, value_name = "FORMAT")]
    pub output: Option<OutputFormat>,

    /// When to use colors [default: output.color from the config file, else auto]
    #[arg(long, global = true, value_enum, value_name = "WHEN")]
    pub color: Option<ColorChoice>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Sign in with your email address and password (Cognito)
    Login(LoginArgs),
    /// Revoke the saved session and delete its tokens
    Logout,
    /// Show the configuration, the API's reachability, and the session
    #[command(visible_alias = "whoami")]
    Status,
    /// List users
    #[command(visible_alias = "ls")]
    List(ListArgs),
    /// Show one user
    #[command(visible_alias = "show")]
    Get(UserIdArg),
    /// Create a user (asks for missing fields in a terminal)
    #[command(visible_alias = "add")]
    Create(CreateArgs),
    /// Change a user's name or email (asks for new values when none are given)
    #[command(visible_alias = "edit")]
    Update(UpdateArgs),
    /// Delete a user (asks for confirmation unless --yes is given)
    #[command(visible_alias = "rm")]
    Delete(DeleteArgs),
    /// Create, show, or change the configuration file
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Start the interactive shell
    Shell,
    /// Print a shell completion script, for example `users-cli completions bash`
    Completions {
        #[arg(value_enum)]
        shell: Shell,
    },
}

#[derive(Clone, Debug, Default, Args)]
pub struct LoginArgs {
    /// Email address to sign in with [default: cognito.username from the config file]
    #[arg(long, short = 'u', value_name = "EMAIL")]
    pub username: Option<String>,

    /// Read the password from the first line of stdin instead of prompting
    #[arg(long)]
    pub password_stdin: bool,
}

#[derive(Clone, Debug, Default, Args)]
pub struct ListArgs {
    /// Show only users whose name or email contains TEXT (case-insensitive)
    #[arg(long, short = 'f', value_name = "TEXT")]
    pub filter: Option<String>,
}

#[derive(Clone, Debug, Args)]
pub struct UserIdArg {
    /// The user's ID (a UUID)
    pub userid: String,
}

#[derive(Clone, Debug, Default, Args)]
pub struct CreateArgs {
    /// Full name
    #[arg(long, short = 'n')]
    pub name: Option<String>,

    /// Email address (must be unique)
    #[arg(long, short = 'e')]
    pub email: Option<String>,
}

#[derive(Clone, Debug, Args)]
pub struct UpdateArgs {
    /// The user's ID (a UUID)
    pub userid: String,

    /// New full name
    #[arg(long, short = 'n')]
    pub name: Option<String>,

    /// New email address
    #[arg(long, short = 'e')]
    pub email: Option<String>,
}

#[derive(Clone, Debug, Args)]
pub struct DeleteArgs {
    /// The user's ID (a UUID)
    pub userid: String,

    /// Delete without asking for confirmation
    #[arg(long, short = 'y')]
    pub yes: bool,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Write the configuration file from Terraform outputs, flags, or prompts
    Init(InitArgs),
    /// Print the configuration in effect
    Show,
    /// Print the paths of the configuration, session, and history files
    Path,
    /// Set one key, for example `config set output.format json` (an empty value clears it)
    Set {
        /// Key such as api.url, cognito.username, output.format, or output.color
        key: String,
        /// New value
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
}

#[derive(Clone, Debug, Default, Args)]
pub struct InitArgs {
    /// Read api_url, cognito_app_client_id, and cognito_user_pool_id from `terraform output`
    /// in DIR (default: infrastructure). This reads Terraform state and changes nothing
    #[arg(
        long,
        value_name = "DIR",
        num_args = 0..=1,
        default_missing_value = "infrastructure"
    )]
    pub from_terraform: Option<PathBuf>,

    /// Base URL of the API stage
    #[arg(long, value_name = "URL")]
    pub api_url: Option<String>,

    /// Cognito app client ID
    #[arg(long, value_name = "ID")]
    pub client_id: Option<String>,

    /// Cognito user pool ID
    #[arg(long, value_name = "ID")]
    pub user_pool_id: Option<String>,

    /// Default email address for `login`
    #[arg(long, value_name = "EMAIL")]
    pub username: Option<String>,

    /// Replace an existing configuration file
    #[arg(long, short = 'f')]
    pub force: bool,
}
