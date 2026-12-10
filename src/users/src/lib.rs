//! Request handling for the Users Service Lambda function.
//!
//! The function sits behind an API Gateway REST API (Lambda proxy integration) and serves:
//!
//! | Method   | Resource          | Action                      |
//! |----------|-------------------|-----------------------------|
//! | `GET`    | `/users`          | list every user             |
//! | `POST`   | `/users`          | create a user               |
//! | `GET`    | `/users/{userid}` | read one user               |
//! | `PUT`    | `/users/{userid}` | update `name` and/or `email` |
//! | `DELETE` | `/users/{userid}` | delete one user             |
//!
//! The execution role only allows `GetItem`, `PutItem`, `DeleteItem`, `Scan`, and `Query` on
//! indexes, so an update is a `get_item` followed by a `put_item` of the merged record, and email
//! uniqueness is a best-effort `query` on the email index before writing.

use std::collections::HashMap;

use aws_lambda_events::apigw::{ApiGatewayProxyRequest, ApiGatewayProxyResponse};
use aws_lambda_events::encodings::Body;
use aws_lambda_events::http::{HeaderMap, HeaderValue, Method, header};
use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnValue};
use chrono::{SecondsFormat, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tracing::{error, info};
use uuid::Uuid;

/// Name of the global secondary index keyed on `email`.
pub const EMAIL_INDEX_NAME: &str = "email-index";

/// Longest accepted `name`, in characters.
pub const MAX_NAME_CHARS: usize = 200;

/// Longest accepted `email`, in characters (RFC 5321 path limit).
pub const MAX_EMAIL_CHARS: usize = 254;

const USERS_RESOURCE: &str = "/users";
const USER_RESOURCE: &str = "/users/{userid}";

/// A user record, as stored in DynamoDB and returned by the API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub userid: String,
    pub name: String,
    pub email: String,
    pub created_at: String,
    pub updated_at: String,
}

impl User {
    fn to_item(&self) -> HashMap<String, AttributeValue> {
        HashMap::from([
            ("userid".to_owned(), AttributeValue::S(self.userid.clone())),
            ("name".to_owned(), AttributeValue::S(self.name.clone())),
            ("email".to_owned(), AttributeValue::S(self.email.clone())),
            (
                "createdAt".to_owned(),
                AttributeValue::S(self.created_at.clone()),
            ),
            (
                "updatedAt".to_owned(),
                AttributeValue::S(self.updated_at.clone()),
            ),
        ])
    }

    fn from_item(item: &HashMap<String, AttributeValue>) -> Option<Self> {
        let field = |key: &str| item.get(key)?.as_s().ok().cloned();
        Some(Self {
            userid: field("userid")?,
            name: field("name")?,
            email: field("email")?,
            created_at: field("createdAt")?,
            updated_at: field("updatedAt")?,
        })
    }
}

/// Body of `POST /users`.
#[derive(Deserialize)]
struct CreateUserRequest {
    name: String,
    email: String,
}

/// Body of `PUT /users/{userid}`. Other fields (such as `userid` or `createdAt` from a record the
/// client read earlier) are ignored.
#[derive(Deserialize)]
struct UpdateUserRequest {
    name: Option<String>,
    email: Option<String>,
}

/// An error that maps to an HTTP status and a JSON `{"message": ...}` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    BadRequest(String),
    NotFound,
    MethodNotAllowed,
    Conflict(String),
    UnsupportedMediaType,
    Internal,
}

impl ApiError {
    fn status(&self) -> i64 {
        match self {
            Self::BadRequest(_) => 400,
            Self::NotFound => 404,
            Self::MethodNotAllowed => 405,
            Self::Conflict(_) => 409,
            Self::UnsupportedMediaType => 415,
            Self::Internal => 500,
        }
    }

    fn message(&self) -> &str {
        match self {
            Self::BadRequest(message) | Self::Conflict(message) => message,
            Self::NotFound => "user not found",
            Self::MethodNotAllowed => "method not allowed",
            Self::UnsupportedMediaType => "request body must be JSON text",
            Self::Internal => "internal server error",
        }
    }

    fn into_response(self) -> ApiGatewayProxyResponse {
        json_response(self.status(), &json!({ "message": self.message() }))
    }
}

/// Access to the users table. Built once in `main` and shared across invocations.
#[derive(Clone, Debug)]
pub struct UsersTable {
    client: Client,
    table_name: String,
}

impl UsersTable {
    pub fn new(client: Client, table_name: impl Into<String>) -> Self {
        Self {
            client,
            table_name: table_name.into(),
        }
    }

    async fn get(&self, userid: &str) -> Result<Option<User>, ApiError> {
        let output = self
            .client
            .get_item()
            .table_name(&self.table_name)
            .key("userid", AttributeValue::S(userid.to_owned()))
            .consistent_read(true)
            .send()
            .await
            .map_err(|err| {
                error!(error = ?err, operation = "GetItem", "DynamoDB call failed");
                ApiError::Internal
            })?;
        output.item().map(parse_item).transpose()
    }

    async fn list(&self) -> Result<Vec<User>, ApiError> {
        let mut users = Vec::new();
        let mut start_key: Option<HashMap<String, AttributeValue>> = None;
        loop {
            let output = self
                .client
                .scan()
                .table_name(&self.table_name)
                .set_exclusive_start_key(start_key.take())
                .send()
                .await
                .map_err(|err| {
                    error!(error = ?err, operation = "Scan", "DynamoDB call failed");
                    ApiError::Internal
                })?;
            for item in output.items() {
                users.push(parse_item(item)?);
            }
            match output.last_evaluated_key {
                Some(key) if !key.is_empty() => start_key = Some(key),
                _ => break,
            }
        }
        users.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.userid.cmp(&b.userid))
        });
        Ok(users)
    }

    /// Returns the IDs of users that have `email`, following pagination.
    async fn userids_with_email(&self, email: &str) -> Result<Vec<String>, ApiError> {
        let mut userids = Vec::new();
        let mut start_key: Option<HashMap<String, AttributeValue>> = None;
        loop {
            let output = self
                .client
                .query()
                .table_name(&self.table_name)
                .index_name(EMAIL_INDEX_NAME)
                .key_condition_expression("email = :email")
                .expression_attribute_values(":email", AttributeValue::S(email.to_owned()))
                .set_exclusive_start_key(start_key.take())
                .send()
                .await
                .map_err(|err| {
                    error!(error = ?err, operation = "Query", "DynamoDB call failed");
                    ApiError::Internal
                })?;
            userids.extend(
                output
                    .items()
                    .iter()
                    .filter_map(|item| item.get("userid")?.as_s().ok().cloned()),
            );
            match output.last_evaluated_key {
                Some(key) if !key.is_empty() => start_key = Some(key),
                _ => break,
            }
        }
        Ok(userids)
    }

    /// Fails with `409` when a user other than `except_userid` already has `email`.
    async fn ensure_email_available(
        &self,
        email: &str,
        except_userid: Option<&str>,
    ) -> Result<(), ApiError> {
        let taken = self
            .userids_with_email(email)
            .await?
            .iter()
            .any(|userid| Some(userid.as_str()) != except_userid);
        if taken {
            Err(ApiError::Conflict(
                "a user with this email already exists".to_owned(),
            ))
        } else {
            Ok(())
        }
    }

    /// Writes `user`. `must_exist` selects the condition: the record must already exist (update)
    /// or must not exist yet (create). A failed condition on update means the user was deleted
    /// in the meantime, which is reported as `404`.
    async fn put(&self, user: &User, must_exist: bool) -> Result<(), ApiError> {
        let condition = if must_exist {
            "attribute_exists(userid)"
        } else {
            "attribute_not_exists(userid)"
        };
        self.client
            .put_item()
            .table_name(&self.table_name)
            .set_item(Some(user.to_item()))
            .condition_expression(condition)
            .send()
            .await
            .map_err(|err| {
                let condition_failed = err
                    .as_service_error()
                    .is_some_and(|e| e.is_conditional_check_failed_exception());
                if must_exist && condition_failed {
                    ApiError::NotFound
                } else {
                    error!(error = ?err, operation = "PutItem", "DynamoDB call failed");
                    ApiError::Internal
                }
            })?;
        Ok(())
    }

    /// Deletes the user and reports whether it existed.
    async fn delete(&self, userid: &str) -> Result<bool, ApiError> {
        let output = self
            .client
            .delete_item()
            .table_name(&self.table_name)
            .key("userid", AttributeValue::S(userid.to_owned()))
            .return_values(ReturnValue::AllOld)
            .send()
            .await
            .map_err(|err| {
                error!(error = ?err, operation = "DeleteItem", "DynamoDB call failed");
                ApiError::Internal
            })?;
        Ok(output.attributes().is_some_and(|item| !item.is_empty()))
    }
}

fn parse_item(item: &HashMap<String, AttributeValue>) -> Result<User, ApiError> {
    User::from_item(item).ok_or_else(|| {
        let userid = item.get("userid").and_then(|v| v.as_s().ok());
        error!(userid = ?userid, "stored item is not a valid user record");
        ApiError::Internal
    })
}

/// Current time as an ISO 8601 UTC string, for example `2026-12-09T12:00:00Z`.
pub fn now_timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Trims `name` and checks that it is non-empty and not too long.
pub fn validate_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ApiError::BadRequest("name must not be empty".to_owned()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::BadRequest(format!(
            "name must be at most {MAX_NAME_CHARS} characters"
        )));
    }
    Ok(name.to_owned())
}

/// Trims and lowercases `email`, then applies a basic shape check: one `@`, a non-empty local
/// part, and a dotted domain with no empty labels or whitespace.
pub fn normalize_email(email: &str) -> Result<String, ApiError> {
    let email = email.trim().to_lowercase();
    let invalid = || ApiError::BadRequest("email is not a valid address".to_owned());
    if email.is_empty() || email.chars().count() > MAX_EMAIL_CHARS {
        return Err(invalid());
    }
    if email.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid());
    }
    let (local, domain) = email.split_once('@').ok_or_else(invalid)?;
    if local.is_empty() || domain.contains('@') {
        return Err(invalid());
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|label| label.is_empty()) {
        return Err(invalid());
    }
    Ok(email)
}

/// Parses and normalizes a `userid` path parameter.
fn parse_userid(request: &ApiGatewayProxyRequest) -> Result<String, ApiError> {
    let raw = request
        .path_parameters
        .get("userid")
        .ok_or(ApiError::NotFound)?;
    Uuid::parse_str(raw)
        .map(|id| id.hyphenated().to_string())
        .map_err(|_| ApiError::BadRequest("userid must be a UUID".to_owned()))
}

fn parse_body<T: DeserializeOwned>(request: &ApiGatewayProxyRequest) -> Result<T, ApiError> {
    if request.is_base64_encoded {
        return Err(ApiError::UnsupportedMediaType);
    }
    let body = request
        .body
        .as_deref()
        .filter(|body| !body.trim().is_empty())
        .ok_or_else(|| ApiError::BadRequest("request body is required".to_owned()))?;
    serde_json::from_str(body)
        .map_err(|err| ApiError::BadRequest(format!("request body is not valid: {err}")))
}

fn base_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers
}

fn json_response(status: i64, body: &impl Serialize) -> ApiGatewayProxyResponse {
    let mut headers = base_headers();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let mut response = ApiGatewayProxyResponse::default();
    response.status_code = status;
    response.headers = headers;
    response.body = Some(Body::Text(
        serde_json::to_string(body).unwrap_or_else(|_| "{}".to_owned()),
    ));
    response
}

fn no_content_response() -> ApiGatewayProxyResponse {
    let mut response = ApiGatewayProxyResponse::default();
    response.status_code = 204;
    response.headers = base_headers();
    response
}

async fn create_user(
    table: &UsersTable,
    request: &ApiGatewayProxyRequest,
) -> Result<ApiGatewayProxyResponse, ApiError> {
    let input: CreateUserRequest = parse_body(request)?;
    let name = validate_name(&input.name)?;
    let email = normalize_email(&input.email)?;
    table.ensure_email_available(&email, None).await?;

    let now = now_timestamp();
    let user = User {
        userid: Uuid::new_v4().to_string(),
        name,
        email,
        created_at: now.clone(),
        updated_at: now,
    };
    table.put(&user, false).await?;
    Ok(json_response(201, &user))
}

async fn update_user(
    table: &UsersTable,
    request: &ApiGatewayProxyRequest,
) -> Result<ApiGatewayProxyResponse, ApiError> {
    let userid = parse_userid(request)?;
    let input: UpdateUserRequest = parse_body(request)?;
    if input.name.is_none() && input.email.is_none() {
        return Err(ApiError::BadRequest(
            "provide at least one of name or email".to_owned(),
        ));
    }
    let name = input.name.as_deref().map(validate_name).transpose()?;
    let email = input.email.as_deref().map(normalize_email).transpose()?;

    let mut user = table.get(&userid).await?.ok_or(ApiError::NotFound)?;
    if let Some(email) = email {
        if email != user.email {
            table.ensure_email_available(&email, Some(&userid)).await?;
        }
        user.email = email;
    }
    if let Some(name) = name {
        user.name = name;
    }
    user.updated_at = now_timestamp();
    table.put(&user, true).await?;
    Ok(json_response(200, &user))
}

async fn route(
    table: &UsersTable,
    request: &ApiGatewayProxyRequest,
) -> Result<ApiGatewayProxyResponse, ApiError> {
    let resource = request.resource.as_deref().unwrap_or_default();
    match (resource, &request.http_method) {
        (USERS_RESOURCE, &Method::GET) => Ok(json_response(200, &table.list().await?)),
        (USERS_RESOURCE, &Method::POST) => create_user(table, request).await,
        (USER_RESOURCE, &Method::GET) => {
            let userid = parse_userid(request)?;
            let user = table.get(&userid).await?.ok_or(ApiError::NotFound)?;
            Ok(json_response(200, &user))
        }
        (USER_RESOURCE, &Method::PUT) => update_user(table, request).await,
        (USER_RESOURCE, &Method::DELETE) => {
            let userid = parse_userid(request)?;
            if table.delete(&userid).await? {
                Ok(no_content_response())
            } else {
                Err(ApiError::NotFound)
            }
        }
        (USERS_RESOURCE | USER_RESOURCE, _) => Err(ApiError::MethodNotAllowed),
        _ => Err(ApiError::NotFound),
    }
}

/// Handles one API Gateway proxy request and logs a single summary line for it.
pub async fn handle(
    table: &UsersTable,
    request: &ApiGatewayProxyRequest,
) -> ApiGatewayProxyResponse {
    let response = route(table, request)
        .await
        .unwrap_or_else(ApiError::into_response);
    info!(
        method = %request.http_method,
        resource = request.resource.as_deref().unwrap_or_default(),
        path = request.path.as_deref().unwrap_or_default(),
        request_id = request.request_context.request_id.as_deref().unwrap_or_default(),
        status = response.status_code,
        "request handled"
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_email_lowercases_and_trims() {
        assert_eq!(
            normalize_email("  Ada.Lovelace@Example.COM ").unwrap(),
            "ada.lovelace@example.com"
        );
    }

    #[test]
    fn normalize_email_rejects_bad_shapes() {
        for bad in [
            "",
            "no-at-sign",
            "@example.com",
            "a@b",
            "a@@example.com",
            "a@example..com",
            "a@.example.com",
            "a b@example.com",
            "a@example.com.",
        ] {
            assert!(normalize_email(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn validate_name_trims_and_limits_length() {
        assert_eq!(validate_name("  Ada  ").unwrap(), "Ada");
        assert!(validate_name("   ").is_err());
        assert!(validate_name(&"x".repeat(MAX_NAME_CHARS)).is_ok());
        assert!(validate_name(&"x".repeat(MAX_NAME_CHARS + 1)).is_err());
    }

    #[test]
    fn timestamps_are_utc_seconds() {
        let ts = now_timestamp();
        assert!(ts.ends_with('Z'), "{ts}");
        assert!(chrono::DateTime::parse_from_rfc3339(&ts).is_ok());
        assert_eq!(ts.len(), "2026-12-09T12:00:00Z".len());
    }

    #[test]
    fn user_round_trips_through_item() {
        let user = User {
            userid: Uuid::new_v4().to_string(),
            name: "Ada".to_owned(),
            email: "ada@example.com".to_owned(),
            created_at: "2026-12-09T12:00:00Z".to_owned(),
            updated_at: "2026-12-09T12:00:00Z".to_owned(),
        };
        assert_eq!(User::from_item(&user.to_item()), Some(user));
    }
}
