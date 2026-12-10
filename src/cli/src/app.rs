//! Runs commands: loads the configuration and the session, calls Cognito and the API, and prints
//! the results. The command-line entry point is [`main`]; the interactive shell
//! ([`crate::shell`]) drives the same [`App`] one line at a time.

use std::io::{self, BufRead, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use clap::CommandFactory;
use clap_complete::Shell;
use owo_colors::Stream;
use serde::Serialize;

use crate::api::{ApiError, NewUser, User, UserChanges, UsersApi};
use crate::auth::{AuthError, Authenticator, SignIn};
use crate::cli::{
    Cli, Command, ConfigCommand, CreateArgs, DeleteArgs, DisplayArgs, InitArgs, ListArgs,
    LoginArgs, UpdateArgs,
};
use crate::config::{self, BaseDirs, Config, OutputFormat, Paths};
use crate::error::hinted;
use crate::session::{self, Session, format_duration};
use crate::ui::{self, Painter};

/// Exit code for usage errors (the same code clap uses).
const USAGE_EXIT_CODE: u8 = 2;

/// Runs one parsed command line and returns the process exit code.
pub async fn main(cli: Cli) -> ExitCode {
    let Cli {
        config,
        display,
        command,
    } = cli;

    // Completion scripts need no configuration, so they work before `config init`.
    if let Some(Command::Completions { shell }) = &command {
        return match print_completions(*shell) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                let painter =
                    Painter::for_stream(display.color.unwrap_or_default(), Stream::Stderr);
                ui::print_error(painter, &err);
                ExitCode::FAILURE
            }
        };
    }

    // These commands must work even when the configuration file is invalid, so a broken file
    // can be inspected and replaced.
    let tolerate_invalid = matches!(
        command,
        Some(Command::Config(
            ConfigCommand::Path | ConfigCommand::Init(_)
        ))
    );
    let early_painter = Painter::for_stream(display.color.unwrap_or_default(), Stream::Stderr);
    let mut app = match App::load(BaseDirs::from_env(), config, display, tolerate_invalid) {
        Ok(app) => app,
        Err(err) => {
            ui::print_error(early_painter, &err);
            return ExitCode::FAILURE;
        }
    };

    let result = match command {
        Some(Command::Shell) => crate::shell::run(&mut app).await,
        Some(command) => app.execute(command).await,
        None if app.interactive => crate::shell::run(&mut app).await,
        None => {
            eprintln!("{}", Cli::command().render_help().ansi());
            return ExitCode::from(USAGE_EXIT_CODE);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            ui::print_error(app.output.err, &err);
            ExitCode::FAILURE
        }
    }
}

/// The output format and the painters for stdout and stderr.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Output {
    pub format: OutputFormat,
    /// Colors for data on stdout.
    pub out: Painter,
    /// Colors for messages, prompts, and errors on stderr.
    pub err: Painter,
}

impl Output {
    /// Plain tables without colors (tests and pipes).
    pub const PLAIN: Self = Self {
        format: OutputFormat::Table,
        out: Painter::PLAIN,
        err: Painter::PLAIN,
    };

    /// Command-line flags win over the configuration file.
    pub fn resolve(config: &Config, display: &DisplayArgs) -> Self {
        let color = display.color.unwrap_or(config.output.color);
        Self {
            format: display.output.unwrap_or(config.output.format),
            out: Painter::for_stream(color, Stream::Stdout),
            err: Painter::for_stream(color, Stream::Stderr),
        }
    }
}

/// What `status` found, also printed as JSON with `-o json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusReport {
    pub config_file: PathBuf,
    pub config_file_exists: bool,
    pub api_url: Option<String>,
    pub api: Option<ApiStatus>,
    pub client_id: Option<String>,
    pub user_pool_id: Option<String>,
    pub session_file: PathBuf,
    pub session: Option<SessionStatus>,
    /// Set when the session file exists but can't be read.
    pub session_error: Option<String>,
}

/// The result of the unauthenticated `OPTIONS /users` check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiStatus {
    pub reachable: bool,
    pub http_status: Option<u16>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

/// The saved session, without its tokens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatus {
    pub username: String,
    pub client_id: String,
    /// Seconds since the Unix epoch.
    pub expires_at: u64,
    pub expires_in_secs: u64,
    pub expired: bool,
    pub can_refresh: bool,
    /// Whether the session belongs to the configured app client.
    pub matches_config: bool,
}

/// The configuration, the files, and the (lazily built) API and Cognito clients.
pub struct App {
    config: Config,
    paths: Paths,
    dirs: BaseDirs,
    /// Display flags from the command line; each shell line can override them.
    base_display: DisplayArgs,
    output: Output,
    /// Whether prompts can be shown (stdin and stderr are terminals).
    interactive: bool,
    api: Option<UsersApi>,
    auth: Option<Authenticator>,
}

impl App {
    /// Reads the configuration file (`config_file`, or the XDG default).
    ///
    /// With `tolerate_invalid`, an unreadable or invalid file is reported as a warning and the
    /// defaults are used instead.
    pub fn load(
        dirs: BaseDirs,
        config_file: Option<PathBuf>,
        display: DisplayArgs,
        tolerate_invalid: bool,
    ) -> Result<Self> {
        let config_file = match config_file {
            Some(path) => dirs.expand(&path),
            None => dirs.config_file()?,
        };
        let config = match Config::load(&config_file) {
            Ok(config) => config.unwrap_or_default(),
            Err(err) if tolerate_invalid => {
                let painter = Output::resolve(&Config::default(), &display).err;
                ui::warn(painter, format!("{err:#}; using defaults"));
                Config::default()
            }
            Err(err) => {
                return Err(err.context(format!(
                    "fix the file, or replace it with `config init --force` (path: {})",
                    config_file.display()
                )));
            }
        };
        let paths = Paths::new(&dirs, config_file, &config)?;
        let mut app = Self::new(config, paths, dirs);
        app.base_display = display;
        app.output = Output::resolve(&app.config, &app.base_display);
        app.interactive = ui::is_interactive();
        Ok(app)
    }

    /// An app with plain output that never prompts. Tests use this with injected clients.
    pub fn new(config: Config, paths: Paths, dirs: BaseDirs) -> Self {
        Self {
            config,
            paths,
            dirs,
            base_display: DisplayArgs::default(),
            output: Output::PLAIN,
            interactive: false,
            api: None,
            auth: None,
        }
    }

    /// Uses this API client instead of one built from `api.url`.
    pub fn with_api(mut self, api: UsersApi) -> Self {
        self.api = Some(api);
        self
    }

    /// Uses this Cognito client instead of one built from the default AWS configuration.
    pub fn with_authenticator(mut self, auth: Authenticator) -> Self {
        self.auth = Some(auth);
        self
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn output(&self) -> Output {
        self.output
    }

    pub fn is_interactive(&self) -> bool {
        self.interactive
    }

    /// Applies one shell line's `--output` and `--color` on top of the command-line flags.
    pub fn apply_line_display(&mut self, line: &DisplayArgs) {
        let merged = DisplayArgs {
            output: line.output.or(self.base_display.output),
            color: line.color.or(self.base_display.color),
        };
        self.output = Output::resolve(&self.config, &merged);
    }

    /// Runs one command. `shell` and `completions` are handled by the caller on the command
    /// line; inside the shell, `shell` only prints a note.
    pub async fn execute(&mut self, command: Command) -> Result<()> {
        let err = self.output.err;
        match command {
            Command::Login(args) => self.cmd_login(args).await,
            Command::Logout => self.cmd_logout().await,
            Command::Status => {
                let report = self.status().await;
                match self.output.format {
                    OutputFormat::Json => write_stdout(&ui::to_json(&report)?),
                    OutputFormat::Table => write_stdout(&status_text(&report, self.output.out)),
                }
            }
            Command::List(args) => {
                let users = self.list(&args).await?;
                self.print_users(&users)
            }
            Command::Get(arg) => {
                let user = self.get(&arg.userid).await?;
                self.print_user(&user)
            }
            Command::Create(args) => {
                let user = self.create(args).await?;
                ui::success(
                    err,
                    format!("Created user {}", err.id(ui::clean(&user.userid))),
                );
                self.print_user(&user)
            }
            Command::Update(args) => match self.update(args).await? {
                Some(user) => {
                    ui::success(
                        err,
                        format!("Updated user {}", err.id(ui::clean(&user.userid))),
                    );
                    self.print_user(&user)
                }
                None => {
                    ui::note(err, "Nothing to change.");
                    Ok(())
                }
            },
            Command::Delete(args) => {
                let userid = args.userid.trim().to_owned();
                if self.delete(args).await? {
                    ui::success(err, format!("Deleted user {}", err.id(ui::clean(&userid))));
                    if self.output.format == OutputFormat::Json {
                        write_stdout(&ui::to_json(&serde_json::json!({
                            "userid": userid,
                            "deleted": true,
                        }))?)?;
                    }
                } else {
                    ui::note(err, "Kept the user.");
                }
                Ok(())
            }
            Command::Config(command) => self.cmd_config(command),
            Command::Shell => {
                ui::note(err, "Already in the interactive shell.");
                Ok(())
            }
            Command::Completions { shell } => print_completions(shell),
        }
    }

    // ---------------------------------------------------------------------------------------
    // Sign-in and the session
    // ---------------------------------------------------------------------------------------

    async fn cmd_login(&mut self, args: LoginArgs) -> Result<()> {
        let err = self.output.err;
        self.config.client_id()?;
        let username = match args
            .username
            .or_else(|| self.config.cognito.username.clone())
        {
            Some(username) => username,
            None if self.interactive => ui::prompt_required(err, "Email", None)?,
            None => {
                return Err(hinted(
                    "no email address given",
                    "pass --username <EMAIL> or run `config set cognito.username <EMAIL>`",
                ));
            }
        };
        let username = username.trim().to_owned();
        let password = if args.password_stdin {
            read_password(io::stdin().lock())?
        } else if self.interactive {
            ui::prompt_password(err, &format!("Password for {}", ui::clean(&username)))?
        } else {
            return Err(hinted(
                "cannot prompt for a password: stdin is not a terminal",
                "pipe the password in with --password-stdin",
            ));
        };
        let session = self.sign_in(&username, &password).await?;
        ui::success(
            err,
            format!(
                "Signed in as {} (access token valid for {})",
                err.bold(ui::clean(&session.username)),
                format_duration(session.remaining(session::now_unix()))
            ),
        );
        Ok(())
    }

    /// Signs in, answers the new-password challenge in a terminal, and saves the session.
    pub async fn sign_in(&mut self, username: &str, password: &str) -> Result<Session> {
        if username.is_empty() {
            return Err(anyhow!("the email address must not be empty"));
        }
        if password.is_empty() {
            return Err(anyhow!("the password must not be empty"));
        }
        let client_id = self.config.client_id()?.to_owned();
        let auth = self.authenticator().await?;
        let tokens = match auth
            .sign_in(username, password)
            .await
            .map_err(AuthError::into_cli_error)?
        {
            SignIn::Complete(tokens) => tokens,
            SignIn::NewPasswordRequired { session } => {
                if !self.interactive {
                    return Err(hinted(
                        "this user still has a temporary password and must choose a new one",
                        "run `login` in a terminal to choose it",
                    ));
                }
                let err = self.output.err;
                ui::note(
                    err,
                    "This account has a temporary password. Choose a new one.",
                );
                let new_password = prompt_new_password(err)?;
                auth.set_new_password(username, &new_password, &session)
                    .await
                    .map_err(AuthError::into_cli_error)?
            }
            SignIn::UnsupportedChallenge(challenge) => {
                return Err(hinted(
                    format!(
                        "Cognito asked for a sign-in step this CLI doesn't support: {challenge}"
                    ),
                    "sign in with the AWS CLI instead, or ask an administrator",
                ));
            }
        };
        let session = Session::new(username, &client_id, tokens, session::now_unix());
        session.save(&self.paths.session)?;
        Ok(session)
    }

    async fn cmd_logout(&mut self) -> Result<()> {
        let err = self.output.err;
        let path = self.paths.session.clone();
        let session = match Session::load(&path) {
            Ok(Some(session)) => session,
            Ok(None) => {
                ui::note(err, "Not signed in.");
                return Ok(());
            }
            Err(load_err) => {
                Session::remove(&path)?;
                ui::warn(err, format!("{load_err}; removed it"));
                return Ok(());
            }
        };
        if let Some(refresh_token) = &session.refresh_token {
            match self.revoke(&session.client_id, refresh_token).await {
                Ok(()) => {}
                Err(revoke_err) => ui::warn(
                    err,
                    format!("could not revoke the tokens ({revoke_err:#}); deleting them anyway"),
                ),
            }
        }
        Session::remove(&path)?;
        ui::success(
            err,
            format!("Signed out {}", err.bold(ui::clean(&session.username))),
        );
        Ok(())
    }

    async fn revoke(&mut self, client_id: &str, refresh_token: &str) -> Result<()> {
        // The session may come from another app client than the configured one.
        let auth = if self.config.cognito.client_id.as_deref() == Some(client_id) {
            self.authenticator().await?
        } else {
            Authenticator::from_env(client_id, self.config.cognito.user_pool_id.as_deref()).await?
        };
        auth.revoke(refresh_token)
            .await
            .map_err(anyhow::Error::from)
    }

    /// A valid access token, refreshed first when it expires soon (or always, with `force`).
    async fn access_token(&mut self, force_refresh: bool) -> Result<String> {
        let client_id = self.config.client_id()?.to_owned();
        let mut session = Session::load(&self.paths.session)?
            .ok_or_else(|| hinted("not signed in", "run `login` first"))?;
        if session.client_id != client_id {
            return Err(hinted(
                "the saved session belongs to a different Cognito app client",
                "run `login` to sign in to the configured one",
            ));
        }
        let now = session::now_unix();
        if !force_refresh && !session.needs_refresh(now) {
            return Ok(session.access_token);
        }
        if session.refresh_token.is_none() {
            return if force_refresh || session.is_expired(now) {
                Err(AuthError::SessionExpired.into_cli_error())
            } else {
                Ok(session.access_token)
            };
        }
        let auth = self.authenticator().await?;
        if ensure_fresh(&mut session, &auth, now, force_refresh)
            .await
            .map_err(AuthError::into_cli_error)?
        {
            session.save(&self.paths.session)?;
        }
        Ok(session.access_token)
    }

    /// Calls the API with the session's access token. A `401` refreshes the token and retries
    /// once, which covers a token that expired between the check and the call.
    async fn call<T>(
        &mut self,
        op: impl AsyncFn(&UsersApi, &str) -> Result<T, ApiError>,
    ) -> Result<T> {
        let api = self.api()?;
        let token = self.access_token(false).await?;
        match op(&api, &token).await {
            Err(ApiError::Unauthorized) => match self.access_token(true).await {
                Ok(token) => op(&api, &token).await.map_err(ApiError::into_cli_error),
                Err(_) => Err(ApiError::Unauthorized.into_cli_error()),
            },
            result => result.map_err(ApiError::into_cli_error),
        }
    }

    fn api(&mut self) -> Result<UsersApi> {
        if let Some(api) = &self.api {
            return Ok(api.clone());
        }
        let api = UsersApi::new(
            self.config.api_url()?,
            Duration::from_secs(self.config.api.timeout_secs),
        )?;
        self.api = Some(api.clone());
        Ok(api)
    }

    async fn authenticator(&mut self) -> Result<Authenticator> {
        if let Some(auth) = &self.auth {
            return Ok(auth.clone());
        }
        let client_id = self.config.client_id()?.to_owned();
        let auth = Authenticator::from_env(&client_id, self.config.cognito.user_pool_id.as_deref())
            .await?;
        self.auth = Some(auth.clone());
        Ok(auth)
    }

    // ---------------------------------------------------------------------------------------
    // Status
    // ---------------------------------------------------------------------------------------

    /// Checks the configuration, the API, and the session. Never refreshes or changes anything.
    pub async fn status(&mut self) -> StatusReport {
        let api = match self.config.api.url.clone() {
            Some(_) => Some(match self.api() {
                Ok(api) => match api.ping().await {
                    Ok((status, elapsed)) => ApiStatus {
                        reachable: true,
                        http_status: Some(status.as_u16()),
                        latency_ms: Some(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)),
                        error: None,
                    },
                    Err(err) => ApiStatus {
                        reachable: false,
                        http_status: None,
                        latency_ms: None,
                        error: Some(err.to_string()),
                    },
                },
                Err(err) => ApiStatus {
                    reachable: false,
                    http_status: None,
                    latency_ms: None,
                    error: Some(format!("{err:#}")),
                },
            }),
            None => None,
        };
        let now = session::now_unix();
        let (session, session_error) = match Session::load(&self.paths.session) {
            Ok(session) => (
                session.map(|session| SessionStatus {
                    matches_config: self.config.cognito.client_id.as_deref()
                        == Some(session.client_id.as_str()),
                    expires_in_secs: session.remaining(now).as_secs(),
                    expired: session.is_expired(now),
                    can_refresh: session.refresh_token.is_some(),
                    expires_at: session.expires_at,
                    username: session.username,
                    client_id: session.client_id,
                }),
                None,
            ),
            Err(err) => (None, Some(err.to_string())),
        };
        StatusReport {
            config_file: self.paths.config.clone(),
            config_file_exists: self.paths.config.exists(),
            api_url: self.config.api.url.clone(),
            api,
            client_id: self.config.cognito.client_id.clone(),
            user_pool_id: self.config.cognito.user_pool_id.clone(),
            session_file: self.paths.session.clone(),
            session,
            session_error,
        }
    }

    // ---------------------------------------------------------------------------------------
    // Users
    // ---------------------------------------------------------------------------------------

    /// All users (filtered when `--filter` is given), sorted by name.
    pub async fn list(&mut self, args: &ListArgs) -> Result<Vec<User>> {
        let users = self
            .call(async |api: &UsersApi, token: &str| api.list(token).await)
            .await?;
        let mut users = match &args.filter {
            Some(text) => filter_users(users, text),
            None => users,
        };
        sort_users(&mut users);
        Ok(users)
    }

    pub async fn get(&mut self, userid: &str) -> Result<User> {
        let userid = checked_userid(userid)?;
        self.call(async |api: &UsersApi, token: &str| api.get(token, userid).await)
            .await
    }

    /// Creates a user, asking for missing fields in a terminal.
    pub async fn create(&mut self, args: CreateArgs) -> Result<User> {
        let name = self.value_or_prompt(args.name, "Name", "--name")?;
        let email = self.value_or_prompt(args.email, "Email", "--email")?;
        let user = NewUser { name, email };
        self.call(async |api: &UsersApi, token: &str| api.create(token, &user).await)
            .await
    }

    /// Changes a user's name or email. Without flags, a terminal asks for new values (showing
    /// the current ones); returns `None` when nothing changes.
    pub async fn update(&mut self, args: UpdateArgs) -> Result<Option<User>> {
        let userid = checked_userid(&args.userid)?.to_owned();
        let mut changes = UserChanges {
            name: args.name.map(|name| name.trim().to_owned()),
            email: args.email.map(|email| email.trim().to_owned()),
        };
        if changes.is_empty() {
            if !self.interactive {
                return Err(hinted("nothing to update", "pass --name and/or --email"));
            }
            let err = self.output.err;
            let current = self.get(&userid).await?;
            ui::note(err, "Press Enter to keep a value.");
            let name = ui::prompt_required(err, "Name", Some(&current.name))?;
            let email = ui::prompt_required(err, "Email", Some(&current.email))?;
            changes = changes_between(&current, &name, &email);
            if changes.is_empty() {
                return Ok(None);
            }
        }
        let user = self
            .call(async |api: &UsersApi, token: &str| api.update(token, &userid, &changes).await)
            .await?;
        Ok(Some(user))
    }

    /// Deletes a user after confirmation (or with `--yes`). Returns whether it was deleted.
    pub async fn delete(&mut self, args: DeleteArgs) -> Result<bool> {
        let userid = checked_userid(&args.userid)?.to_owned();
        if !args.yes {
            if !self.interactive {
                return Err(hinted(
                    "refusing to delete without confirmation",
                    "pass --yes to delete without asking",
                ));
            }
            let err = self.output.err;
            let user = self.get(&userid).await?;
            let question = format!(
                "Delete {} <{}> ({})?",
                err.bold(ui::clean(&user.name)),
                ui::clean(&user.email),
                err.id(ui::clean(&user.userid))
            );
            if !ui::confirm(err, &question, false)? {
                return Ok(false);
            }
        }
        self.call(async |api: &UsersApi, token: &str| api.delete(token, &userid).await)
            .await?;
        Ok(true)
    }

    fn value_or_prompt(&self, value: Option<String>, label: &str, flag: &str) -> Result<String> {
        match value {
            Some(value) => Ok(value.trim().to_owned()),
            None if self.interactive => ui::prompt_required(self.output.err, label, None),
            None => Err(hinted(
                format!("missing {}", label.to_lowercase()),
                format!("pass {flag} <VALUE>"),
            )),
        }
    }

    fn print_users(&self, users: &[User]) -> Result<()> {
        match self.output.format {
            OutputFormat::Json => write_stdout(&ui::to_json(users)?),
            OutputFormat::Table => write_stdout(&ui::users_table(users, self.output.out)),
        }
    }

    fn print_user(&self, user: &User) -> Result<()> {
        match self.output.format {
            OutputFormat::Json => write_stdout(&ui::to_json(user)?),
            OutputFormat::Table => write_stdout(&ui::user_details(user, self.output.out)),
        }
    }

    // ---------------------------------------------------------------------------------------
    // Configuration
    // ---------------------------------------------------------------------------------------

    fn cmd_config(&mut self, command: ConfigCommand) -> Result<()> {
        let err = self.output.err;
        match command {
            ConfigCommand::Init(args) => {
                let path = self.paths.config.clone();
                self.init_config(args)?;
                ui::success(err, format!("Wrote {}", path.display()));
                if Session::load(&self.paths.session).ok().flatten().is_none() {
                    ui::note(err, "Next: users-cli login");
                }
                Ok(())
            }
            ConfigCommand::Show => {
                if !self.paths.config.exists() {
                    ui::note(
                        err,
                        format!(
                            "No configuration file at {}; showing the defaults.",
                            self.paths.config.display()
                        ),
                    );
                }
                match self.output.format {
                    OutputFormat::Json => write_stdout(&ui::to_json(&self.config)?),
                    OutputFormat::Table => write_stdout(&self.config.to_toml()?),
                }
            }
            ConfigCommand::Path => {
                let paths = &self.paths;
                match self.output.format {
                    OutputFormat::Json => write_stdout(&ui::to_json(&serde_json::json!({
                        "config": paths.config,
                        "configExists": paths.config.exists(),
                        "session": paths.session,
                        "history": paths.history,
                    }))?),
                    OutputFormat::Table => {
                        let out = self.output.out;
                        let exists = |path: &Path| {
                            if path.exists() {
                                String::new()
                            } else {
                                format!(" {}", out.dim("(not created yet)"))
                            }
                        };
                        write_stdout(&format!(
                            "config   {}{}\nsession  {}{}\nhistory  {}{}\n",
                            paths.config.display(),
                            exists(&paths.config),
                            paths.session.display(),
                            exists(&paths.session),
                            paths.history.display(),
                            exists(&paths.history),
                        ))
                    }
                }
            }
            ConfigCommand::Set { key, value } => {
                let cleared = value.trim().is_empty();
                self.set_config(&key, &value)?;
                if cleared {
                    ui::success(err, format!("Cleared {key}"));
                } else {
                    ui::success(err, format!("Set {key} = {}", value.trim()));
                }
                Ok(())
            }
        }
    }

    /// Writes the configuration file from Terraform outputs, flags, and (in a terminal) prompts.
    pub fn init_config(&mut self, args: InitArgs) -> Result<Config> {
        let err = self.output.err;
        let path = self.paths.config.clone();
        if path.exists() && !args.force {
            let replace = self.interactive
                && ui::confirm(
                    err,
                    &format!("{} already exists. Replace it?", path.display()),
                    false,
                )?;
            if !replace {
                return Err(hinted(
                    format!("{} already exists", path.display()),
                    "pass --force to replace it, or change single keys with `config set`",
                ));
            }
        }
        // Start from the current values, so output preferences survive a re-init.
        let mut config = self.config.clone();
        if let Some(dir) = &args.from_terraform {
            let stack = config::read_terraform_outputs(dir)?;
            config.apply_stack(&stack);
            ui::note(
                err,
                format!("Read the Terraform outputs in {}", dir.display()),
            );
        }
        if let Some(url) = args.api_url {
            config.api.url = Some(url.trim().to_owned());
        }
        if let Some(id) = args.client_id {
            config.cognito.client_id = Some(id.trim().to_owned());
        }
        if let Some(pool) = args.user_pool_id {
            config.cognito.user_pool_id = Some(pool.trim().to_owned());
        }
        if let Some(username) = args.username {
            config.cognito.username = Some(username.trim().to_owned());
        }
        if self.interactive {
            if config.api.url.is_none() {
                config.api.url = Some(ui::prompt_required(err, "API URL (api_url output)", None)?);
            }
            if config.cognito.client_id.is_none() {
                config.cognito.client_id = Some(ui::prompt_required(
                    err,
                    "Cognito app client ID (cognito_app_client_id output)",
                    None,
                )?);
            }
        }
        if config.api.url.is_none() || config.cognito.client_id.is_none() {
            return Err(hinted(
                "the API URL and the Cognito app client ID are required",
                "pass --from-terraform [DIR], or --api-url and --client-id",
            ));
        }
        self.save_config(config.clone())?;
        Ok(config)
    }

    /// Changes one key and saves the file.
    pub fn set_config(&mut self, key: &str, value: &str) -> Result<()> {
        let mut config = self.config.clone();
        config.set(key, value)?;
        self.save_config(config)
    }

    /// Saves and switches to a new configuration. The session path is recomputed only when
    /// `session` changed, and before writing, so a failure leaves the file as it was. Clients
    /// built from old values are dropped.
    fn save_config(&mut self, config: Config) -> Result<()> {
        let paths = if config.session == self.config.session {
            self.paths.clone()
        } else {
            Paths::new(&self.dirs, self.paths.config.clone(), &config)?
        };
        config.save(&paths.config)?;
        if config.api != self.config.api {
            self.api = None;
        }
        if config.cognito.client_id != self.config.cognito.client_id
            || config.cognito.user_pool_id != self.config.cognito.user_pool_id
        {
            self.auth = None;
        }
        self.config = config;
        self.paths = paths;
        self.output = Output::resolve(&self.config, &self.base_display);
        Ok(())
    }
}

/// Refreshes `session` when its access token expires within
/// [`session::REFRESH_MARGIN_SECS`] (or always, with `force`). Returns whether the tokens
/// changed.
pub async fn ensure_fresh(
    session: &mut Session,
    auth: &Authenticator,
    now: u64,
    force: bool,
) -> Result<bool, AuthError> {
    if !force && !session.needs_refresh(now) {
        return Ok(false);
    }
    let Some(refresh_token) = session.refresh_token.clone() else {
        return if force || session.is_expired(now) {
            Err(AuthError::SessionExpired)
        } else {
            Ok(false)
        };
    };
    let tokens = auth.refresh(&refresh_token).await?;
    session.apply_refresh(tokens, now);
    Ok(true)
}

/// Users whose name or email contains `text`, ignoring case.
pub fn filter_users(users: Vec<User>, text: &str) -> Vec<User> {
    let needle = text.trim().to_lowercase();
    users
        .into_iter()
        .filter(|user| {
            user.name.to_lowercase().contains(&needle)
                || user.email.to_lowercase().contains(&needle)
        })
        .collect()
}

/// Sorts by name (ignoring case), then email, then ID, so the order is stable.
pub fn sort_users(users: &mut [User]) {
    users.sort_by_cached_key(|user| {
        (
            user.name.to_lowercase(),
            user.email.to_lowercase(),
            user.userid.clone(),
        )
    });
}

/// The fields that differ from `current`. Emails compare without case, as the API lowercases
/// them.
pub fn changes_between(current: &User, name: &str, email: &str) -> UserChanges {
    let (name, email) = (name.trim(), email.trim());
    UserChanges {
        name: (name != current.name).then(|| name.to_owned()),
        email: (!email.eq_ignore_ascii_case(&current.email)).then(|| email.to_owned()),
    }
}

/// A trimmed, non-empty user ID.
pub fn checked_userid(userid: &str) -> Result<&str> {
    let userid = userid.trim();
    if userid.is_empty() {
        return Err(anyhow!("the user ID must not be empty"));
    }
    Ok(userid)
}

/// The first line of `reader`, without its line ending (other whitespace is kept, because it
/// may be part of the password).
pub fn read_password(mut reader: impl BufRead) -> Result<String> {
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .context("could not read the password from stdin")?;
    let password = line.trim_end_matches(['\n', '\r']).to_owned();
    if password.is_empty() {
        return Err(anyhow!("no password on stdin"));
    }
    Ok(password)
}

fn prompt_new_password(painter: Painter) -> Result<String> {
    loop {
        let first = ui::prompt_password(painter, "New password")?;
        if first.is_empty() {
            ui::warn(painter, "a password is required");
            continue;
        }
        let second = ui::prompt_password(painter, "Repeat the new password")?;
        if first == second {
            return Ok(first);
        }
        ui::warn(painter, "the passwords don't match; try again");
    }
}

/// `status` as aligned lines.
pub fn status_text(report: &StatusReport, painter: Painter) -> String {
    let label = |text: &str| painter.dim(format!("{text:<9}"));
    let not_configured = painter.warning("not configured");
    let mut out = String::new();

    let config_note = if report.config_file_exists {
        String::new()
    } else {
        format!(" {}", painter.warning("(missing: run `config init`)"))
    };
    out.push_str(&format!(
        "{} {}{config_note}\n",
        label("config"),
        report.config_file.display()
    ));

    let api = match (&report.api_url, &report.api) {
        (Some(url), Some(status)) if status.reachable => format!(
            "{} {}",
            ui::clean(url),
            painter.success(format!(
                "reachable (HTTP {}, {} ms)",
                status.http_status.unwrap_or_default(),
                status.latency_ms.unwrap_or_default()
            ))
        ),
        (Some(url), Some(status)) => format!(
            "{} {}",
            ui::clean(url),
            painter.error(format!(
                "unreachable: {}",
                status.error.as_deref().unwrap_or("unknown error")
            ))
        ),
        (Some(url), None) => ui::clean(url).into_owned(),
        (None, _) => not_configured.clone(),
    };
    out.push_str(&format!("{} {api}\n", label("api")));

    let cognito = match (&report.client_id, &report.user_pool_id) {
        (Some(client), Some(pool)) => format!(
            "client {} {} pool {}",
            painter.id(ui::clean(client)),
            painter.dim("·"),
            painter.id(ui::clean(pool))
        ),
        (Some(client), None) => format!("client {}", painter.id(ui::clean(client))),
        (None, _) => not_configured,
    };
    out.push_str(&format!("{} {cognito}\n", label("cognito")));

    let session = match (&report.session, &report.session_error) {
        (_, Some(error)) => painter.error(error),
        (None, None) => format!(
            "{} {}",
            painter.warning("not signed in"),
            painter.dim("(run `login`)")
        ),
        (Some(session), None) => {
            let who = painter.bold(ui::clean(&session.username));
            let state = if !session.matches_config {
                painter.warning("belongs to another app client (run `login`)")
            } else if !session.expired {
                painter.success(format!(
                    "access token valid for {}",
                    format_duration(Duration::from_secs(session.expires_in_secs))
                ))
            } else if session.can_refresh {
                painter.info("access token expired; refreshes on the next call")
            } else {
                painter.warning("expired (run `login`)")
            };
            format!("{who}, {state}")
        }
    };
    out.push_str(&format!("{} {session}\n", label("session")));
    out
}

fn print_completions(shell: Shell) -> Result<()> {
    let mut command = Cli::command();
    let mut buffer = Vec::new();
    clap_complete::generate(shell, &mut command, "users-cli", &mut buffer);
    write_stdout(&String::from_utf8(buffer).context("completion script is not UTF-8")?)
}

/// Writes to stdout, treating a closed pipe (`users-cli list | head`) as success.
fn write_stdout(text: &str) -> Result<()> {
    let mut stdout = io::stdout().lock();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Err(err) if err.kind() == ErrorKind::BrokenPipe => Ok(()),
        result => result.context("could not write to stdout"),
    }
}
