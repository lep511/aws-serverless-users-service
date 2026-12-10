//! HTTP client for the deployed Users Service REST API.

use std::fmt;
use std::time::{Duration, Instant};

use reqwest::{Method, RequestBuilder, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};

use crate::error::hinted;

/// A user record as the API returns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub userid: String,
    pub name: String,
    pub email: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Body of `POST /users`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NewUser {
    pub name: String,
    pub email: String,
}

/// Body of `PUT /users/{userid}`; only the fields that are set are sent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct UserChanges {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

impl UserChanges {
    pub fn is_empty(&self) -> bool {
        self.name.is_none() && self.email.is_none()
    }
}

/// A failed API call.
#[derive(Debug)]
pub enum ApiError {
    /// 401: missing, invalid, or expired token.
    Unauthorized,
    /// 403 from the authorizer's policy or API Gateway.
    Forbidden(String),
    /// 403 `Missing Authentication Token`: API Gateway has no such route.
    RouteNotFound,
    BadRequest(String),
    NotFound(String),
    Conflict(String),
    Server {
        status: u16,
        message: String,
    },
    Unexpected {
        status: u16,
        message: String,
    },
    Transport(reqwest::Error),
    InvalidResponse(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => f.write_str("the API rejected the access token (401)"),
            Self::Forbidden(message) => write!(f, "access denied (403): {message}"),
            Self::RouteNotFound => {
                f.write_str("the API has no such route (403 Missing Authentication Token)")
            }
            Self::BadRequest(message) => write!(f, "invalid request: {message}"),
            Self::NotFound(message) => write!(f, "{message}"),
            Self::Conflict(message) => write!(f, "{message}"),
            Self::Server { status, message } => write!(f, "server error ({status}): {message}"),
            Self::Unexpected { status, message } => {
                write!(f, "unexpected response ({status}): {message}")
            }
            Self::Transport(err) => write!(f, "could not reach the API: {err}"),
            Self::InvalidResponse(message) => write!(f, "unexpected response body: {message}"),
        }
    }
}

impl std::error::Error for ApiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(err) => err.source(),
            _ => None,
        }
    }
}

impl ApiError {
    /// Converts to an `anyhow::Error`, adding a hint where one helps.
    pub fn into_cli_error(self) -> anyhow::Error {
        let hint = match &self {
            Self::Unauthorized => {
                Some("run `login` to sign in again (the API accepts access tokens only)")
            }
            Self::RouteNotFound => {
                Some("check api.url; right after a deployment, wait 30 seconds and retry")
            }
            Self::Transport(_) => Some("check api.url and your network connection"),
            _ => None,
        };
        match hint {
            Some(hint) => hinted(self.to_string(), hint),
            None => self.into(),
        }
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    message: Option<String>,
}

/// Calls `/users` on one API stage.
#[derive(Clone, Debug)]
pub struct UsersApi {
    http: reqwest::Client,
    base: Url,
}

impl UsersApi {
    /// `base_url` is the stage URL, for example `https://abc123.execute-api.<region>.amazonaws.com/prod`.
    pub fn new(base_url: &str, timeout: Duration) -> anyhow::Result<Self> {
        let base = Url::parse(base_url)?;
        if base.cannot_be_a_base() {
            anyhow::bail!("api.url `{base_url}` cannot be used as a base URL");
        }
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .user_agent(concat!("users-cli/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { http, base })
    }

    pub fn base_url(&self) -> &Url {
        &self.base
    }

    /// `<base>/users` or `<base>/users/<userid>`, with the ID percent-encoded as one segment.
    pub fn users_url(&self, userid: Option<&str>) -> Url {
        let mut url = self.base.clone();
        {
            let mut segments = url
                .path_segments_mut()
                .expect("checked in UsersApi::new that the URL can be a base");
            segments.pop_if_empty().push("users");
            if let Some(id) = userid {
                segments.push(id);
            }
        }
        url
    }

    pub async fn list(&self, token: &str) -> Result<Vec<User>, ApiError> {
        let response = self.send(self.request(Method::GET, None, token)).await?;
        json(response).await
    }

    pub async fn get(&self, token: &str, userid: &str) -> Result<User, ApiError> {
        let response = self
            .send(self.request(Method::GET, Some(userid), token))
            .await?;
        json(response).await
    }

    pub async fn create(&self, token: &str, user: &NewUser) -> Result<User, ApiError> {
        let response = self
            .send(self.request(Method::POST, None, token).json(user))
            .await?;
        json(response).await
    }

    pub async fn update(
        &self,
        token: &str,
        userid: &str,
        changes: &UserChanges,
    ) -> Result<User, ApiError> {
        let response = self
            .send(self.request(Method::PUT, Some(userid), token).json(changes))
            .await?;
        json(response).await
    }

    pub async fn delete(&self, token: &str, userid: &str) -> Result<(), ApiError> {
        self.send(self.request(Method::DELETE, Some(userid), token))
            .await
            .map(|_| ())
    }

    /// Sends the unauthenticated CORS preflight (`OPTIONS /users`) to check that the API answers.
    pub async fn ping(&self) -> Result<(StatusCode, Duration), ApiError> {
        let started = Instant::now();
        let response = self
            .http
            .request(Method::OPTIONS, self.users_url(None))
            .header("Origin", "https://users-cli.invalid")
            .header("Access-Control-Request-Method", "GET")
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(ApiError::Transport)?;
        Ok((response.status(), started.elapsed()))
    }

    fn request(&self, method: Method, userid: Option<&str>, token: &str) -> RequestBuilder {
        self.http
            .request(method, self.users_url(userid))
            .bearer_auth(token)
            .header("Accept", "application/json")
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, ApiError> {
        let response = request.send().await.map_err(ApiError::Transport)?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = response.text().await.unwrap_or_default();
        let message = serde_json::from_str::<ErrorBody>(&body)
            .ok()
            .and_then(|parsed| parsed.message)
            .unwrap_or_else(|| body.trim().to_owned());
        Err(match status.as_u16() {
            401 => ApiError::Unauthorized,
            403 if message == "Missing Authentication Token" => ApiError::RouteNotFound,
            403 => ApiError::Forbidden(message),
            400 => ApiError::BadRequest(message),
            404 => ApiError::NotFound(message),
            409 => ApiError::Conflict(message),
            code @ 500.. => ApiError::Server {
                status: code,
                message,
            },
            code => ApiError::Unexpected {
                status: code,
                message,
            },
        })
    }
}

async fn json<T: serde::de::DeserializeOwned>(response: Response) -> Result<T, ApiError> {
    let body = response.bytes().await.map_err(ApiError::Transport)?;
    serde_json::from_slice(&body).map_err(|err| ApiError::InvalidResponse(err.to_string()))
}
