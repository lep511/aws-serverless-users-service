//! Whole commands through [`App`]: a temporary directory for files, `wiremock` for the API,
//! and `aws-smithy-mocks` for Cognito. The app is non-interactive, so nothing prompts.

mod common;

use aws_sdk_cognitoidentityprovider::Client;
use aws_sdk_cognitoidentityprovider::operation::initiate_auth::{
    InitiateAuthError, InitiateAuthOutput,
};
use aws_sdk_cognitoidentityprovider::types::ChallengeNameType;
use aws_sdk_cognitoidentityprovider::types::error::NotAuthorizedException;
use aws_smithy_mocks::mock;
use common::{
    CLIENT_ID, OTHER_USERID, STAGE, USERID, USERNAME, app, auth_result, authenticator,
    load_session, paths, refresh_rule, save_expired_session, save_session, user, user_json,
};
use serde_json::json;
use users_cli::app::{
    App, changes_between, checked_userid, ensure_fresh, filter_users, read_password, sort_users,
    status_text,
};
use users_cli::cli::{CreateArgs, DeleteArgs, InitArgs, ListArgs, UpdateArgs};
use users_cli::config::{BaseDirs, Config};
use users_cli::error::hint_of;
use users_cli::session::now_unix;
use users_cli::ui::Painter;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn no_cognito() -> users_cli::auth::Authenticator {
    authenticator(&[])
}

async fn mount_list(server: &MockServer, token: &str, expected_calls: u64) {
    Mock::given(method("GET"))
        .and(path(format!("{STAGE}/users")))
        .and(header("authorization", format!("Bearer {token}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            user_json(OTHER_USERID, "grace Hopper", "grace@example.com"),
            user_json(USERID, "Ada Lovelace", "ada@example.com"),
        ])))
        .expect(expected_calls)
        .mount(server)
        .await;
}

#[tokio::test]
async fn list_uses_the_saved_token_and_sorts_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    mount_list(&server, "access", 2).await;
    save_session(&paths(dir.path()), "access", Some("refresh"), 3600);
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    let users = app.list(&ListArgs::default()).await.unwrap();
    let names: Vec<&str> = users.iter().map(|user| user.name.as_str()).collect();
    assert_eq!(names, ["Ada Lovelace", "grace Hopper"]);

    let filtered = app
        .list(&ListArgs {
            filter: Some("GRACE@".to_owned()),
        })
        .await
        .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].userid, OTHER_USERID);
}

#[tokio::test]
async fn expiring_token_is_refreshed_and_saved_before_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    let server = MockServer::start().await;
    mount_list(&server, "fresh", 1).await;
    save_session(&paths, "stale", Some("refresh"), 10);
    let refresh = refresh_rule("fresh");
    let mut app = app(dir.path(), &server.uri(), authenticator(&[&refresh]));

    app.list(&ListArgs::default()).await.unwrap();
    assert_eq!(refresh.num_calls(), 1);
    let session = load_session(&paths);
    assert_eq!(session.access_token, "fresh");
    assert_eq!(session.refresh_token.as_deref(), Some("refresh"), "kept");
    assert!(session.expires_at > now_unix() + 3000);
}

#[tokio::test]
async fn a_401_refreshes_once_and_retries() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(header("authorization", "Bearer revoked"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"message": "Unauthorized"})))
        .expect(1)
        .mount(&server)
        .await;
    mount_list(&server, "fresh", 1).await;
    save_session(&paths(dir.path()), "revoked", Some("refresh"), 3600);
    let refresh = refresh_rule("fresh");
    let mut app = app(dir.path(), &server.uri(), authenticator(&[&refresh]));

    assert_eq!(app.list(&ListArgs::default()).await.unwrap().len(), 2);
    assert_eq!(refresh.num_calls(), 1);
}

#[tokio::test]
async fn a_401_without_a_refresh_token_asks_to_log_in() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"message": "Unauthorized"})))
        .expect(1)
        .mount(&server)
        .await;
    save_session(&paths(dir.path()), "revoked", None, 3600);
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    let err = app.list(&ListArgs::default()).await.unwrap_err();
    assert!(err.to_string().contains("401"));
    assert!(hint_of(&err).unwrap().contains("login"));
}

#[tokio::test]
async fn expired_session_with_a_dead_refresh_token_asks_to_log_in() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    save_expired_session(&paths(dir.path()), "old", Some("dead"));
    let rejected = mock!(Client::initiate_auth).then_error(|| {
        InitiateAuthError::NotAuthorizedException(NotAuthorizedException::builder().build())
    });
    let mut app = app(dir.path(), &server.uri(), authenticator(&[&rejected]));

    let err = app.list(&ListArgs::default()).await.unwrap_err();
    assert_eq!(err.to_string(), "the session has expired");
    assert!(hint_of(&err).unwrap().contains("login"));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn commands_need_a_session_for_the_configured_client() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    let err = app.get(USERID).await.unwrap_err();
    assert_eq!(err.to_string(), "not signed in");
    assert!(hint_of(&err).unwrap().contains("login"));

    let paths = paths(dir.path());
    let mut session = save_session(&paths, "access", None, 3600);
    session.client_id = "another-client".to_owned();
    session.save(&paths.session).unwrap();
    let err = app.get(USERID).await.unwrap_err();
    assert!(err.to_string().contains("different Cognito app client"));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn create_sends_trimmed_fields() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{STAGE}/users")))
        .and(body_json(
            json!({"name": "Ada Lovelace", "email": "ada@example.com"}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(user_json(
            USERID,
            "Ada Lovelace",
            "ada@example.com",
        )))
        .expect(1)
        .mount(&server)
        .await;
    save_session(&paths(dir.path()), "access", None, 3600);
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    let user = app
        .create(CreateArgs {
            name: Some("  Ada Lovelace ".to_owned()),
            email: Some(" ada@example.com".to_owned()),
        })
        .await
        .unwrap();
    assert_eq!(user.userid, USERID);
}

#[tokio::test]
async fn create_without_a_terminal_needs_every_field() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    save_session(&paths(dir.path()), "access", None, 3600);
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    let err = app
        .create(CreateArgs {
            name: Some("Ada".to_owned()),
            email: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "missing email");
    assert!(hint_of(&err).unwrap().contains("--email"));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn create_reports_a_duplicate_email() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(409).set_body_json(json!({"message": "email already in use"})),
        )
        .mount(&server)
        .await;
    save_session(&paths(dir.path()), "access", None, 3600);
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    let err = app
        .create(CreateArgs {
            name: Some("Ada".to_owned()),
            email: Some("ada@example.com".to_owned()),
        })
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "email already in use");
}

#[tokio::test]
async fn update_sends_only_the_given_fields() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(format!("{STAGE}/users/{USERID}")))
        .and(body_json(json!({"email": "ada@lovelace.example"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(user_json(
            USERID,
            "Ada",
            "ada@lovelace.example",
        )))
        .expect(1)
        .mount(&server)
        .await;
    save_session(&paths(dir.path()), "access", None, 3600);
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    let updated = app
        .update(UpdateArgs {
            userid: USERID.to_owned(),
            name: None,
            email: Some("ada@lovelace.example".to_owned()),
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.email, "ada@lovelace.example");
}

#[tokio::test]
async fn update_without_changes_or_a_terminal_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    save_session(&paths(dir.path()), "access", None, 3600);
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    let err = app
        .update(UpdateArgs {
            userid: USERID.to_owned(),
            name: None,
            email: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "nothing to update");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn delete_needs_yes_without_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path(format!("{STAGE}/users/{USERID}")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    save_session(&paths(dir.path()), "access", None, 3600);
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    let err = app
        .delete(DeleteArgs {
            userid: USERID.to_owned(),
            yes: false,
        })
        .await
        .unwrap_err();
    assert!(hint_of(&err).unwrap().contains("--yes"));
    assert!(server.received_requests().await.unwrap().is_empty());

    let deleted = app
        .delete(DeleteArgs {
            userid: format!(" {USERID} "),
            yes: true,
        })
        .await
        .unwrap();
    assert!(deleted);
}

#[tokio::test]
async fn get_reports_an_unknown_user() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"message": "user not found"})),
        )
        .mount(&server)
        .await;
    save_session(&paths(dir.path()), "access", None, 3600);
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    assert_eq!(
        app.get(USERID).await.unwrap_err().to_string(),
        "user not found"
    );
    assert!(app.get("   ").await.is_err());
}

#[tokio::test]
async fn sign_in_saves_a_private_session() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let rule =
        mock!(Client::initiate_auth).then_output(|| auth_result("access", Some("refresh"), 3600));
    let mut app = app(dir.path(), &server.uri(), authenticator(&[&rule]));

    let session = app.sign_in(USERNAME, "pw").await.unwrap();
    assert_eq!(session.username, USERNAME);
    assert_eq!(session.client_id, CLIENT_ID);
    let saved = load_session(&paths(dir.path()));
    assert_eq!(saved, session);
    assert_eq!(saved.refresh_token.as_deref(), Some("refresh"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&paths(dir.path()).session)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test]
async fn sign_in_with_a_temporary_password_needs_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let rule = mock!(Client::initiate_auth).then_output(|| {
        InitiateAuthOutput::builder()
            .challenge_name(ChallengeNameType::NewPasswordRequired)
            .session("s")
            .build()
    });
    let mut app = app(dir.path(), &server.uri(), authenticator(&[&rule]));

    let err = app.sign_in(USERNAME, "temporary").await.unwrap_err();
    assert!(err.to_string().contains("temporary password"));
    assert!(!paths(dir.path()).session.exists());
}

#[tokio::test]
async fn sign_in_with_a_wrong_password_saves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let rule = mock!(Client::initiate_auth).then_error(|| {
        InitiateAuthError::NotAuthorizedException(NotAuthorizedException::builder().build())
    });
    let mut app = app(dir.path(), &server.uri(), authenticator(&[&rule]));

    let err = app.sign_in(USERNAME, "wrong").await.unwrap_err();
    assert_eq!(err.to_string(), "incorrect username or password");
    assert!(app.sign_in(USERNAME, "").await.is_err());
    assert!(!paths(dir.path()).session.exists());
}

#[tokio::test]
async fn ensure_fresh_only_calls_cognito_when_needed() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    let refresh = refresh_rule("fresh");
    let auth = authenticator(&[&refresh]);
    let now = now_unix();

    let mut session = save_session(&paths, "access", Some("refresh"), 3600);
    assert!(!ensure_fresh(&mut session, &auth, now, false).await.unwrap());
    assert_eq!(refresh.num_calls(), 0);

    assert!(ensure_fresh(&mut session, &auth, now, true).await.unwrap());
    assert_eq!(session.access_token, "fresh");
    assert_eq!(refresh.num_calls(), 1);

    let mut without_refresh = save_expired_session(&paths, "old", None);
    assert!(
        ensure_fresh(&mut without_refresh, &auth, now, false)
            .await
            .is_err()
    );
    assert_eq!(refresh.num_calls(), 1);
}

#[tokio::test]
async fn status_reports_without_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("OPTIONS"))
        .and(path(format!("{STAGE}/users")))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    save_expired_session(&paths(dir.path()), "secret-access", Some("secret-refresh"));
    let mut app = app(dir.path(), &server.uri(), no_cognito());

    let report = app.status().await;
    let api = report.api.clone().unwrap();
    assert!(api.reachable);
    assert_eq!(api.http_status, Some(200));
    let session = report.session.clone().unwrap();
    assert_eq!(session.username, USERNAME);
    assert!(session.expired);
    assert!(session.can_refresh);
    assert!(session.matches_config);
    assert!(!report.config_file_exists);

    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("secret-access") && !json.contains("secret-refresh"));
    let text = status_text(&report, Painter::PLAIN);
    assert!(text.contains("reachable (HTTP 200"));
    assert!(text.contains("refreshes on the next call"));
    assert!(text.contains("missing: run `config init`"));
    assert!(!text.contains("secret"));
}

#[tokio::test]
async fn status_works_with_nothing_configured() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(Config::default(), paths(dir.path()), BaseDirs::default());
    let report = app.status().await;
    assert_eq!(report.api, None);
    assert_eq!(report.session, None);
    let text = status_text(&report, Painter::PLAIN);
    assert!(text.contains("not configured"));
    assert!(text.contains("not signed in"));
}

#[tokio::test]
async fn config_set_saves_and_takes_effect() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    let mut app = App::new(Config::default(), paths.clone(), BaseDirs::default());

    app.set_config("api.url", "https://abc.example/prod")
        .unwrap();
    app.set_config("output.format", "json").unwrap();
    let saved = Config::load(&paths.config).unwrap().unwrap();
    assert_eq!(saved.api.url.as_deref(), Some("https://abc.example/prod"));
    assert_eq!(app.config(), &saved);

    // A rejected value leaves both the file and the app unchanged.
    assert!(app.set_config("api.timeout_secs", "never").is_err());
    assert_eq!(Config::load(&paths.config).unwrap().unwrap(), saved);
    assert_eq!(app.config(), &saved);

    // Moving the session file moves the path the app uses.
    let moved = dir.path().join("elsewhere.toml");
    app.set_config("session.file", moved.to_str().unwrap())
        .unwrap();
    assert_eq!(app.paths().session, moved);
}

#[tokio::test]
async fn config_init_from_flags_and_force() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    let mut app = App::new(Config::default(), paths.clone(), BaseDirs::default());
    let args = InitArgs {
        api_url: Some("https://abc.example/prod".to_owned()),
        client_id: Some("client123".to_owned()),
        user_pool_id: Some(common::user_pool_id()),
        username: Some("ada@example.com".to_owned()),
        ..InitArgs::default()
    };

    let config = app.init_config(args.clone()).unwrap();
    assert_eq!(Config::load(&paths.config).unwrap(), Some(config));

    let err = app.init_config(args.clone()).unwrap_err();
    assert!(hint_of(&err).unwrap().contains("--force"));

    let replaced = app
        .init_config(InitArgs {
            client_id: Some("client456".to_owned()),
            force: true,
            ..args
        })
        .unwrap();
    assert_eq!(replaced.cognito.client_id.as_deref(), Some("client456"));
}

#[tokio::test]
async fn config_init_needs_the_api_and_the_client() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    let mut app = App::new(Config::default(), paths.clone(), BaseDirs::default());
    let err = app
        .init_config(InitArgs {
            api_url: Some("https://abc.example/prod".to_owned()),
            ..InitArgs::default()
        })
        .unwrap_err();
    assert!(hint_of(&err).unwrap().contains("--from-terraform"));
    assert!(!paths.config.exists());
}

#[test]
fn filter_sort_and_changes() {
    let users = vec![
        user(OTHER_USERID, "Grace Hopper", "grace@example.com"),
        user(USERID, "Ada Lovelace", "ADA@example.com"),
    ];
    assert_eq!(filter_users(users.clone(), "ada").len(), 1);
    assert_eq!(filter_users(users.clone(), " HOPPER ").len(), 1);
    assert_eq!(filter_users(users.clone(), "example").len(), 2);
    assert!(filter_users(users.clone(), "nobody").is_empty());

    let mut sorted = users.clone();
    sort_users(&mut sorted);
    assert_eq!(sorted[0].userid, USERID);

    let current = &users[1];
    assert!(changes_between(current, "Ada Lovelace", "ada@example.com").is_empty());
    let changes = changes_between(current, " Ada King ", "ada@example.com");
    assert_eq!(changes.name.as_deref(), Some("Ada King"));
    assert_eq!(changes.email, None);
}

#[test]
fn passwords_from_stdin_keep_inner_whitespace() {
    assert_eq!(
        read_password(&b"p@ss word \r\nignored\n"[..]).unwrap(),
        "p@ss word "
    );
    assert_eq!(read_password(&b"secret"[..]).unwrap(), "secret");
    assert!(read_password(&b"\n"[..]).is_err());
    assert!(read_password(&b""[..]).is_err());
}

#[test]
fn user_ids_are_trimmed() {
    assert_eq!(checked_userid(&format!("  {USERID}\n")).unwrap(), USERID);
    assert!(checked_userid("").is_err());
}
