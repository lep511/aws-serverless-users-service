//! Lambda TOKEN authorizer for the Users Service API.
//!
//! Accepts only Cognito **access** tokens issued to the configured app client:
//!
//! - the signature must verify with RS256 against a key from the user pool's JWKS (matched by `kid`)
//! - `iss` must equal the user pool issuer, and `exp` must be in the future
//! - `token_use` must be `access`, and `client_id` must be the app client
//!
//! Access tokens carry no `aud` claim, so audience validation is off. An accepted token gets a
//! policy that allows every method in the stage, so API Gateway can cache the result across
//! methods. A rejected token produces an error whose message is exactly `Unauthorized`, which API
//! Gateway turns into a `401`. The reason is logged; the token never is.

use std::time::{SystemTime, UNIX_EPOCH};

use aws_lambda_events::apigw::{
    ApiGatewayCustomAuthorizerPolicy, ApiGatewayCustomAuthorizerRequest,
    ApiGatewayCustomAuthorizerResponse,
};
use aws_lambda_events::event::iam::{IamPolicyEffect, IamPolicyStatement};
use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::jwk::{JwkSet, KeyAlgorithm};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use serde_json::json;
use tracing::{info, warn};

/// The only message API Gateway maps to a `401` for a TOKEN authorizer.
pub const UNAUTHORIZED: &str = "Unauthorized";

/// Which tokens to accept.
#[derive(Clone, Debug)]
pub struct AuthConfig {
    /// User pool issuer, `https://cognito-idp.<region>.amazonaws.com/<user pool id>`.
    pub issuer: String,
    /// App client ID that access tokens must be issued to.
    pub client_id: String,
}

impl AuthConfig {
    /// Location of the user pool's public signing keys.
    pub fn jwks_url(&self) -> String {
        format!(
            "{}/.well-known/jwks.json",
            self.issuer.trim_end_matches('/')
        )
    }
}

/// Claims read from a Cognito access token.
#[derive(Clone, Debug, Deserialize)]
pub struct AccessTokenClaims {
    pub sub: String,
    pub iss: String,
    pub exp: u64,
    pub token_use: String,
    /// Optional here so an ID token (which has `aud` instead) is reported as the wrong token type
    /// rather than as malformed; a missing `client_id` is still rejected below.
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
}

/// Why a token was rejected. Only the reason is logged, never the token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rejection {
    MissingToken,
    MalformedToken,
    UnsupportedAlgorithm,
    MissingKeyId,
    UnknownKeyId,
    InvalidSignature,
    Expired,
    WrongIssuer,
    NotAnAccessToken,
    WrongClient,
    InvalidClaims,
    InvalidMethodArn,
}

impl Rejection {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::MissingToken => "missing token",
            Self::MalformedToken => "malformed token",
            Self::UnsupportedAlgorithm => "algorithm is not RS256",
            Self::MissingKeyId => "token header has no kid",
            Self::UnknownKeyId => "kid not found in the user pool JWKS",
            Self::InvalidSignature => "signature does not verify",
            Self::Expired => "token expired",
            Self::WrongIssuer => "issuer does not match the user pool",
            Self::NotAnAccessToken => "token_use is not access",
            Self::WrongClient => "client_id does not match the app client",
            Self::InvalidClaims => "required claims are missing or invalid",
            Self::InvalidMethodArn => "method ARN is not an execute-api ARN",
        }
    }
}

fn now_epoch_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// Returns the token from an `Authorization` header value, with or without a `Bearer ` prefix.
pub fn extract_token(header_value: Option<&str>) -> Result<&str, Rejection> {
    let value = header_value.map(str::trim).unwrap_or_default();
    let token = match value.split_once(char::is_whitespace) {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("bearer") => rest.trim(),
        Some(_) => return Err(Rejection::MalformedToken),
        // A bare scheme ("Bearer " after trimming) carries no token.
        None if value.eq_ignore_ascii_case("bearer") => "",
        None => value,
    };
    if token.is_empty() {
        Err(Rejection::MissingToken)
    } else {
        Ok(token)
    }
}

/// Verifies a Cognito access token against `jwks` and `config`.
pub fn verify_access_token(
    token: &str,
    jwks: &JwkSet,
    config: &AuthConfig,
) -> Result<AccessTokenClaims, Rejection> {
    let header = decode_header(token).map_err(|_| Rejection::MalformedToken)?;
    if header.alg != Algorithm::RS256 {
        return Err(Rejection::UnsupportedAlgorithm);
    }
    let kid = header.kid.ok_or(Rejection::MissingKeyId)?;
    let jwk = jwks.find(&kid).ok_or(Rejection::UnknownKeyId)?;
    if jwk
        .common
        .key_algorithm
        .is_some_and(|alg| alg != KeyAlgorithm::RS256)
    {
        return Err(Rejection::UnsupportedAlgorithm);
    }
    let key = DecodingKey::from_jwk(jwk).map_err(|_| Rejection::UnknownKeyId)?;

    let mut validation = Validation::new(Algorithm::RS256);
    validation.algorithms = vec![Algorithm::RS256];
    validation.set_issuer(&[config.issuer.as_str()]);
    validation.set_required_spec_claims(&["exp", "iss", "sub"]);
    validation.validate_exp = true;
    validation.validate_nbf = true;
    validation.validate_aud = false; // access tokens have no `aud`; `client_id` is checked below
    validation.leeway = 0;

    let claims = decode::<AccessTokenClaims>(token, &key, &validation)
        .map_err(|err| match err.kind() {
            ErrorKind::InvalidSignature => Rejection::InvalidSignature,
            ErrorKind::ExpiredSignature | ErrorKind::ImmatureSignature => Rejection::Expired,
            ErrorKind::InvalidIssuer => Rejection::WrongIssuer,
            ErrorKind::InvalidAlgorithm => Rejection::UnsupportedAlgorithm,
            ErrorKind::MissingRequiredClaim(_) | ErrorKind::Json(_) => Rejection::InvalidClaims,
            _ => Rejection::MalformedToken,
        })?
        .claims;

    // Explicit checks, independent of the library's validation settings.
    if claims.iss != config.issuer {
        return Err(Rejection::WrongIssuer);
    }
    if claims.exp <= now_epoch_seconds() {
        return Err(Rejection::Expired);
    }
    if claims.token_use != "access" {
        return Err(Rejection::NotAnAccessToken);
    }
    if claims.client_id.as_deref() != Some(config.client_id.as_str()) {
        return Err(Rejection::WrongClient);
    }
    Ok(claims)
}

/// Turns a method ARN such as `arn:aws:execute-api:<region>:<account>:<api>/prod/GET/users` into
/// `arn:aws:execute-api:<region>:<account>:<api>/prod/*`, which covers every method in the stage.
pub fn stage_wildcard_arn(method_arn: &str) -> Option<String> {
    let mut parts = method_arn.splitn(3, '/');
    let api_arn = parts.next()?;
    let stage = parts.next()?;
    parts.next()?;
    let arn_fields: Vec<&str> = api_arn.split(':').collect();
    let valid = arn_fields.len() == 6
        && arn_fields[0] == "arn"
        && arn_fields[2] == "execute-api"
        && arn_fields.iter().all(|f| !f.is_empty())
        && !stage.is_empty();
    valid.then(|| format!("{api_arn}/{stage}/*"))
}

fn allow_policy(
    principal_id: &str,
    resource: String,
    context: serde_json::Value,
) -> ApiGatewayCustomAuthorizerResponse {
    let mut statement = IamPolicyStatement::default();
    statement.action = vec!["execute-api:Invoke".to_owned()];
    statement.effect = IamPolicyEffect::Allow;
    statement.resource = vec![resource];

    let mut policy = ApiGatewayCustomAuthorizerPolicy::default();
    policy.version = Some("2012-10-17".to_owned());
    policy.statement = vec![statement];

    let mut response = ApiGatewayCustomAuthorizerResponse::default();
    response.principal_id = Some(principal_id.to_owned());
    response.policy_document = policy;
    response.context = context;
    response
}

/// Verifies the request's token and builds the policy, or reports why it was rejected.
pub fn authorize(
    request: &ApiGatewayCustomAuthorizerRequest,
    jwks: &JwkSet,
    config: &AuthConfig,
) -> Result<ApiGatewayCustomAuthorizerResponse, Rejection> {
    let token = extract_token(request.authorization_token.as_deref())?;
    let claims = verify_access_token(token, jwks, config)?;
    let resource = request
        .method_arn
        .as_deref()
        .and_then(stage_wildcard_arn)
        .ok_or(Rejection::InvalidMethodArn)?;
    let context = json!({
        "sub": claims.sub,
        "username": claims.username.clone().unwrap_or_default(),
    });
    Ok(allow_policy(&claims.sub, resource, context))
}

/// Lambda handler body: logs one line and maps any rejection to the `Unauthorized` error.
pub fn handle(
    request: &ApiGatewayCustomAuthorizerRequest,
    jwks: &JwkSet,
    config: &AuthConfig,
) -> Result<ApiGatewayCustomAuthorizerResponse, lambda_runtime::Error> {
    match authorize(request, jwks, config) {
        Ok(response) => {
            info!(
                principal_id = response.principal_id.as_deref().unwrap_or_default(),
                "token accepted"
            );
            Ok(response)
        }
        Err(rejection) => {
            warn!(reason = rejection.reason(), "token rejected");
            Err(UNAUTHORIZED.into())
        }
    }
}

/// Downloads the user pool's JWKS.
pub async fn fetch_jwks(client: &reqwest::Client, url: &str) -> Result<JwkSet, reqwest::Error> {
    client
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .json::<JwkSet>()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARN: &str = "arn:aws:execute-api:region-1:123456789012:abc123";

    #[test]
    fn stage_wildcard_covers_every_method() {
        assert_eq!(
            stage_wildcard_arn(&format!("{ARN}/prod/GET/users")).as_deref(),
            Some(format!("{ARN}/prod/*").as_str())
        );
        assert_eq!(
            stage_wildcard_arn(&format!("{ARN}/prod/DELETE/users/6f1f4c1e")).as_deref(),
            Some(format!("{ARN}/prod/*").as_str())
        );
    }

    #[test]
    fn stage_wildcard_rejects_other_arns() {
        for bad in [
            "",
            "not-an-arn",
            &format!("{ARN}/prod"),
            "arn:aws:lambda:region-1:123456789012:function/prod/GET",
            "arn:aws:execute-api:region-1::abc123/prod/GET/users",
        ] {
            assert_eq!(stage_wildcard_arn(bad), None, "accepted {bad:?}");
        }
    }

    #[test]
    fn extract_token_handles_bearer_prefix() {
        assert_eq!(extract_token(Some("Bearer a.b.c")), Ok("a.b.c"));
        assert_eq!(extract_token(Some("bearer  a.b.c ")), Ok("a.b.c"));
        assert_eq!(extract_token(Some("a.b.c")), Ok("a.b.c"));
        assert_eq!(extract_token(None), Err(Rejection::MissingToken));
        assert_eq!(extract_token(Some("Bearer ")), Err(Rejection::MissingToken));
        assert_eq!(
            extract_token(Some("Basic abc")),
            Err(Rejection::MalformedToken)
        );
    }

    #[test]
    fn jwks_url_is_under_the_issuer() {
        let config = AuthConfig {
            issuer: "https://issuer.example/pool/".to_owned(),
            client_id: "client".to_owned(),
        };
        assert_eq!(
            config.jwks_url(),
            "https://issuer.example/pool/.well-known/jwks.json"
        );
    }
}
