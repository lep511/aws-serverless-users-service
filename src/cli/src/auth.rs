//! Sign-in against the deployed Cognito user pool's app client (public client, no secret).

use std::fmt;

use aws_config::{BehaviorVersion, Region};
use aws_sdk_cognitoidentityprovider::Client;
use aws_sdk_cognitoidentityprovider::error::{DisplayErrorContext, SdkError};
use aws_sdk_cognitoidentityprovider::operation::initiate_auth::{
    InitiateAuthError, InitiateAuthOutput,
};
use aws_sdk_cognitoidentityprovider::operation::respond_to_auth_challenge::RespondToAuthChallengeError;
use aws_sdk_cognitoidentityprovider::types::{
    AuthFlowType, AuthenticationResultType, ChallengeNameType,
};

use crate::config::region_from_user_pool_id;
use crate::error::hinted;

/// Tokens returned by Cognito. Not `Debug`, so they can't be printed by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Lifetime of the access token, in seconds.
    pub expires_in: u64,
}

/// The result of a username and password sign-in.
pub enum SignIn {
    Complete(Tokens),
    /// The user still has the temporary password an administrator set; Cognito wants a new one.
    NewPasswordRequired {
        session: String,
    },
    /// A challenge this CLI doesn't handle (for example MFA).
    UnsupportedChallenge(String),
}

/// Why Cognito refused a request, phrased for the person at the keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    InvalidCredentials,
    PasswordResetRequired,
    UserNotConfirmed,
    InvalidPassword(String),
    TooManyRequests,
    SessionExpired,
    Other(String),
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCredentials => f.write_str("incorrect username or password"),
            Self::PasswordResetRequired => f.write_str("this user must reset their password"),
            Self::UserNotConfirmed => f.write_str("this user is not confirmed"),
            Self::InvalidPassword(message) => write!(f, "the new password was rejected: {message}"),
            Self::TooManyRequests => f.write_str("too many sign-in attempts; wait and try again"),
            Self::SessionExpired => f.write_str("the session has expired"),
            Self::Other(message) => write!(f, "Cognito request failed: {message}"),
        }
    }
}

impl std::error::Error for AuthError {}

impl AuthError {
    /// Converts to an `anyhow::Error`, adding a hint where one helps.
    pub fn into_cli_error(self) -> anyhow::Error {
        let hint = match &self {
            Self::SessionExpired => Some("run `login` to sign in again"),
            Self::PasswordResetRequired | Self::UserNotConfirmed => {
                Some("ask an administrator to set a new password for this user")
            }
            Self::InvalidCredentials => Some("check the email address and password, then retry"),
            _ => None,
        };
        match hint {
            Some(hint) => hinted(self.to_string(), hint),
            None => self.into(),
        }
    }
}

/// Calls Cognito's public sign-in APIs for one app client.
#[derive(Clone, Debug)]
pub struct Authenticator {
    client: Client,
    client_id: String,
}

impl Authenticator {
    pub fn new(client: Client, client_id: impl Into<String>) -> Self {
        Self {
            client,
            client_id: client_id.into(),
        }
    }

    /// Builds a client from the default AWS configuration. The region comes from `AWS_REGION`
    /// (or the rest of the default chain), falling back to the region in the user pool ID.
    pub async fn from_env(client_id: &str, user_pool_id: Option<&str>) -> anyhow::Result<Self> {
        let shared = aws_config::defaults(BehaviorVersion::latest()).load().await;
        let mut builder = aws_sdk_cognitoidentityprovider::config::Builder::from(&shared);
        if shared.region().is_none() {
            let region = user_pool_id
                .and_then(region_from_user_pool_id)
                .ok_or_else(|| {
                    hinted(
                        "no AWS region is configured",
                        "set AWS_REGION, or set cognito.user_pool_id in the config file",
                    )
                })?;
            builder = builder.region(Region::new(region.to_owned()));
        }
        Ok(Self::new(Client::from_conf(builder.build()), client_id))
    }

    /// Signs in with `USER_PASSWORD_AUTH`.
    pub async fn sign_in(&self, username: &str, password: &str) -> Result<SignIn, AuthError> {
        let output = self
            .client
            .initiate_auth()
            .client_id(&self.client_id)
            .auth_flow(AuthFlowType::UserPasswordAuth)
            .auth_parameters("USERNAME", username)
            .auth_parameters("PASSWORD", password)
            .send()
            .await
            .map_err(|err| map_initiate_error(err, false))?;
        Ok(sign_in_result(output))
    }

    /// Answers the `NEW_PASSWORD_REQUIRED` challenge with the user's chosen password.
    pub async fn set_new_password(
        &self,
        username: &str,
        new_password: &str,
        session: &str,
    ) -> Result<Tokens, AuthError> {
        let output = self
            .client
            .respond_to_auth_challenge()
            .client_id(&self.client_id)
            .challenge_name(ChallengeNameType::NewPasswordRequired)
            .session(session)
            .challenge_responses("USERNAME", username)
            .challenge_responses("NEW_PASSWORD", new_password)
            .send()
            .await
            .map_err(map_challenge_error)?;
        output
            .authentication_result()
            .map(tokens_from)
            .transpose()?
            .ok_or_else(|| AuthError::Other("Cognito returned no tokens".to_owned()))
    }

    /// Gets a new access token with a refresh token (`REFRESH_TOKEN_AUTH`).
    pub async fn refresh(&self, refresh_token: &str) -> Result<Tokens, AuthError> {
        let output = self
            .client
            .initiate_auth()
            .client_id(&self.client_id)
            .auth_flow(AuthFlowType::RefreshTokenAuth)
            .auth_parameters("REFRESH_TOKEN", refresh_token)
            .send()
            .await
            .map_err(|err| map_initiate_error(err, true))?;
        match output.authentication_result() {
            Some(result) => tokens_from(result),
            None => Err(AuthError::SessionExpired),
        }
    }

    /// Revokes a refresh token and the access tokens issued from it.
    pub async fn revoke(&self, refresh_token: &str) -> Result<(), AuthError> {
        self.client
            .revoke_token()
            .client_id(&self.client_id)
            .token(refresh_token)
            .send()
            .await
            .map(|_| ())
            .map_err(|err| AuthError::Other(DisplayErrorContext(&err).to_string()))
    }
}

fn sign_in_result(output: InitiateAuthOutput) -> SignIn {
    if let Some(result) = output.authentication_result() {
        return match tokens_from(result) {
            Ok(tokens) => SignIn::Complete(tokens),
            Err(err) => SignIn::UnsupportedChallenge(err.to_string()),
        };
    }
    match (output.challenge_name(), output.session()) {
        (Some(ChallengeNameType::NewPasswordRequired), Some(session)) => {
            SignIn::NewPasswordRequired {
                session: session.to_owned(),
            }
        }
        (Some(challenge), _) => SignIn::UnsupportedChallenge(challenge.as_str().to_owned()),
        (None, _) => SignIn::UnsupportedChallenge("no tokens and no challenge".to_owned()),
    }
}

fn tokens_from(result: &AuthenticationResultType) -> Result<Tokens, AuthError> {
    let access_token = result
        .access_token()
        .ok_or_else(|| AuthError::Other("Cognito returned no access token".to_owned()))?;
    Ok(Tokens {
        access_token: access_token.to_owned(),
        refresh_token: result.refresh_token().map(str::to_owned),
        expires_in: u64::try_from(result.expires_in()).unwrap_or(0),
    })
}

fn map_initiate_error(err: SdkError<InitiateAuthError>, refreshing: bool) -> AuthError {
    match err.as_service_error() {
        Some(InitiateAuthError::NotAuthorizedException(_)) if refreshing => {
            AuthError::SessionExpired
        }
        Some(
            InitiateAuthError::NotAuthorizedException(_)
            | InitiateAuthError::UserNotFoundException(_),
        ) => AuthError::InvalidCredentials,
        Some(InitiateAuthError::PasswordResetRequiredException(_)) => {
            AuthError::PasswordResetRequired
        }
        Some(InitiateAuthError::UserNotConfirmedException(_)) => AuthError::UserNotConfirmed,
        Some(InitiateAuthError::TooManyRequestsException(_)) => AuthError::TooManyRequests,
        _ => AuthError::Other(DisplayErrorContext(&err).to_string()),
    }
}

fn map_challenge_error(err: SdkError<RespondToAuthChallengeError>) -> AuthError {
    match err.as_service_error() {
        Some(RespondToAuthChallengeError::InvalidPasswordException(inner)) => {
            AuthError::InvalidPassword(inner.message().unwrap_or("too weak").to_owned())
        }
        Some(RespondToAuthChallengeError::NotAuthorizedException(_)) => AuthError::SessionExpired,
        Some(RespondToAuthChallengeError::TooManyRequestsException(_)) => {
            AuthError::TooManyRequests
        }
        _ => AuthError::Other(DisplayErrorContext(&err).to_string()),
    }
}
