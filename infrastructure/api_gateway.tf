data "aws_iam_role" "apigw_cloudwatch" {
  name = "workshop-apigw-cloudwatch-role"
}

# Account-level setting that lets API Gateway write logs to CloudWatch.
resource "aws_api_gateway_account" "this" {
  cloudwatch_role_arn = data.aws_iam_role.apigw_cloudwatch.arn
}

locals {
  api_name = "${var.workshop_stack_base_name}-users-api"

  # Every method except OPTIONS goes through the Lambda TOKEN authorizer. Never NONE.
  api_authorization = "CUSTOM"

  cors_allow_headers = "'Content-Type,Authorization,X-Amz-Date,X-Amz-Security-Token,X-Api-Key'"

  api_resource_ids = {
    users = aws_api_gateway_resource.users.id
    user  = aws_api_gateway_resource.user.id
  }

  # Methods served by the users Lambda, keyed by a stable name.
  users_methods = {
    list_users  = { resource = "users", http_method = "GET" }
    create_user = { resource = "users", http_method = "POST" }
    get_user    = { resource = "user", http_method = "GET" }
    update_user = { resource = "user", http_method = "PUT" }
    delete_user = { resource = "user", http_method = "DELETE" }
  }

  cors_allow_methods = {
    users = "'GET,POST,OPTIONS'"
    user  = "'GET,PUT,DELETE,OPTIONS'"
  }
}

resource "aws_api_gateway_rest_api" "users" {
  name        = local.api_name
  description = "Users Service REST API"

  endpoint_configuration {
    types = ["REGIONAL"]
  }

  tags = {
    Name = local.api_name
  }
}

resource "aws_api_gateway_resource" "users" {
  rest_api_id = aws_api_gateway_rest_api.users.id
  parent_id   = aws_api_gateway_rest_api.users.root_resource_id
  path_part   = "users"
}

resource "aws_api_gateway_resource" "user" {
  rest_api_id = aws_api_gateway_rest_api.users.id
  parent_id   = aws_api_gateway_resource.users.id
  path_part   = "{userid}"
}

# --- Authorizer -----------------------------------------------------------------------------

resource "aws_api_gateway_authorizer" "cognito" {
  name                             = "${var.workshop_stack_base_name}-cognito-token"
  rest_api_id                      = aws_api_gateway_rest_api.users.id
  type                             = "TOKEN"
  authorizer_uri                   = aws_lambda_function.authorizer.invoke_arn
  identity_source                  = "method.request.header.Authorization"
  authorizer_result_ttl_in_seconds = 300

  # Headers that aren't shaped like "[Bearer ]<jwt>" get a 401 without invoking the Lambda.
  identity_validation_expression = "^([Bb]earer )?[-0-9A-Za-z_]+\\.[-0-9A-Za-z_]+\\.[-0-9A-Za-z_]+$"
}

# --- Lambda proxy methods -------------------------------------------------------------------

resource "aws_api_gateway_method" "users" {
  for_each = local.users_methods

  rest_api_id   = aws_api_gateway_rest_api.users.id
  resource_id   = local.api_resource_ids[each.value.resource]
  http_method   = each.value.http_method
  authorization = local.api_authorization
  authorizer_id = aws_api_gateway_authorizer.cognito.id

  request_parameters = each.value.resource == "user" ? { "method.request.path.userid" = true } : null
}

resource "aws_api_gateway_integration" "users" {
  for_each = local.users_methods

  rest_api_id             = aws_api_gateway_rest_api.users.id
  resource_id             = aws_api_gateway_method.users[each.key].resource_id
  http_method             = aws_api_gateway_method.users[each.key].http_method
  integration_http_method = "POST"
  type                    = "AWS_PROXY"
  uri                     = aws_lambda_function.users.invoke_arn
}

# --- CORS preflight (OPTIONS, no auth, mock integration) -------------------------------------

resource "aws_api_gateway_method" "cors" {
  for_each = local.cors_allow_methods

  rest_api_id   = aws_api_gateway_rest_api.users.id
  resource_id   = local.api_resource_ids[each.key]
  http_method   = "OPTIONS"
  authorization = "NONE"
}

resource "aws_api_gateway_integration" "cors" {
  for_each = local.cors_allow_methods

  rest_api_id = aws_api_gateway_rest_api.users.id
  resource_id = aws_api_gateway_method.cors[each.key].resource_id
  http_method = aws_api_gateway_method.cors[each.key].http_method
  type        = "MOCK"

  request_templates = {
    "application/json" = jsonencode({ statusCode = 200 })
  }
}

resource "aws_api_gateway_method_response" "cors" {
  for_each = local.cors_allow_methods

  rest_api_id = aws_api_gateway_rest_api.users.id
  resource_id = aws_api_gateway_method.cors[each.key].resource_id
  http_method = aws_api_gateway_method.cors[each.key].http_method
  status_code = "200"

  response_models = {
    "application/json" = "Empty"
  }

  response_parameters = {
    "method.response.header.Access-Control-Allow-Headers" = true
    "method.response.header.Access-Control-Allow-Methods" = true
    "method.response.header.Access-Control-Allow-Origin"  = true
  }
}

resource "aws_api_gateway_integration_response" "cors" {
  for_each = local.cors_allow_methods

  rest_api_id = aws_api_gateway_rest_api.users.id
  resource_id = aws_api_gateway_method.cors[each.key].resource_id
  http_method = aws_api_gateway_method.cors[each.key].http_method
  status_code = aws_api_gateway_method_response.cors[each.key].status_code

  response_parameters = {
    "method.response.header.Access-Control-Allow-Headers" = local.cors_allow_headers
    "method.response.header.Access-Control-Allow-Methods" = each.value
    "method.response.header.Access-Control-Allow-Origin"  = "'*'"
  }

  depends_on = [aws_api_gateway_integration.cors]
}

# CORS headers on API Gateway's own errors (403 from auth, throttling, 5xx), with the default body.
resource "aws_api_gateway_gateway_response" "cors" {
  for_each = toset(["DEFAULT_4XX", "DEFAULT_5XX"])

  rest_api_id   = aws_api_gateway_rest_api.users.id
  response_type = each.key

  response_parameters = {
    "gatewayresponse.header.Access-Control-Allow-Origin"  = "'*'"
    "gatewayresponse.header.Access-Control-Allow-Headers" = local.cors_allow_headers
    "gatewayresponse.header.Access-Control-Allow-Methods" = "'GET,POST,PUT,DELETE,OPTIONS'"
  }

  response_templates = {
    "application/json" = "{\"message\":$context.error.messageString}"
  }
}

# --- Deployment and stage --------------------------------------------------------------------

resource "aws_api_gateway_deployment" "users" {
  rest_api_id = aws_api_gateway_rest_api.users.id

  # Built from IDs and single attributes only, so a plan after an apply shows no changes.
  triggers = {
    redeployment = sha1(jsonencode([
      aws_api_gateway_resource.users.id,
      aws_api_gateway_resource.user.id,
      aws_api_gateway_authorizer.cognito.id,
      [for k, m in aws_api_gateway_method.users : [m.id, m.authorization, m.authorizer_id]],
      [for k, i in aws_api_gateway_integration.users : [i.id, i.uri]],
      [for k, m in aws_api_gateway_method.cors : m.id],
      [for k, i in aws_api_gateway_integration.cors : i.id],
      [for k, r in aws_api_gateway_integration_response.cors : [r.id, r.response_parameters]],
      [for k, r in aws_api_gateway_gateway_response.cors : r.id],
    ]))
  }

  lifecycle {
    create_before_destroy = true
  }

  depends_on = [
    aws_api_gateway_integration.users,
    aws_api_gateway_integration.cors,
    aws_api_gateway_integration_response.cors,
    aws_api_gateway_gateway_response.cors,
  ]
}

resource "aws_cloudwatch_log_group" "api_access" {
  name              = "/aws/apigateway/${local.api_name}/prod"
  retention_in_days = 30

  tags = {
    Name = "/aws/apigateway/${local.api_name}/prod"
  }
}

resource "aws_api_gateway_stage" "prod" {
  rest_api_id          = aws_api_gateway_rest_api.users.id
  deployment_id        = aws_api_gateway_deployment.users.id
  stage_name           = "prod"
  xray_tracing_enabled = true

  access_log_settings {
    destination_arn = aws_cloudwatch_log_group.api_access.arn
    format = jsonencode({
      requestId          = "$context.requestId"
      extendedRequestId  = "$context.extendedRequestId"
      requestTime        = "$context.requestTime"
      sourceIp           = "$context.identity.sourceIp"
      userAgent          = "$context.identity.userAgent"
      httpMethod         = "$context.httpMethod"
      resourcePath       = "$context.resourcePath"
      path               = "$context.path"
      protocol           = "$context.protocol"
      status             = "$context.status"
      responseLength     = "$context.responseLength"
      responseLatency    = "$context.responseLatency"
      integrationStatus  = "$context.integration.status"
      integrationLatency = "$context.integration.latency"
      errorMessage       = "$context.error.message"
      principalId        = "$context.authorizer.principalId"
      xrayTraceId        = "$context.xrayTraceId"
    })
  }

  tags = {
    Name = "${local.api_name}-prod"
  }

  depends_on = [aws_api_gateway_account.this]
}
