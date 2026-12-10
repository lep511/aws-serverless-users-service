//! The HTTP client against a local `wiremock` server that plays the deployed API.

mod common;

use std::time::Duration;

use common::{OTHER_USERID, STAGE, USERID, api, user_json};
use serde_json::json;
use users_cli::api::{ApiError, NewUser, UserChanges};
use users_cli::error::hint_of;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "access-token";

async fn server() -> (MockServer, users_cli::api::UsersApi) {
    let server = MockServer::start().await;
    let client = api(&format!("{}{STAGE}", server.uri()));
    (server, client)
}

#[test]
fn builds_user_urls_under_the_stage() {
    let client = api("https://abc.example/prod");
    assert_eq!(
        client.users_url(None).as_str(),
        "https://abc.example/prod/users"
    );
    assert_eq!(
        client.users_url(Some(USERID)).as_str(),
        format!("https://abc.example/prod/users/{USERID}")
    );

    // A trailing slash doesn't double up, and an ID stays one path segment.
    let client = api("https://abc.example/prod/");
    assert_eq!(
        client.users_url(None).as_str(),
        "https://abc.example/prod/users"
    );
    assert_eq!(
        client.users_url(Some("a/b?c")).as_str(),
        "https://abc.example/prod/users/a%2Fb%3Fc"
    );
}

#[test]
fn rejects_urls_that_cannot_be_a_base() {
    assert!(
        users_cli::api::UsersApi::new("mailto:ada@example.com", Duration::from_secs(1)).is_err()
    );
    assert!(users_cli::api::UsersApi::new("not a url", Duration::from_secs(1)).is_err());
}

#[tokio::test]
async fn list_sends_the_bearer_token() {
    let (server, client) = server().await;
    Mock::given(method("GET"))
        .and(path(format!("{STAGE}/users")))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .and(header("accept", "application/json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            user_json(USERID, "Ada Lovelace", "ada@example.com"),
            user_json(OTHER_USERID, "Grace Hopper", "grace@example.com"),
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let users = client.list(TOKEN).await.unwrap();
    assert_eq!(users.len(), 2);
    assert_eq!(users[0].userid, USERID);
    assert_eq!(users[1].email, "grace@example.com");
    assert_eq!(users[0].created_at, "2026-12-09T12:00:00Z");
}

#[tokio::test]
async fn get_create_update_and_delete() {
    let (server, client) = server().await;
    Mock::given(method("GET"))
        .and(path(format!("{STAGE}/users/{USERID}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(user_json(
            USERID,
            "Ada",
            "ada@example.com",
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{STAGE}/users")))
        .and(header("content-type", "application/json"))
        .and(body_json(
            json!({"name": "Ada", "email": "ada@example.com"}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(user_json(
            USERID,
            "Ada",
            "ada@example.com",
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(format!("{STAGE}/users/{USERID}")))
        .and(body_json(json!({"name": "Ada King"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(user_json(
            USERID,
            "Ada King",
            "ada@example.com",
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{STAGE}/users/{USERID}")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    assert_eq!(client.get(TOKEN, USERID).await.unwrap().name, "Ada");
    let created = client
        .create(
            TOKEN,
            &NewUser {
                name: "Ada".to_owned(),
                email: "ada@example.com".to_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(created.userid, USERID);
    let changes = UserChanges {
        name: Some("Ada King".to_owned()),
        email: None,
    };
    assert_eq!(
        client.update(TOKEN, USERID, &changes).await.unwrap().name,
        "Ada King"
    );
    client.delete(TOKEN, USERID).await.unwrap();
}

async fn error_for(status: u16, body: &str) -> ApiError {
    let (server, client) = server().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(&server)
        .await;
    client.get(TOKEN, USERID).await.unwrap_err()
}

#[tokio::test]
async fn maps_error_statuses() {
    assert!(matches!(
        error_for(401, r#"{"message":"Unauthorized"}"#).await,
        ApiError::Unauthorized
    ));
    assert!(matches!(
        error_for(403, r#"{"message":"Missing Authentication Token"}"#).await,
        ApiError::RouteNotFound
    ));
    assert!(matches!(
        error_for(403, r#"{"message":"User is not authorized to access this resource"}"#).await,
        ApiError::Forbidden(message) if message.contains("not authorized")
    ));
    assert!(matches!(
        error_for(400, r#"{"message":"email is invalid"}"#).await,
        ApiError::BadRequest(message) if message == "email is invalid"
    ));
    assert!(matches!(
        error_for(404, r#"{"message":"user not found"}"#).await,
        ApiError::NotFound(message) if message == "user not found"
    ));
    assert!(matches!(
        error_for(409, r#"{"message":"email already in use"}"#).await,
        ApiError::Conflict(message) if message == "email already in use"
    ));
    assert!(matches!(
        error_for(502, "Bad Gateway\n").await,
        ApiError::Server { status: 502, message } if message == "Bad Gateway"
    ));
    assert!(matches!(
        error_for(429, r#"{"message":"Too Many Requests"}"#).await,
        ApiError::Unexpected { status: 429, .. }
    ));
}

#[tokio::test]
async fn invalid_success_body_is_reported() {
    let (server, client) = server().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&server)
        .await;
    assert!(matches!(
        client.list(TOKEN).await.unwrap_err(),
        ApiError::InvalidResponse(_)
    ));
}

#[tokio::test]
async fn errors_carry_hints_where_they_help() {
    let err = ApiError::Unauthorized.into_cli_error();
    assert!(hint_of(&err).unwrap().contains("login"));
    let err = ApiError::RouteNotFound.into_cli_error();
    assert!(hint_of(&err).unwrap().contains("30 seconds"));
    let err = ApiError::Conflict("email already in use".to_owned()).into_cli_error();
    assert_eq!(hint_of(&err), None);
    assert_eq!(err.to_string(), "email already in use");
}

#[tokio::test]
async fn ping_sends_an_unauthenticated_preflight() {
    let (server, client) = server().await;
    Mock::given(method("OPTIONS"))
        .and(path(format!("{STAGE}/users")))
        .and(header("access-control-request-method", "GET"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let (status, _elapsed) = client.ping().await.unwrap();
    assert_eq!(status.as_u16(), 200);

    let requests = server.received_requests().await.unwrap();
    assert!(requests[0].headers.get("authorization").is_none());
}

#[tokio::test]
async fn unreachable_api_is_a_transport_error() {
    // Port 9 (discard) on localhost is closed on test machines.
    let client = api("http://127.0.0.1:9/prod");
    let err = client.list(TOKEN).await.unwrap_err();
    assert!(matches!(err, ApiError::Transport(_)));
    assert!(hint_of(&err.into_cli_error()).unwrap().contains("api.url"));
}
