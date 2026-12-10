//! Authorizer tests. Tokens are signed with test-only RSA keys from `tests/fixtures/`, and the
//! JWKS is built from them locally, so no test calls Cognito.

use std::time::{SystemTime, UNIX_EPOCH};

use authorizer::{AuthConfig, Rejection, UNAUTHORIZED, authorize, handle, verify_access_token};
use aws_lambda_events::apigw::ApiGatewayCustomAuthorizerRequest;
use jsonwebtoken::jwk::{Jwk, JwkSet};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};

const TEST_KEY_PEM: &str = include_str!("fixtures/test_signing_key.pem");
const OTHER_KEY_PEM: &str = include_str!("fixtures/other_signing_key.pem");
const KID: &str = "test-kid";
const CLIENT_ID: &str = "test-app-client";
const SUB: &str = "8b1c6f5e-1111-4a2b-9c3d-000000000001";

/// Region for test values: `AWS_REGION` when set, otherwise a placeholder (test code only).
fn test_region() -> String {
    std::env::var("AWS_REGION").unwrap_or_else(|_| "us-east-1".to_owned())
}

fn config() -> AuthConfig {
    let region = test_region();
    AuthConfig {
        issuer: format!("https://cognito-idp.{region}.amazonaws.com/{region}_TestPool"),
        client_id: CLIENT_ID.to_owned(),
    }
}

fn method_arn() -> String {
    format!(
        "arn:aws:execute-api:{}:123456789012:abc123/prod/GET/users",
        test_region()
    )
}

fn signing_key(pem: &str) -> EncodingKey {
    EncodingKey::from_rsa_pem(pem.as_bytes()).expect("fixture key")
}

fn jwks() -> JwkSet {
    let mut jwk = Jwk::from_encoding_key(&signing_key(TEST_KEY_PEM), Algorithm::RS256)
        .expect("JWK from fixture key");
    jwk.common.key_id = Some(KID.to_owned());
    JwkSet { keys: vec![jwk] }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn access_claims() -> Value {
    json!({
        "sub": SUB,
        "iss": config().issuer,
        "client_id": CLIENT_ID,
        "token_use": "access",
        "scope": "aws.cognito.signin.user.admin",
        "username": "ada",
        "iat": now() - 10,
        "auth_time": now() - 10,
        "exp": now() + 3600,
    })
}

fn sign_with(claims: &Value, pem: &str, kid: Option<&str>) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = kid.map(str::to_owned);
    encode(&header, claims, &signing_key(pem)).expect("signed token")
}

fn sign(claims: &Value) -> String {
    sign_with(claims, TEST_KEY_PEM, Some(KID))
}

fn with(claims: Value, key: &str, value: Value) -> Value {
    let mut claims = claims;
    claims[key] = value;
    claims
}

fn without(claims: Value, key: &str) -> Value {
    let mut claims = claims;
    claims.as_object_mut().unwrap().remove(key);
    claims
}

fn request(authorization: Option<String>) -> ApiGatewayCustomAuthorizerRequest {
    serde_json::from_value(json!({
        "type": "TOKEN",
        "authorizationToken": authorization,
        "methodArn": method_arn(),
    }))
    .expect("authorizer event")
}

fn rejection_for(token: &str) -> Rejection {
    verify_access_token(token, &jwks(), &config()).expect_err("token should be rejected")
}

#[test]
fn valid_access_token_gets_a_stage_wide_allow_policy() {
    let token = sign(&access_claims());
    let response = handle(
        &request(Some(format!("Bearer {token}"))),
        &jwks(),
        &config(),
    )
    .expect("token accepted");

    assert_eq!(response.principal_id.as_deref(), Some(SUB));
    let policy = serde_json::to_value(&response.policy_document).unwrap();
    assert_eq!(policy["Version"], "2012-10-17");
    assert_eq!(policy["Statement"][0]["Effect"], "Allow");
    assert_eq!(
        policy["Statement"][0]["Action"],
        json!(["execute-api:Invoke"])
    );
    assert_eq!(
        policy["Statement"][0]["Resource"],
        json!([format!(
            "arn:aws:execute-api:{}:123456789012:abc123/prod/*",
            test_region()
        )])
    );
    assert_eq!(response.context["sub"], SUB);
    assert_eq!(response.context["username"], "ada");
}

#[test]
fn token_without_bearer_prefix_is_accepted() {
    let token = sign(&access_claims());
    assert!(authorize(&request(Some(token)), &jwks(), &config()).is_ok());
}

#[test]
fn rejected_tokens_return_exactly_unauthorized() {
    let expired = sign(&with(access_claims(), "exp", json!(now() - 1)));
    for authorization in [
        None,
        Some(String::new()),
        Some("Bearer ".to_owned()),
        Some("Bearer not.a.jwt".to_owned()),
        Some(format!("Basic {}", sign(&access_claims()))),
        Some(format!("Bearer {expired}")),
    ] {
        let err =
            handle(&request(authorization.clone()), &jwks(), &config()).expect_err("rejected");
        assert_eq!(err.to_string(), UNAUTHORIZED, "for {authorization:?}");
    }
}

#[test]
fn expired_token_is_rejected() {
    let token = sign(&with(access_claims(), "exp", json!(now() - 1)));
    assert_eq!(rejection_for(&token), Rejection::Expired);
}

#[test]
fn token_from_another_issuer_is_rejected() {
    let token = sign(&with(
        access_claims(),
        "iss",
        json!("https://cognito-idp.example.invalid/other-pool"),
    ));
    assert_eq!(rejection_for(&token), Rejection::WrongIssuer);
}

#[test]
fn id_token_is_rejected() {
    // Shaped like a real Cognito ID token: `aud` instead of `client_id`.
    let id_token = with(
        with(
            without(access_claims(), "client_id"),
            "token_use",
            json!("id"),
        ),
        "aud",
        json!(CLIENT_ID),
    );
    assert_eq!(rejection_for(&sign(&id_token)), Rejection::NotAnAccessToken);
}

#[test]
fn token_for_another_client_is_rejected() {
    let token = sign(&with(access_claims(), "client_id", json!("other-client")));
    assert_eq!(rejection_for(&token), Rejection::WrongClient);
}

#[test]
fn token_signed_by_another_key_is_rejected() {
    let forged = sign_with(&access_claims(), OTHER_KEY_PEM, Some(KID));
    assert_eq!(rejection_for(&forged), Rejection::InvalidSignature);
}

#[test]
fn tampered_payload_is_rejected() {
    let token = sign(&access_claims());
    let other = sign(&with(access_claims(), "sub", json!("someone-else")));
    let mut parts: Vec<&str> = token.split('.').collect();
    parts[1] = other.split('.').nth(1).unwrap();
    assert_eq!(rejection_for(&parts.join(".")), Rejection::InvalidSignature);
}

#[test]
fn unknown_or_missing_kid_is_rejected() {
    let unknown = sign_with(&access_claims(), TEST_KEY_PEM, Some("rotated-away"));
    assert_eq!(rejection_for(&unknown), Rejection::UnknownKeyId);
    let missing = sign_with(&access_claims(), TEST_KEY_PEM, None);
    assert_eq!(rejection_for(&missing), Rejection::MissingKeyId);
}

#[test]
fn non_rs256_token_is_rejected() {
    let mut header = Header::new(Algorithm::HS256);
    header.kid = Some(KID.to_owned());
    let token = encode(
        &header,
        &access_claims(),
        &EncodingKey::from_secret(b"not-the-user-pool").unwrap(),
    )
    .unwrap();
    assert_eq!(rejection_for(&token), Rejection::UnsupportedAlgorithm);
}

#[test]
fn token_missing_required_claims_is_rejected() {
    for claim in ["exp", "sub", "token_use"] {
        let token = sign(&without(access_claims(), claim));
        assert!(
            matches!(
                rejection_for(&token),
                Rejection::InvalidClaims | Rejection::MalformedToken
            ),
            "accepted a token without {claim}"
        );
    }
    let no_client = sign(&without(access_claims(), "client_id"));
    assert_eq!(rejection_for(&no_client), Rejection::WrongClient);
}

#[test]
fn invalid_method_arn_is_rejected() {
    let mut event = request(Some(sign(&access_claims())));
    event.method_arn = Some("arn:aws:lambda:somewhere".to_owned());
    assert_eq!(
        authorize(&event, &jwks(), &config()).unwrap_err(),
        Rejection::InvalidMethodArn
    );
}
