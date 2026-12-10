use std::time::Duration;

use authorizer::AuthConfig;
use aws_lambda_events::apigw::ApiGatewayCustomAuthorizerRequest;
use jsonwebtoken::jwk::JwkSet;
use lambda_runtime::{Error, LambdaEvent, service_fn};
use tokio::sync::OnceCell;
use tracing::error;

/// The user pool's signing keys, fetched on first use and reused by warm invocations.
static JWKS: OnceCell<JwkSet> = OnceCell::const_new();

fn required_env(name: &str) -> Result<String, Error> {
    std::env::var(name).map_err(|_| format!("{name} must be set").into())
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    lambda_runtime::tracing::init_default_subscriber();

    let config = AuthConfig {
        issuer: required_env("COGNITO_ISSUER")?,
        client_id: required_env("COGNITO_CLIENT_ID")?,
    };
    let jwks_url = config.jwks_url();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;

    let (config, jwks_url, http) = (&config, jwks_url.as_str(), &http);
    lambda_runtime::run(service_fn(
        move |event: LambdaEvent<ApiGatewayCustomAuthorizerRequest>| async move {
            let jwks = JWKS
                .get_or_try_init(|| authorizer::fetch_jwks(http, jwks_url))
                .await
                .map_err(|err| {
                    error!(error = ?err, "failed to fetch the user pool JWKS");
                    Error::from("JWKS unavailable")
                })?;
            authorizer::handle(&event.payload, jwks, config)
        },
    ))
    .await
}
