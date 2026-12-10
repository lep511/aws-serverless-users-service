use aws_config::BehaviorVersion;
use aws_lambda_events::apigw::ApiGatewayProxyRequest;
use lambda_runtime::{Error, LambdaEvent, service_fn};
use users::UsersTable;

#[tokio::main]
async fn main() -> Result<(), Error> {
    lambda_runtime::tracing::init_default_subscriber();

    let table_name =
        std::env::var("USERS_TABLE_NAME").map_err(|_| "USERS_TABLE_NAME must be set")?;
    let config = aws_config::load_defaults(BehaviorVersion::latest()).await;
    let table = UsersTable::new(aws_sdk_dynamodb::Client::new(&config), table_name);
    let table = &table;

    lambda_runtime::run(service_fn(
        move |event: LambdaEvent<ApiGatewayProxyRequest>| async move {
            Ok::<_, Error>(users::handle(table, &event.payload).await)
        },
    ))
    .await
}
