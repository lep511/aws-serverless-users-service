# Users Service

A serverless Users Service: a REST API that creates, reads, updates, and deletes user records
(`userid`, `name`, `email`, `createdAt`, `updatedAt`), with Amazon Cognito sign-in. Terraform
defines the infrastructure and Rust runs the Lambda functions, using the official AWS SDK for Rust.
This directory is the project root; never create a nested project folder.

## This workstation and account

- **Region**: never hardcode one. The AWS provider block has no `region` argument and there is no
  region variable; the provider reads `AWS_REGION` from the environment. Terraform code reads the
  region as `data.aws_region.current.region`, which needs the hashicorp/aws provider at 6.0 or later.
  Rust code never calls `Region::new(...)` with a literal: `aws_config` resolves the region from
  `AWS_REGION`, which the Lambda runtime sets
- **Credentials**: the instance role provides them. Never suggest access keys, a named profile, or
  edits to `~/.bashrc`. The SDK's default credential chain picks the role up with no extra code
- **Rust**: use the stable toolchain through `cargo`, in every shell and script, including Terraform
  `local-exec` commands. Edition 2024 needs Rust 1.85 or later, so run `rustup update stable` before
  starting and whenever a build complains about the toolchain version. Run `cargo fmt`,
  `cargo clippy --all-targets -- -D warnings`, and `cargo test` from the project root (a Cargo
  workspace). Install tools with `cargo install --locked` (for example
  `cargo install cargo-lambda --locked`); there is no Python, no virtual environment, and no `pip`
  anywhere in this project
- **AWS SDK**: use only the official AWS SDK for Rust (`aws-config` and `aws-sdk-*` crates), with
  `BehaviorVersion::latest()`. Never use unofficial AWS crates such as `rusoto`. Use `rustls`, never
  OpenSSL or `native-tls`, so the binary cross-builds cleanly
- **Architecture**: the workstation is arm64 (Graviton), so binaries built here are arm64. Lambda
  functions use the `provided.al2023` runtime (custom runtime, handler `bootstrap`) on `arm64`, built
  with `cargo lambda build --release --arm64`
- **IAM**: never create IAM roles, policies, or policy attachments; the account doesn't allow it. Use
  the execution roles it pre-created, looked up by name with `aws_iam_role` data sources:
  - `workshop-users-lambda-role` for the users function. It allows `dynamodb:GetItem`,
    `PutItem`, `DeleteItem`, and `Scan` on tables named `workshop*`, `dynamodb:Query` on their
    indexes, CloudWatch Logs, and X-Ray
  - `workshop-authorizer-lambda-role` for the Lambda authorizer (CloudWatch Logs and X-Ray)
  - `workshop-apigw-cloudwatch-role` for API Gateway's account-level logging
    (`aws_api_gateway_account`)
  - For anything beyond the Users Service, these roles exist too. The general-purpose ones carry the
    `workshop-app-permissions` policy (DynamoDB, SQS, SNS, EventBridge, Step Functions, Kinesis, S3,
    parameters and secrets, Bedrock, Cognito, logs, X-Ray, on resources named `workshop*`):
    `workshop-lambda-role` for any other Lambda function, `workshop-ecs-task-role` and
    `workshop-ecs-task-execution-role` for ECS and Fargate, `workshop-apprunner-role` for App Runner,
    `workshop-ec2-role` with instance profile `workshop-ec2-instance-profile` for EC2,
    `workshop-states-role` for Step Functions, `workshop-events-role` for EventBridge rules, Scheduler,
    and Pipes, `workshop-appsync-role` for AppSync, and `workshop-codebuild-role`,
    `workshop-codepipeline-role`, `workshop-codedeploy-role` for CI/CD. Name the resources those roles
    reach (tables, queues, topics, buckets, state machines, parameters, secrets, ECR repositories,
    CodeBuild projects) with the `workshop` prefix
  - Never use the workstation's own role (`WSParticipantRole`) as an execution role
- **Exploring other services**: the account grants a fixed list of actions, so pick within these limits
  - EC2 instance types `t3`, `t3a`, `t4g`, `m8g.medium`, and `m8g.large` only (not `t2.micro`). ECS
    runs on Fargate, because EC2 Auto Scaling groups aren't available
  - Networking goes in a new VPC, or in your own subnets and security groups inside the default VPC.
    Never change the default VPC's subnets, route tables, internet gateway, or default security group
  - CloudFormation and SAM stacks are named with the prefix and can't declare IAM roles; pass the
    pre-created roles in. CDK isn't available, because its bootstrap creates IAM roles
  - Bedrock: Claude models, and models that don't need an AWS Marketplace subscription (Amazon,
    Meta, Mistral, and others)
  - Not available: Route 53, ACM certificates (so no HTTPS listeners or custom domains), Cognito
    identity pools, EKS, OpenSearch, SageMaker, Glue, Athena, and Amplify
  - An `AccessDenied` on a create or change call almost always means a missing prefix or tag. Fix
    the name or the tags; don't look for a way around the policy
- **Cleanup**: everything is removed with `terraform destroy` at the end, so never add
  `lifecycle { prevent_destroy = true }` blocks or deletion protection

## Project layout

- `Cargo.toml` (workspace) and `Cargo.lock` at the project root. Commit `Cargo.lock`
- `infrastructure/`: all Terraform files, one per logical component. Run `terraform` commands here.
  Use this name, not `terraform/`, `iac/`, or another
- `src/users/` and `src/authorizer/`: one Cargo crate per Lambda function, each with its own
  `Cargo.toml`, a `src/main.rs`, and a `tests/` folder. Only your own code lives here; third-party
  crates come from crates.io and are never copied in
- `target/`: Cargo's build output, never committed (add it to `.gitignore`)
- `build/`: Lambda packages that Terraform assembles (`build/<function>.zip`, containing the
  `bootstrap` binary), not committed
- `src/<function>/tests/`: unit tests, plus `#[cfg(test)]` modules next to the code they test
- `specs/`: requirements, design, and task specs, when the project uses them

## Conventions

- Resource names start with `workshop` (Terraform variable `workshop_stack_base_name`, default
  `workshop`)
- Tag every resource with `Name`, `Environment` = "Workshop", and `Project` = "Serverless with AI".
  The tags must go out with the create call (the AWS provider's `default_tags` is the easy way):
  the account refuses to create or change VPC networking, EC2 instances, AppSync APIs, CloudFront
  distributions, or KMS keys without `Environment` = "Workshop", and anything else whose name
  doesn't start with the prefix
- Before every `terraform apply`, run `terraform plan -out=tfplan`, summarize what it adds, changes,
  and destroys, then run `terraform apply tfplan`
- **Crate versions and edition**: always use the latest released version of every crate, and Rust
  edition 2024 in every crate of the workspace.
  - Set the edition once in the root `Cargo.toml` under `[workspace.package]` with
    `edition = "2024"`, and have each crate inherit it with `edition.workspace = true`. The root
    `Cargo.toml` is a virtual workspace, so it also sets `resolver = "3"` explicitly (a virtual
    workspace doesn't infer the resolver from the edition). Never write `edition = "2021"` or any
    other edition
  - Add dependencies with `cargo add <crate>` and no version, which resolves the latest release from
    crates.io (add `--dev` for test-only crates and `--features` where needed). Never type a version
    number from memory, and never copy one from an old example, tutorial, or earlier file. When a
    crate is already listed, `cargo update` refreshes `Cargo.lock`, and `cargo upgrade` (from
    `cargo-edit`) or `cargo add` again moves a requirement in `Cargo.toml` past a major release
  - Keep related crates on versions that work together: all `aws-sdk-*` crates, `aws-config`, and
    `aws-smithy-*` crates at their latest releases, and `lambda_runtime` with `aws_lambda_events` at
    theirs. If the latest versions don't compile together, fix the code to the latest APIs; don't
    pin an older version to avoid the work. Pin an older version only when the latest release truly
    fails to build or conflicts with another crate, and then leave a comment in `Cargo.toml` saying
    why
  - Write code for edition 2024: `std::env::set_var` and `remove_var` are `unsafe`, `gen` is a
    reserved keyword (so don't use it as an identifier), and `unsafe extern` blocks are required.
    Never run `cargo fix --edition` on new code
- Build and packaging: Terraform builds each function with a `local-exec` command
  (`cargo lambda build --release --arm64 -p <crate>`), then zips the resulting `bootstrap` binary
  into `build/<function>.zip`. Set `runtime = "provided.al2023"`, `handler = "bootstrap"`,
  `architectures = ["arm64"]`, and `source_code_hash` from the zip. Trigger the build from a hash of
  the crate's `Cargo.toml`, the root `Cargo.lock`, and the files under its `src/`, so a plan after an
  apply shows no changes
- The users function reads its table name from the `USERS_TABLE_NAME` environment variable and
  calls only `get_item`, `put_item`, `delete_item`, and `scan` (plus `query` on an index when one
  exists), because its role allows nothing else; never `update_item`. An update is a `get_item`
  followed by a `put_item` of the merged record. `scan` follows `last_evaluated_key` until the
  result is complete. The function builds the DynamoDB client once in `main` and shares it across
  invocations. Its dependencies are `lambda_runtime`, `aws_lambda_events`, `aws-config`,
  `aws-sdk-dynamodb`, `tokio`, `serde`, `serde_json`, `uuid` (v4), `chrono` (or `time`), and
  `tracing`; nothing else unless needed
- `userid` is a uuid4 the function generates on create. Timestamps are ISO 8601 strings in UTC
  (`Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)` or equivalent). A failed DynamoDB call
  logs the details with `tracing::error!` (include the error with `error = ?err`) and returns a
  generic 500 message
- Logging: the `tracing` crate at INFO, initialized with `lambda_runtime::tracing::init_default_subscriber()`
  so it follows the Lambda log settings, with each function's `logging_config` set to
  `log_format = "JSON"`, `application_log_level = "INFO"`, `system_log_level = "WARN"`. One log line
  per request, with fields passed as structured `tracing` fields (for example
  `info!(method = %method, path = %path, status = 200, "request handled")`). Never log a whole event
  or a token; the event carries the `Authorization` header, so never derive or use `Debug` output of
  the request. Create each function's CloudWatch log group in Terraform with 30-day retention and
  point `logging_config` at it
- X-Ray active tracing on every Lambda function and on the API stage
- API Gateway: REST API (v1) with a regional endpoint and a `prod` stage with JSON access logs to a
  log group with 30-day retention. `aws_api_gateway_account` points at the pre-created logging role,
  and the stage depends on it. Every method except OPTIONS is protected: `AWS_IAM` until the Lambda
  TOKEN authorizer exists, then `CUSTOM`, never `NONE`. CORS: `Access-Control-Allow-Origin: *` on
  every response (no `Access-Control-Allow-Credentials`), OPTIONS methods, and gateway responses for
  `DEFAULT_4XX` and `DEFAULT_5XX` with the CORS headers and API Gateway's default response template
  (`{"message":$context.error.messageString}`). Give the deployment redeployment triggers built from
  IDs and single attributes (the resource and method IDs, each method's `authorization`, the
  authorizer ID once it exists, the gateway response IDs), never whole resource objects, so a plan
  after an apply shows no changes. When an OpenAPI `body` defines the API, hash the body instead, and
  set `put_rest_api_mode = "merge"` on the REST API: the default overwrite deletes the gateway
  responses on every body change
- Authorizer: accept only access tokens (`token_use` = `access`, `client_id` = the app client).
  Verify the signature with the `jsonwebtoken` crate (RS256 only) against the Cognito JWKS, fetched
  over rustls and cached in a process-wide `tokio::sync::OnceCell` (or equivalent static) so warm
  invocations reuse it. Check the issuer, expiry, `token_use`, and `client_id` explicitly (access
  tokens carry no `aud`, so disable audience validation). Return a policy covering every method in
  the stage, and log why a token was rejected, never the token. Reject a missing or invalid token by
  returning an error whose message is exactly `Unauthorized` (`Err("Unauthorized".into())` from the
  handler), which API Gateway turns into a `401`
- Tests: `cargo test`, with the DynamoDB client mocked through `aws-smithy-mocks`, so no test calls
  AWS. Authorizer tests generate an RSA key pair locally (or load a test key from a fixture under
  `tests/`), build a JWKS from it, and sign tokens with `jsonwebtoken`, so no test calls Cognito.
  Keep logic in functions that take the client or the keys as parameters, so tests can inject them,
  and avoid setting environment variables in tests (in edition 2024 `std::env::set_var` is `unsafe`
  and races between parallel tests); pass values as parameters instead. Tests read the region from
  `AWS_REGION` when it is set and otherwise use a placeholder region inside test code only, never in
  production code or Terraform
- After any change to the API (its authorization or its paths), a request can reach the previous
  deployment for a few seconds and get a `403`, or a `404` from a route that no longer matches. If a
  check fails right after a deployment, wait 30 seconds and retry before drawing a conclusion