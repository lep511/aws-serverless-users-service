//! The TOML configuration file, the files the CLI reads and writes, and Terraform outputs.
//!
//! ```toml
//! [api]
//! url = "https://abc123.execute-api.<region>.amazonaws.com/prod"
//! timeout_secs = 30
//!
//! [cognito]
//! client_id = "<app client id>"
//! user_pool_id = "<region>_<id>"
//! username = "you@example.com"   # optional default for `login`
//!
//! [output]
//! format = "table"               # table | json
//! color = "auto"                 # auto | always | never
//!
//! [session]
//! file = "~/.local/state/users-cli/session.toml"   # optional
//! ```

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::error::hinted;

/// Directory name under the XDG config and state directories.
pub const APP_DIR: &str = "users-cli";

/// Default HTTP timeout for API calls, in seconds.
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;

/// Every key `config set` accepts, with a short description.
pub const KEYS: &[(&str, &str)] = &[
    (
        "api.url",
        "base URL of the API stage (the `api_url` Terraform output)",
    ),
    ("api.timeout_secs", "HTTP timeout for API calls, in seconds"),
    (
        "cognito.client_id",
        "Cognito app client ID (the `cognito_app_client_id` output)",
    ),
    (
        "cognito.user_pool_id",
        "Cognito user pool ID (the `cognito_user_pool_id` output)",
    ),
    ("cognito.username", "default email address for `login`"),
    ("output.format", "table | json"),
    ("output.color", "auto | always | never"),
    ("session.file", "where the session tokens are stored"),
];

const FILE_HEADER: &str = "\
# users-cli configuration (TOML). Edit this file or run `users-cli config set <key> <value>`.
# Keys: api.url, api.timeout_secs, cognito.client_id, cognito.user_pool_id, cognito.username,
#       output.format (table | json), output.color (auto | always | never), session.file

";

/// How command results are printed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    /// Human-readable tables and details, in color when supported
    #[default]
    Table,
    /// Pretty-printed JSON on stdout, for scripts and `jq`
    Json,
}

/// When to use colors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorChoice {
    /// Color when writing to a terminal (honors NO_COLOR and FORCE_COLOR)
    #[default]
    Auto,
    /// Always color
    Always,
    /// Never color
    Never,
}

fn value_name<T: ValueEnum>(value: &T) -> String {
    value
        .to_possible_value()
        .map(|v| v.get_name().to_owned())
        .unwrap_or_default()
}

impl fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&value_name(self))
    }
}

impl fmt::Display for ColorChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&value_name(self))
    }
}

/// The whole configuration file. Every section and key is optional.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub api: ApiConfig,
    pub cognito: CognitoConfig,
    pub output: OutputConfig,
    #[serde(skip_serializing_if = "SessionConfig::is_default")]
    pub session: SessionConfig,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApiConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub timeout_secs: u64,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            url: None,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CognitoConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_pool_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OutputConfig {
    pub format: OutputFormat,
    pub color: ColorChoice,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
}

impl SessionConfig {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

impl Config {
    /// Parses and validates TOML text.
    pub fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text)?;
        config.validate()?;
        Ok(config)
    }

    /// Loads the file at `path`, or returns `None` when it doesn't exist.
    pub fn load(path: &Path) -> Result<Option<Self>> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text)
                .map(Some)
                .with_context(|| format!("invalid configuration file {}", path.display())),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| format!("could not read {}", path.display())),
        }
    }

    /// The configuration as TOML text (without the comment header).
    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("could not serialize the configuration")
    }

    /// Writes the configuration to `path`, creating its directory.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            fs::create_dir_all(dir)
                .with_context(|| format!("could not create {}", dir.display()))?;
        }
        let text = format!("{FILE_HEADER}{}", self.to_toml()?);
        fs::write(path, text).with_context(|| format!("could not write {}", path.display()))
    }

    /// Checks values that TOML types alone can't (URL shape, timeout, user pool ID).
    pub fn validate(&self) -> Result<()> {
        if let Some(url) = &self.api.url {
            validate_api_url(url)?;
        }
        if self.api.timeout_secs == 0 {
            bail!("api.timeout_secs must be greater than 0");
        }
        if let Some(pool) = &self.cognito.user_pool_id
            && region_from_user_pool_id(pool).is_none()
        {
            bail!("cognito.user_pool_id `{pool}` should look like `<region>_<id>`");
        }
        for (key, value) in [
            ("cognito.client_id", &self.cognito.client_id),
            ("cognito.username", &self.cognito.username),
        ] {
            if value.as_deref().is_some_and(|v| v.trim().is_empty()) {
                bail!("{key} must not be empty");
            }
        }
        Ok(())
    }

    /// The API base URL, or an error explaining how to set it.
    pub fn api_url(&self) -> Result<&str> {
        self.api.url.as_deref().ok_or_else(|| {
            hinted(
                "the API URL is not configured (api.url)",
                "run `config init --from-terraform` or `config set api.url <URL>`",
            )
        })
    }

    /// The Cognito app client ID, or an error explaining how to set it.
    pub fn client_id(&self) -> Result<&str> {
        self.cognito.client_id.as_deref().ok_or_else(|| {
            hinted(
                "the Cognito app client is not configured (cognito.client_id)",
                "run `config init --from-terraform` or `config set cognito.client_id <ID>`",
            )
        })
    }

    /// Sets one dotted key (see [`KEYS`]). An empty value clears an optional key.
    pub fn set(&mut self, key: &str, value: &str) -> Result<()> {
        let value = value.trim();
        let optional = |value: &str| (!value.is_empty()).then(|| value.to_owned());
        let mut updated = self.clone();
        match key {
            "api.url" => updated.api.url = optional(value),
            "api.timeout_secs" => {
                updated.api.timeout_secs = value
                    .parse()
                    .map_err(|_| anyhow!("api.timeout_secs must be a whole number of seconds"))?;
            }
            "cognito.client_id" => updated.cognito.client_id = optional(value),
            "cognito.user_pool_id" => updated.cognito.user_pool_id = optional(value),
            "cognito.username" => updated.cognito.username = optional(value),
            "output.format" => {
                updated.output.format = OutputFormat::from_str(value, true)
                    .map_err(|_| anyhow!("output.format must be `table` or `json`"))?;
            }
            "output.color" => {
                updated.output.color = ColorChoice::from_str(value, true)
                    .map_err(|_| anyhow!("output.color must be `auto`, `always`, or `never`"))?;
            }
            "session.file" => updated.session.file = optional(value).map(PathBuf::from),
            _ => {
                let known: Vec<&str> = KEYS.iter().map(|(key, _)| *key).collect();
                return Err(hinted(
                    format!("unknown configuration key `{key}`"),
                    format!("known keys: {}", known.join(", ")),
                ));
            }
        }
        updated.validate()?;
        *self = updated;
        Ok(())
    }

    /// Applies the values of a deployed stack (from `terraform output`).
    pub fn apply_stack(&mut self, stack: &DeployedStack) {
        self.api.url = Some(stack.api_url.clone());
        self.cognito.client_id = Some(stack.client_id.clone());
        if let Some(pool) = &stack.user_pool_id {
            self.cognito.user_pool_id = Some(pool.clone());
        }
    }
}

/// Accepts `http` and `https` URLs that have a host.
pub fn validate_api_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).map_err(|err| anyhow!("api.url `{url}`: {err}"))?;
    if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() {
        bail!("api.url `{url}` must be an https:// URL");
    }
    Ok(())
}

/// The region part of a user pool ID such as `us-west-2_AbC123`.
pub fn region_from_user_pool_id(pool_id: &str) -> Option<&str> {
    let (region, id) = pool_id.split_once('_')?;
    let valid_region = region.contains('-')
        && region
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    (valid_region && !id.is_empty()).then_some(region)
}

/// The user's home and XDG base directories, read once from the environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BaseDirs {
    pub home: Option<PathBuf>,
    pub config_home: Option<PathBuf>,
    pub state_home: Option<PathBuf>,
}

impl BaseDirs {
    pub fn from_env() -> Self {
        // The XDG spec says to ignore relative paths in these variables.
        let var = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        Self {
            home: var("HOME"),
            config_home: var("XDG_CONFIG_HOME"),
            state_home: var("XDG_STATE_HOME"),
        }
    }

    fn home(&self) -> Result<&Path> {
        self.home.as_deref().ok_or_else(|| {
            hinted(
                "could not find your home directory (HOME is not set)",
                "pass --config <FILE> or set USERS_CLI_CONFIG",
            )
        })
    }

    /// `$XDG_CONFIG_HOME/users-cli/config.toml`, or `~/.config/users-cli/config.toml`.
    pub fn config_file(&self) -> Result<PathBuf> {
        let base = match &self.config_home {
            Some(dir) => dir.clone(),
            None => self.home()?.join(".config"),
        };
        Ok(base.join(APP_DIR).join("config.toml"))
    }

    /// `$XDG_STATE_HOME/users-cli`, or `~/.local/state/users-cli`.
    pub fn state_dir(&self) -> Result<PathBuf> {
        let base = match &self.state_home {
            Some(dir) => dir.clone(),
            None => self.home()?.join(".local").join("state"),
        };
        Ok(base.join(APP_DIR))
    }

    /// Expands a leading `~/` to the home directory.
    pub fn expand(&self, path: &Path) -> PathBuf {
        match (path.strip_prefix("~"), &self.home) {
            (Ok(rest), Some(home)) => home.join(rest),
            _ => path.to_path_buf(),
        }
    }
}

/// The files the CLI reads and writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub config: PathBuf,
    pub session: PathBuf,
    pub history: PathBuf,
}

impl Paths {
    pub fn new(dirs: &BaseDirs, config_file: PathBuf, config: &Config) -> Result<Self> {
        let state = dirs.state_dir();
        let session = match &config.session.file {
            Some(file) => dirs.expand(file),
            None => state.as_ref().map_err(clone_err)?.join("session.toml"),
        };
        let history = match state {
            Ok(dir) => dir.join("history.txt"),
            Err(_) => session.with_file_name("history.txt"),
        };
        Ok(Self {
            config: config_file,
            session,
            history,
        })
    }
}

fn clone_err(err: &anyhow::Error) -> anyhow::Error {
    anyhow!("{err}")
}

/// The parts of the deployed stack the CLI needs, from `terraform output -json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeployedStack {
    pub api_url: String,
    pub client_id: String,
    pub user_pool_id: Option<String>,
}

#[derive(Deserialize)]
struct TerraformOutput {
    value: serde_json::Value,
}

/// Parses the JSON that `terraform output -json` prints.
pub fn parse_terraform_outputs(json: &str) -> Result<DeployedStack> {
    let outputs: HashMap<String, TerraformOutput> =
        serde_json::from_str(json).context("`terraform output -json` printed invalid JSON")?;
    if outputs.is_empty() {
        return Err(hinted(
            "Terraform has no outputs in that directory",
            "deploy the stack first (`terraform apply`), or pass the values with --api-url and --client-id",
        ));
    }
    let string = |name: &str| {
        outputs
            .get(name)
            .and_then(|output| output.value.as_str())
            .map(str::to_owned)
    };
    let required = |name: &str| {
        string(name).ok_or_else(|| anyhow!("Terraform output `{name}` is missing or not a string"))
    };
    Ok(DeployedStack {
        api_url: required("api_url")?,
        client_id: required("cognito_app_client_id")?,
        user_pool_id: string("cognito_user_pool_id"),
    })
}

/// Runs `terraform -chdir=<dir> output -json` (reads state only; changes nothing).
pub fn read_terraform_outputs(dir: &Path) -> Result<DeployedStack> {
    let output = Command::new("terraform")
        .arg(format!("-chdir={}", dir.display()))
        .args(["output", "-json"])
        .output()
        .context("could not run `terraform` (is it installed and on PATH?)")?;
    if !output.status.success() {
        bail!(
            "`terraform output` failed in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    parse_terraform_outputs(&String::from_utf8_lossy(&output.stdout))
}
