//! Cognito sign-in with the client mocked through `aws-smithy-mocks`; no test calls Cognito.

mod common;

use aws_sdk_cognitoidentityprovider::Client;
use aws_sdk_cognitoidentityprovider::operation::initiate_auth::{
    InitiateAuthError, InitiateAuthOutput,
};
use aws_sdk_cognitoidentityprovider::operation::respond_to_auth_challenge::{
    RespondToAuthChallengeError, RespondToAuthChallengeOutput,
};
use aws_sdk_cognitoidentityprovider::operation::revoke_token::RevokeTokenOutput;
use aws_sdk_cognitoidentityprovider::types::error::{
    InvalidPasswordException, NotAuthorizedException, PasswordResetRequiredException,
    TooManyRequestsException, UserNotFoundException,
};
use aws_sdk_cognitoidentityprovider::types::{AuthenticationResultType, ChallengeNameType};
use aws_smithy_mocks::mock;
use common::{CLIENT_ID, USERNAME, auth_result, authenticator};
use users_cli::auth::{AuthError, SignIn};
use users_cli::error::hint_of;

#[tokio::test]
async fn sign_in_with_user_password_auth() {
    let rule = mock!(Client::initiate_auth)
        .match_requests(|input| {
            let params = input.auth_parameters().unwrap();
            input.client_id() == Some(CLIENT_ID)
                && input.auth_flow().map(|flow| flow.as_str()) == Some("USER_PASSWORD_AUTH")
                && params.get("USERNAME").map(String::as_str) == Some(USERNAME)
                && params.get("PASSWORD").map(String::as_str) == Some("correct horse")
        })
        .then_output(|| auth_result("access", Some("refresh"), 3600));
    let auth = authenticator(&[&rule]);

    let SignIn::Complete(tokens) = auth.sign_in(USERNAME, "correct horse").await.unwrap() else {
        panic!("expected tokens");
    };
    assert_eq!(tokens.access_token, "access");
    assert_eq!(tokens.refresh_token.as_deref(), Some("refresh"));
    assert_eq!(tokens.expires_in, 3600);
    assert_eq!(rule.num_calls(), 1);
}

#[tokio::test]
async fn temporary_password_asks_for_a_new_one() {
    let initiate = mock!(Client::initiate_auth).then_output(|| {
        InitiateAuthOutput::builder()
            .challenge_name(ChallengeNameType::NewPasswordRequired)
            .session("challenge-session")
            .build()
    });
    let respond = mock!(Client::respond_to_auth_challenge)
        .match_requests(|input| {
            let responses = input.challenge_responses().unwrap();
            input.session() == Some("challenge-session")
                && input.challenge_name() == Some(&ChallengeNameType::NewPasswordRequired)
                && responses.get("NEW_PASSWORD").map(String::as_str) == Some("N3w-password!")
                && responses.get("USERNAME").map(String::as_str) == Some(USERNAME)
        })
        .then_output(|| {
            RespondToAuthChallengeOutput::builder()
                .authentication_result(
                    AuthenticationResultType::builder()
                        .access_token("access")
                        .refresh_token("refresh")
                        .expires_in(3600)
                        .build(),
                )
                .build()
        });
    let auth = authenticator(&[&initiate, &respond]);

    let SignIn::NewPasswordRequired { session } = auth.sign_in(USERNAME, "temp").await.unwrap()
    else {
        panic!("expected the new-password challenge");
    };
    let tokens = auth
        .set_new_password(USERNAME, "N3w-password!", &session)
        .await
        .unwrap();
    assert_eq!(tokens.access_token, "access");
    assert_eq!(respond.num_calls(), 1);
}

#[tokio::test]
async fn other_challenges_are_reported_as_unsupported() {
    let rule = mock!(Client::initiate_auth).then_output(|| {
        InitiateAuthOutput::builder()
            .challenge_name(ChallengeNameType::SoftwareTokenMfa)
            .session("s")
            .build()
    });
    let auth = authenticator(&[&rule]);
    assert!(matches!(
        auth.sign_in(USERNAME, "pw").await.unwrap(),
        SignIn::UnsupportedChallenge(name) if name == "SOFTWARE_TOKEN_MFA"
    ));
}

#[tokio::test]
async fn sign_in_errors_are_explained() {
    let not_authorized = mock!(Client::initiate_auth).then_error(|| {
        InitiateAuthError::NotAuthorizedException(
            NotAuthorizedException::builder()
                .message("Incorrect username or password.")
                .build(),
        )
    });
    let err = authenticator(&[&not_authorized])
        .sign_in(USERNAME, "wrong")
        .await
        .err()
        .unwrap();
    assert_eq!(err, AuthError::InvalidCredentials);
    let cli_err = err.into_cli_error();
    assert_eq!(cli_err.to_string(), "incorrect username or password");
    assert!(hint_of(&cli_err).is_some());

    let unknown_user = mock!(Client::initiate_auth).then_error(|| {
        InitiateAuthError::UserNotFoundException(UserNotFoundException::builder().build())
    });
    assert_eq!(
        authenticator(&[&unknown_user])
            .sign_in(USERNAME, "pw")
            .await
            .err(),
        Some(AuthError::InvalidCredentials),
        "unknown users look like wrong passwords"
    );

    let reset = mock!(Client::initiate_auth).then_error(|| {
        InitiateAuthError::PasswordResetRequiredException(
            PasswordResetRequiredException::builder().build(),
        )
    });
    assert_eq!(
        authenticator(&[&reset]).sign_in(USERNAME, "pw").await.err(),
        Some(AuthError::PasswordResetRequired)
    );

    let throttled = mock!(Client::initiate_auth).then_error(|| {
        InitiateAuthError::TooManyRequestsException(TooManyRequestsException::builder().build())
    });
    assert_eq!(
        authenticator(&[&throttled])
            .sign_in(USERNAME, "pw")
            .await
            .err(),
        Some(AuthError::TooManyRequests)
    );
}

#[tokio::test]
async fn weak_new_password_is_rejected_with_cognitos_reason() {
    let rule = mock!(Client::respond_to_auth_challenge).then_error(|| {
        RespondToAuthChallengeError::InvalidPasswordException(
            InvalidPasswordException::builder()
                .message("Password did not conform with policy")
                .build(),
        )
    });
    let err = authenticator(&[&rule])
        .set_new_password(USERNAME, "short", "s")
        .await
        .err()
        .unwrap();
    assert_eq!(
        err,
        AuthError::InvalidPassword("Password did not conform with policy".to_owned())
    );
}

#[tokio::test]
async fn refresh_uses_the_refresh_token_flow() {
    let rule = mock!(Client::initiate_auth)
        .match_requests(|input| {
            input.auth_flow().map(|flow| flow.as_str()) == Some("REFRESH_TOKEN_AUTH")
                && input
                    .auth_parameters()
                    .and_then(|params| params.get("REFRESH_TOKEN"))
                    .map(String::as_str)
                    == Some("refresh")
        })
        .then_output(|| auth_result("new-access", None, 3600));
    let tokens = authenticator(&[&rule]).refresh("refresh").await.unwrap();
    assert_eq!(tokens.access_token, "new-access");
    assert_eq!(tokens.refresh_token, None);
}

#[tokio::test]
async fn rejected_refresh_token_means_the_session_expired() {
    let rule = mock!(Client::initiate_auth).then_error(|| {
        InitiateAuthError::NotAuthorizedException(
            NotAuthorizedException::builder()
                .message("Refresh Token has expired")
                .build(),
        )
    });
    let err = authenticator(&[&rule]).refresh("old").await.err().unwrap();
    assert_eq!(err, AuthError::SessionExpired);
    assert!(hint_of(&err.into_cli_error()).unwrap().contains("login"));
}

#[tokio::test]
async fn revoke_sends_the_refresh_token() {
    let rule = mock!(Client::revoke_token)
        .match_requests(|input| {
            input.token() == Some("refresh") && input.client_id() == Some(CLIENT_ID)
        })
        .then_output(|| RevokeTokenOutput::builder().build());
    authenticator(&[&rule]).revoke("refresh").await.unwrap();
    assert_eq!(rule.num_calls(), 1);
}
