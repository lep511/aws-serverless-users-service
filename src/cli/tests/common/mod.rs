//! Shared fakes: a mocked Cognito client (`aws-smithy-mocks`), sample users, and an [`App`]
//! wired to a local `wiremock` server and a temporary directory. No test calls AWS.

// Each test binary uses a different subset of these helpers.
#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use aws_sdk_cognitoidentityprovider::Client;
use aws_sdk_cognitoidentityprovider::config::Region;
use aws_sdk_cognitoidentityprovider::operation::initiate_auth::InitiateAuthOutput;
use aws_sdk_cognitoidentityprovider::types::AuthenticationResultType;
use aws_smithy_mocks::{Rule, RuleMode, mock, mock_client};
use serde_json::{Value, json};
use users_cli::api::{User, UsersApi};
use users_cli::app::App;
use users_cli::auth::{Authenticator, Tokens};
use users_cli::config::{BaseDirs, Config, Paths};
use users_cli::session::{Session, now_unix};

pub const CLIENT_ID: &str = "testclient123";
pub const USERNAME: &str = "ada@example.com";
pub const USERID: &str = "6f1f4c1e-2b7a-4c55-9a51-3f5c1f0d9e21";
pub const OTHER_USERID: &str = "0b8e3a43-7d51-4b4f-8a8f-5d8e0f6b9c11";
pub const STAGE: &str = "/prod";

/// Region for the mocked client: `AWS_REGION` when set, otherwise a placeholder (test code only).
pub fn test_region() -> String {
    std::env::var("AWS_REGION").unwrap_or_else(|_| "us-east-1".to_owned())
}

pub fn user_pool_id() -> String {
    format!("{}_TestPool1", test_region())
}

pub fn cognito_client(rules: &[&Rule]) -> Client {
    mock_client!(
        aws_sdk_cognitoidentityprovider,
        RuleMode::MatchAny,
        rules,
        |builder| builder.region(Region::new(test_region()))
    )
}

pub fn authenticator(rules: &[&Rule]) -> Authenticator {
    Authenticator::new(cognito_client(rules), CLIENT_ID)
}

/// `initiate_auth` answering with these tokens.
pub fn auth_result(access: &str, refresh: Option<&str>, expires_in: i32) -> InitiateAuthOutput {
    let mut result = AuthenticationResultType::builder()
        .access_token(access)
        .id_token("id-token-the-cli-never-uses")
        .token_type("Bearer")
        .expires_in(expires_in);
    if let Some(refresh) = refresh {
        result = result.refresh_token(refresh);
    }
    InitiateAuthOutput::builder()
        .authentication_result(result.build())
        .build()
}

/// A rule that answers a `REFRESH_TOKEN_AUTH` call with a new access token.
pub fn refresh_rule(new_access_token: &'static str) -> Rule {
    mock!(Client::initiate_auth)
        .match_requests(|input| {
            input.auth_flow().map(|flow| flow.as_str()) == Some("REFRESH_TOKEN_AUTH")
        })
        .then_output(move || auth_result(new_access_token, None, 3600))
}

pub fn user(userid: &str, name: &str, email: &str) -> User {
    User {
        userid: userid.to_owned(),
        name: name.to_owned(),
        email: email.to_owned(),
        created_at: "2026-12-09T12:00:00Z".to_owned(),
        updated_at: "2026-12-09T12:00:00Z".to_owned(),
    }
}

pub fn user_json(userid: &str, name: &str, email: &str) -> Value {
    json!({
        "userid": userid,
        "name": name,
        "email": email,
        "createdAt": "2026-12-09T12:00:00Z",
        "updatedAt": "2026-12-09T12:00:00Z",
    })
}

pub fn config(api_url: &str) -> Config {
    let mut config = Config::default();
    config.api.url = Some(api_url.to_owned());
    config.cognito.client_id = Some(CLIENT_ID.to_owned());
    config.cognito.user_pool_id = Some(user_pool_id());
    config
}

pub fn paths(dir: &Path) -> Paths {
    Paths {
        config: dir.join("config.toml"),
        session: dir.join("state").join("session.toml"),
        history: dir.join("state").join("history.txt"),
    }
}

pub fn api(base_url: &str) -> UsersApi {
    UsersApi::new(base_url, Duration::from_secs(5)).expect("valid test URL")
}

/// An app that never prompts, talking to `server_uri` + `/prod` and to the given Cognito mock.
pub fn app(dir: &Path, server_uri: &str, auth: Authenticator) -> App {
    let base = format!("{server_uri}{STAGE}");
    App::new(config(&base), paths(dir), BaseDirs::default())
        .with_api(api(&base))
        .with_authenticator(auth)
}

/// Saves a session whose access token expires `expires_in` seconds from now.
pub fn save_session(
    paths: &Paths,
    access: &str,
    refresh: Option<&str>,
    expires_in: u64,
) -> Session {
    let session = Session::new(
        USERNAME,
        CLIENT_ID,
        Tokens {
            access_token: access.to_owned(),
            refresh_token: refresh.map(str::to_owned),
            expires_in,
        },
        now_unix(),
    );
    session.save(&paths.session).expect("save test session");
    session
}

/// Saves a session that expired an hour ago.
pub fn save_expired_session(paths: &Paths, access: &str, refresh: Option<&str>) -> Session {
    let mut session = save_session(paths, access, refresh, 0);
    session.expires_at = now_unix().saturating_sub(3600);
    session.save(&paths.session).expect("save test session");
    session
}

pub fn load_session(paths: &Paths) -> Session {
    Session::load(&paths.session)
        .expect("readable session")
        .expect("a session file")
}
