output "region" {
  description = "Region the stack is deployed in (from AWS_REGION)."
  value       = data.aws_region.current.region
}

output "api_id" {
  description = "ID of the REST API."
  value       = aws_api_gateway_rest_api.users.id
}

output "api_url" {
  description = "Base URL of the prod stage; resources are under /users."
  value       = aws_api_gateway_stage.prod.invoke_url
}

output "users_table_name" {
  description = "DynamoDB table holding user records."
  value       = aws_dynamodb_table.users.name
}

output "users_function_name" {
  description = "Users Lambda function name."
  value       = aws_lambda_function.users.function_name
}

output "cognito_user_pool_id" {
  description = "Cognito user pool for API callers."
  value       = aws_cognito_user_pool.users.id
}

output "cognito_app_client_id" {
  description = "App client to sign in with (USER_PASSWORD_AUTH or SRP)."
  value       = aws_cognito_user_pool_client.cli.id
}
