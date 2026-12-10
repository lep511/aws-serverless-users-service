//! The configuration file, its keys, XDG paths, and Terraform outputs.

use std::path::{Path, PathBuf};

use users_cli::config::{
    BaseDirs, ColorChoice, Config, DeployedStack, OutputFormat, Paths, parse_terraform_outputs,
    region_from_user_pool_id, validate_api_url,
};
use users_cli::error::hint_of;

const FULL: &str = r#"
[api]
url = "https://abc123.execute-api.example.amazonaws.com/prod"
timeout_secs = 10

[cognito]
client_id = "client123"
user_pool_id = "us-west-2_AbC123"
username = "ada@example.com"

[output]
format = "json"
color = "never"

[session]
file = "~/tokens/session.toml"
"#;

#[test]
fn parses_every_key() {
    let config = Config::parse(FULL).unwrap();
    assert_eq!(
        config.api.url.as_deref(),
        Some("https://abc123.execute-api.example.amazonaws.com/prod")
    );
    assert_eq!(config.api.timeout_secs, 10);
    assert_eq!(config.cognito.client_id.as_deref(), Some("client123"));
    assert_eq!(
        config.cognito.user_pool_id.as_deref(),
        Some("us-west-2_AbC123")
    );
    assert_eq!(config.cognito.username.as_deref(), Some("ada@example.com"));
    assert_eq!(config.output.format, OutputFormat::Json);
    assert_eq!(config.output.color, ColorChoice::Never);
    assert_eq!(
        config.session.file.as_deref(),
        Some(Path::new("~/tokens/session.toml"))
    );
}

#[test]
fn empty_file_gives_defaults() {
    let config = Config::parse("").unwrap();
    assert_eq!(config, Config::default());
    assert_eq!(config.api.timeout_secs, 30);
    assert_eq!(config.output.format, OutputFormat::Table);
    assert_eq!(config.output.color, ColorChoice::Auto);
}

#[test]
fn rejects_unknown_keys_and_bad_values() {
    assert!(Config::parse("[api]\nurl = \"https://x.example\"\ntypo = 1\n").is_err());
    assert!(Config::parse("[api]\ntimeout_secs = 0\n").is_err());
    assert!(Config::parse("[api]\nurl = \"ftp://x.example\"\n").is_err());
    assert!(Config::parse("[cognito]\nuser_pool_id = \"nounderscore\"\n").is_err());
    assert!(Config::parse("[cognito]\nclient_id = \"  \"\n").is_err());
    assert!(Config::parse("[output]\nformat = \"yaml\"\n").is_err());
}

#[test]
fn missing_values_explain_how_to_set_them() {
    let config = Config::default();
    let err = config.api_url().unwrap_err();
    assert!(
        hint_of(&err)
            .unwrap()
            .contains("config init --from-terraform")
    );
    let err = config.client_id().unwrap_err();
    assert!(hint_of(&err).unwrap().contains("cognito.client_id"));
}

#[test]
fn set_changes_one_key_and_empty_clears_it() {
    let mut config = Config::default();
    config.set("api.url", "https://abc.example/prod").unwrap();
    config.set("api.timeout_secs", "5").unwrap();
    config.set("cognito.username", " ada@example.com ").unwrap();
    config.set("output.format", "JSON").unwrap();
    config.set("output.color", "always").unwrap();
    config.set("session.file", "/tmp/s.toml").unwrap();
    assert_eq!(config.api.url.as_deref(), Some("https://abc.example/prod"));
    assert_eq!(config.api.timeout_secs, 5);
    assert_eq!(config.cognito.username.as_deref(), Some("ada@example.com"));
    assert_eq!(config.output.format, OutputFormat::Json);
    assert_eq!(config.output.color, ColorChoice::Always);
    assert_eq!(config.session.file, Some(PathBuf::from("/tmp/s.toml")));

    config.set("cognito.username", "").unwrap();
    assert_eq!(config.cognito.username, None);
}

#[test]
fn set_rejects_bad_input_without_changing_anything() {
    let mut config = Config::default();
    config.set("api.url", "https://abc.example/prod").unwrap();
    let before = config.clone();

    let err = config.set("nope", "1").unwrap_err();
    assert!(hint_of(&err).unwrap().contains("api.url"));
    assert!(config.set("api.url", "not a url").is_err());
    assert!(config.set("api.timeout_secs", "soon").is_err());
    assert!(config.set("api.timeout_secs", "0").is_err());
    assert!(config.set("output.format", "xml").is_err());
    assert!(config.set("cognito.user_pool_id", "bad").is_err());
    assert_eq!(config, before);
}

#[test]
fn save_then_load_round_trips_with_a_header() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("config.toml");
    let config = Config::parse(FULL).unwrap();
    config.save(&path).unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# users-cli configuration"));
    assert_eq!(Config::load(&path).unwrap(), Some(config));
}

#[test]
fn load_reports_a_missing_file_as_none_and_a_broken_one_as_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    assert_eq!(Config::load(&path).unwrap(), None);

    std::fs::write(&path, "[api\n").unwrap();
    let err = Config::load(&path).unwrap_err();
    assert!(err.to_string().contains("invalid configuration file"));
}

#[test]
fn default_session_section_is_not_written() {
    let text = Config::default().to_toml().unwrap();
    assert!(!text.contains("[session]"));
    assert!(text.contains("[output]"));
}

#[test]
fn user_pool_id_region() {
    assert_eq!(
        region_from_user_pool_id("us-west-2_AbC123"),
        Some("us-west-2")
    );
    assert_eq!(
        region_from_user_pool_id("eu-central-1_x"),
        Some("eu-central-1")
    );
    assert_eq!(region_from_user_pool_id("us-west-2_"), None);
    assert_eq!(region_from_user_pool_id("uswest2_AbC"), None);
    assert_eq!(region_from_user_pool_id("US-WEST-2_AbC"), None);
    assert_eq!(region_from_user_pool_id("nothing"), None);
}

#[test]
fn api_url_must_be_http_with_a_host() {
    assert!(validate_api_url("https://abc.execute-api.example.amazonaws.com/prod").is_ok());
    assert!(validate_api_url("http://localhost:8080/prod").is_ok());
    assert!(validate_api_url("ftp://abc.example").is_err());
    assert!(validate_api_url("abc.example/prod").is_err());
}

#[test]
fn reads_terraform_output_json() {
    let json = r#"{
        "api_url": {"sensitive": false, "type": "string", "value": "https://abc.example/prod"},
        "cognito_app_client_id": {"sensitive": false, "type": "string", "value": "client123"},
        "cognito_user_pool_id": {"sensitive": false, "type": "string", "value": "us-west-2_AbC"},
        "users_table_name": {"sensitive": false, "type": "string", "value": "workshop-users"}
    }"#;
    let stack = parse_terraform_outputs(json).unwrap();
    assert_eq!(
        stack,
        DeployedStack {
            api_url: "https://abc.example/prod".to_owned(),
            client_id: "client123".to_owned(),
            user_pool_id: Some("us-west-2_AbC".to_owned()),
        }
    );

    let mut config = Config::default();
    config.output.format = OutputFormat::Json;
    config.apply_stack(&stack);
    assert_eq!(config.api.url.as_deref(), Some("https://abc.example/prod"));
    assert_eq!(config.cognito.client_id.as_deref(), Some("client123"));
    assert_eq!(
        config.cognito.user_pool_id.as_deref(),
        Some("us-west-2_AbC")
    );
    assert_eq!(
        config.output.format,
        OutputFormat::Json,
        "other keys are kept"
    );
}

#[test]
fn terraform_outputs_must_contain_the_api_and_the_client() {
    let err = parse_terraform_outputs("{}").unwrap_err();
    assert!(hint_of(&err).unwrap().contains("terraform apply"));

    let missing_client = r#"{"api_url": {"value": "https://abc.example/prod"}}"#;
    assert!(
        parse_terraform_outputs(missing_client)
            .unwrap_err()
            .to_string()
            .contains("cognito_app_client_id")
    );
    assert!(parse_terraform_outputs("not json").is_err());
}

#[test]
fn xdg_directories_win_over_home() {
    let dirs = BaseDirs {
        home: Some(PathBuf::from("/home/ada")),
        config_home: Some(PathBuf::from("/xdg/config")),
        state_home: Some(PathBuf::from("/xdg/state")),
    };
    assert_eq!(
        dirs.config_file().unwrap(),
        PathBuf::from("/xdg/config/users-cli/config.toml")
    );
    assert_eq!(
        dirs.state_dir().unwrap(),
        PathBuf::from("/xdg/state/users-cli")
    );

    let home_only = BaseDirs {
        home: Some(PathBuf::from("/home/ada")),
        ..BaseDirs::default()
    };
    assert_eq!(
        home_only.config_file().unwrap(),
        PathBuf::from("/home/ada/.config/users-cli/config.toml")
    );
    assert_eq!(
        home_only.state_dir().unwrap(),
        PathBuf::from("/home/ada/.local/state/users-cli")
    );
    assert_eq!(
        home_only.expand(Path::new("~/x/y.toml")),
        PathBuf::from("/home/ada/x/y.toml")
    );
    assert_eq!(
        home_only.expand(Path::new("/abs.toml")),
        PathBuf::from("/abs.toml")
    );
}

#[test]
fn no_home_directory_is_a_hinted_error() {
    let err = BaseDirs::default().config_file().unwrap_err();
    assert!(hint_of(&err).unwrap().contains("--config"));
}

#[test]
fn paths_follow_the_session_file_setting() {
    let dirs = BaseDirs {
        home: Some(PathBuf::from("/home/ada")),
        ..BaseDirs::default()
    };
    let config_file = PathBuf::from("/etc/users-cli.toml");

    let paths = Paths::new(&dirs, config_file.clone(), &Config::default()).unwrap();
    assert_eq!(paths.config, config_file);
    assert_eq!(
        paths.session,
        PathBuf::from("/home/ada/.local/state/users-cli/session.toml")
    );
    assert_eq!(
        paths.history,
        PathBuf::from("/home/ada/.local/state/users-cli/history.txt")
    );

    let mut config = Config::default();
    config.session.file = Some(PathBuf::from("~/secret/session.toml"));
    let paths = Paths::new(&dirs, config_file.clone(), &config).unwrap();
    assert_eq!(
        paths.session,
        PathBuf::from("/home/ada/secret/session.toml")
    );

    // Without a home directory, an explicit session file still works.
    config.session.file = Some(PathBuf::from("/run/s/session.toml"));
    let paths = Paths::new(&BaseDirs::default(), config_file, &config).unwrap();
    assert_eq!(paths.history, PathBuf::from("/run/s/history.txt"));
}
