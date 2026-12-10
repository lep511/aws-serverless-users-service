data "aws_iam_role" "users_lambda" {
  name = "workshop-users-lambda-role"
}

locals {
  users_function_name = "${var.workshop_stack_base_name}-users"
  users_crate_dir     = "${local.project_root}/src/users"

  # Rebuild only when the crate's manifest, the workspace manifest or lock file, or its sources change.
  users_source_hash = sha256(join("\n", concat(
    [
      "Cargo.toml:${filesha256("${local.project_root}/Cargo.toml")}",
      "Cargo.lock:${filesha256("${local.project_root}/Cargo.lock")}",
      "src/users/Cargo.toml:${filesha256("${local.users_crate_dir}/Cargo.toml")}",
    ],
    [for f in sort(fileset("${local.users_crate_dir}/src", "**")) : "src/users/src/${f}:${filesha256("${local.users_crate_dir}/src/${f}")}"],
  )))
}

resource "terraform_data" "users_build" {
  # The build flags are part of the trigger, so changing them also forces a rebuild.
  triggers_replace = {
    sources   = local.users_source_hash
    rustflags = local.lambda_rustflags
  }

  provisioner "local-exec" {
    working_dir = local.project_root
    command     = "cargo lambda build --release --arm64 -p users"
    environment = {
      RUSTFLAGS = local.lambda_rustflags
    }
  }
}

data "archive_file" "users" {
  type        = "zip"
  source_file = "${local.project_root}/target/lambda/users/bootstrap"
  output_path = "${local.project_root}/build/users.zip"

  depends_on = [terraform_data.users_build]
}

resource "aws_cloudwatch_log_group" "users" {
  name              = "/aws/lambda/${local.users_function_name}"
  retention_in_days = 30

  tags = {
    Name = "/aws/lambda/${local.users_function_name}"
  }
}

resource "aws_lambda_function" "users" {
  function_name    = local.users_function_name
  description      = "Users Service CRUD API"
  role             = data.aws_iam_role.users_lambda.arn
  runtime          = "provided.al2023"
  handler          = "bootstrap"
  architectures    = ["arm64"]
  filename         = data.archive_file.users.output_path
  source_code_hash = data.archive_file.users.output_base64sha256
  memory_size      = 128
  timeout          = 10

  environment {
    variables = {
      USERS_TABLE_NAME = aws_dynamodb_table.users.name
    }
  }

  tracing_config {
    mode = "Active"
  }

  logging_config {
    log_format            = "JSON"
    application_log_level = "INFO"
    system_log_level      = "WARN"
    log_group             = aws_cloudwatch_log_group.users.name
  }

  tags = {
    Name = local.users_function_name
  }
}

resource "aws_lambda_permission" "users_apigw" {
  statement_id  = "AllowApiGatewayInvoke"
  action        = "lambda:InvokeFunction"
  function_name = aws_lambda_function.users.function_name
  principal     = "apigateway.amazonaws.com"
  source_arn    = "${aws_api_gateway_rest_api.users.execution_arn}/*"
}
