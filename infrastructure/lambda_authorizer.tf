data "aws_iam_role" "authorizer_lambda" {
  name = "workshop-authorizer-lambda-role"
}

locals {
  authorizer_function_name = "${var.workshop_stack_base_name}-authorizer"
  authorizer_crate_dir     = "${local.project_root}/src/authorizer"

  # Rebuild only when the crate's manifest, the workspace manifest or lock file, or its sources change.
  authorizer_source_hash = sha256(join("\n", concat(
    [
      "Cargo.toml:${filesha256("${local.project_root}/Cargo.toml")}",
      "Cargo.lock:${filesha256("${local.project_root}/Cargo.lock")}",
      "src/authorizer/Cargo.toml:${filesha256("${local.authorizer_crate_dir}/Cargo.toml")}",
    ],
    [for f in sort(fileset("${local.authorizer_crate_dir}/src", "**")) : "src/authorizer/src/${f}:${filesha256("${local.authorizer_crate_dir}/src/${f}")}"],
  )))
}

resource "terraform_data" "authorizer_build" {
  # The build flags are part of the trigger, so changing them also forces a rebuild.
  triggers_replace = {
    sources   = local.authorizer_source_hash
    rustflags = local.lambda_rustflags
  }

  provisioner "local-exec" {
    working_dir = local.project_root
    command     = "cargo lambda build --release --arm64 -p authorizer"
    environment = {
      RUSTFLAGS = local.lambda_rustflags
    }
  }
}

data "archive_file" "authorizer" {
  type        = "zip"
  source_file = "${local.project_root}/target/lambda/authorizer/bootstrap"
  output_path = "${local.project_root}/build/authorizer.zip"

  depends_on = [terraform_data.authorizer_build]
}

resource "aws_cloudwatch_log_group" "authorizer" {
  name              = "/aws/lambda/${local.authorizer_function_name}"
  retention_in_days = 30

  tags = {
    Name = "/aws/lambda/${local.authorizer_function_name}"
  }
}

resource "aws_lambda_function" "authorizer" {
  function_name    = local.authorizer_function_name
  description      = "Users Service API token authorizer (Cognito access tokens)"
  role             = data.aws_iam_role.authorizer_lambda.arn
  runtime          = "provided.al2023"
  handler          = "bootstrap"
  architectures    = ["arm64"]
  filename         = data.archive_file.authorizer.output_path
  source_code_hash = data.archive_file.authorizer.output_base64sha256
  memory_size      = 128
  timeout          = 10

  environment {
    variables = {
      COGNITO_ISSUER    = local.cognito_issuer
      COGNITO_CLIENT_ID = aws_cognito_user_pool_client.cli.id
    }
  }

  tracing_config {
    mode = "Active"
  }

  logging_config {
    log_format            = "JSON"
    application_log_level = "INFO"
    system_log_level      = "WARN"
    log_group             = aws_cloudwatch_log_group.authorizer.name
  }

  tags = {
    Name = local.authorizer_function_name
  }
}

resource "aws_lambda_permission" "authorizer_apigw" {
  statement_id  = "AllowApiGatewayInvokeAuthorizer"
  action        = "lambda:InvokeFunction"
  function_name = aws_lambda_function.authorizer.function_name
  principal     = "apigateway.amazonaws.com"
  source_arn    = "${aws_api_gateway_rest_api.users.execution_arn}/authorizers/${aws_api_gateway_authorizer.cognito.id}"
}
