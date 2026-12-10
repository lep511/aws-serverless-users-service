# Users Service

A serverless REST API for managing user records. Each user has a `userid`, `name`, `email`,
`createdAt`, and `updatedAt`. Callers sign in with Amazon Cognito. The API runs on Amazon API
Gateway and AWS Lambda (Rust, arm64) and stores data in Amazon DynamoDB. Terraform defines all of
the infrastructure.

```
                 Authorization: Bearer <access token>
client ──► API Gateway (REST, prod) ──► Lambda "authorizer" ──► checks the token against Cognito's keys
                     │
                     └──► Lambda "users" (Rust) ──► DynamoDB table
```

## Prerequisites

| Tool | Why | Install / check |
|------|-----|-----------------|
| Rust (stable, 1.85 or later) | Edition 2024 crates | `rustup update stable` |
| cargo-lambda | Builds the Lambda `bootstrap` binaries | `cargo install cargo-lambda --locked` |
| Zig | Linker that cargo-lambda uses | `zig version` |
| Terraform | Deploys the infrastructure | `terraform version` |
| AWS CLI, `curl`, `jq` | Create a user, sign in, and call the API | `aws --version` |
| AWS credentials | Terraform and the SDK use the default credential chain | already provided by the workstation's instance role |
| `AWS_REGION` | Region to deploy to; nothing in the code hardcodes one | `echo $AWS_REGION` |

## Project layout

```
Cargo.toml            Cargo workspace (edition 2024)
src/users/            users Lambda: routing, validation, DynamoDB access
  tests/              handler tests with a mocked DynamoDB client
src/authorizer/       token authorizer Lambda: verifies Cognito access tokens
  tests/              tests that sign tokens with local test keys (tests/fixtures/)
src/cli/              users-cli: interactive client (Cognito sign-in, CRUD, shell)
  tests/              tests against a local mock API and a mocked Cognito client
infrastructure/       Terraform, one file per component
build/                Lambda zip packages Terraform creates (not committed)
```

## Build and test locally

Run these from the project root. The tests mock DynamoDB and sign their own tokens, so they don't
need AWS access.

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test                 # or one crate: cargo test -p users / cargo test -p authorizer
```

## Deploy

Terraform builds both Lambda binaries (`cargo lambda build --release --arm64`), zips them into
`build/`, and deploys everything:

```bash
cd infrastructure
terraform init
terraform plan -out=tfplan     # review what will be created
terraform apply tfplan
```

The first apply compiles both functions from scratch and takes a few minutes. Later applies
rebuild a function only when its sources, its `Cargo.toml`, or the workspace's `Cargo.toml` or
`Cargo.lock` change. To deploy a code change, run the same `plan` and `apply` again.

After the apply, Terraform prints these outputs (`terraform output` shows them again):

| Output | What it is |
|--------|------------|
| `api_url` | Base URL of the `prod` stage, for example `https://abc123.execute-api.<region>.amazonaws.com/prod` |
| `cognito_user_pool_id` | User pool that API callers sign in to |
| `cognito_app_client_id` | App client to sign in with |
| `users_table_name`, `users_function_name` | DynamoDB table and users Lambda function |
| `api_id`, `region` | REST API ID and the region it's deployed in |

The table, functions, API, and user pool are named with the prefix in the Terraform variable
`workshop_stack_base_name` (default `workshop`), for example `workshop-users`. The prefix must
start with `workshop`. Set it before the first deploy (`terraform plan -var
workshop_stack_base_name=<prefix> -out=tfplan`). Changing it later replaces every resource, and the
table's data goes with it.

> **Building by hand?** Lambda's arm64 hardware (Graviton2) can't run code built for newer
> Graviton CPUs. Terraform builds with `RUSTFLAGS="-C target-cpu=neoverse-n1"`. If you run
> `cargo lambda build` yourself, set the same value, or the function fails with
> `signal: illegal instruction`.

## Sign in

People can't sign themselves up. An administrator creates each user, and the user signs in with
their email and password. Run these from the project root:

```bash
POOL_ID=$(terraform -chdir=infrastructure output -raw cognito_user_pool_id)
CLIENT_ID=$(terraform -chdir=infrastructure output -raw cognito_app_client_id)
EMAIL=you@example.com
read -rs -p "Password (12+ chars, upper, lower, number, symbol): " PASSWORD; echo

# 1. Create the user (no invitation email) and set a permanent password
aws cognito-idp admin-create-user --user-pool-id "$POOL_ID" --username "$EMAIL" \
  --user-attributes Name=email,Value="$EMAIL" Name=email_verified,Value=true \
  --message-action SUPPRESS
aws cognito-idp admin-set-user-password --user-pool-id "$POOL_ID" --username "$EMAIL" \
  --password "$PASSWORD" --permanent

# 2. Sign in and keep the access token (valid for 60 minutes). The parameters are passed as
#    JSON so that a password containing commas or other symbols is sent intact.
TOKEN=$(aws cognito-idp initiate-auth --client-id "$CLIENT_ID" --auth-flow USER_PASSWORD_AUTH \
  --auth-parameters "$(jq -n --arg u "$EMAIL" --arg p "$PASSWORD" '{USERNAME: $u, PASSWORD: $p}')" \
  --query AuthenticationResult.AccessToken --output text)
```

Use the **access token**. The API rejects ID tokens. When the token expires, run step 2 again to
get a new one.

The authorizer checks tokens offline, against the user pool's signing keys, so signing a user out
doesn't revoke an access token they already have. It works until it expires, at most 60 minutes.
To remove a user, run
`aws cognito-idp admin-delete-user --user-pool-id "$POOL_ID" --username "$EMAIL"`.

## Using the API

```bash
API=$(terraform -chdir=infrastructure output -raw api_url)
AUTH="Authorization: Bearer $TOKEN"

# Create a user and keep its ID
USERID=$(curl -s -X POST "$API/users" -H "$AUTH" -H "Content-Type: application/json" \
  -d '{"name":"Ada Lovelace","email":"ada@example.com"}' | jq -r .userid)

# List users
curl -s "$API/users" -H "$AUTH" | jq

# Read, update, and delete one user
curl -s "$API/users/$USERID" -H "$AUTH" | jq
curl -s -X PUT "$API/users/$USERID" -H "$AUTH" -H "Content-Type: application/json" -d '{"name":"Ada King"}' | jq
curl -s -X DELETE "$API/users/$USERID" -H "$AUTH" -w "%{http_code}\n"
```

| Method   | Path              | Body                          | Success |
|----------|-------------------|-------------------------------|---------|
| `POST`   | `/users`          | `{"name", "email"}`           | `201` with the new user |
| `GET`    | `/users`          | –                             | `200` with an array of users |
| `GET`    | `/users/{userid}` | –                             | `200` with the user |
| `PUT`    | `/users/{userid}` | `{"name"}` and/or `{"email"}` | `200` with the updated user |
| `DELETE` | `/users/{userid}` | –                             | `204` |

Example user:

```json
{
  "userid": "6f1f4c1e-2b7a-4c55-9a51-3f5c1f0d9e21",
  "name": "Ada Lovelace",
  "email": "ada@example.com",
  "createdAt": "2026-12-09T12:00:00Z",
  "updatedAt": "2026-12-09T12:00:00Z"
}
```

Behavior to know about:

- The service generates `userid` (a UUID v4) and the timestamps (ISO 8601, UTC).
- Emails are trimmed and lowercased, and each email can belong to only one user. A duplicate
  returns `409`. The check runs just before the write, so two requests at the same instant could
  still both succeed.
- `PUT` changes only the fields you send. Any other fields in the body are ignored.
- Errors return `{"message": "..."}`:
  - `401`: missing, invalid, or expired token, or an ID token instead of an access token
  - `403` with `"Missing Authentication Token"`: the path or method doesn't exist (for example
    `PATCH /users` or a typo in the path). API Gateway sends this message even when the token is
    fine.
  - `400`: invalid input
  - `404`: unknown user
  - `409`: duplicate email
  - `500`: server error (details go to CloudWatch Logs, not the client)
- Every response, including errors, has `Access-Control-Allow-Origin: *`, and `OPTIONS` preflight
  requests need no token, so a browser front end can call the API.
- API Gateway caches a successful token check for 5 minutes.

## Command-line client

`users-cli` (in `src/cli/`) wraps the sign-in and the API calls above. It saves the Cognito tokens
in a private file (mode `0600`) and refreshes the access token before it expires. Run it from the
project root:

```bash
cargo install --locked --path src/cli          # or: cargo run -p users-cli -- <command>
users-cli config init --from-terraform         # reads api_url and the Cognito IDs (changes nothing)
users-cli login --username you@example.com     # prompts for the password
users-cli create --name 'Ada Lovelace' --email ada@example.com
users-cli list --filter ada
users-cli list -o json | jq '.[].email'
users-cli update <userid> --name 'Ada King'
users-cli delete <userid>                      # asks first; --yes skips the question
users-cli status                               # configuration, API reachability, session
users-cli logout                               # revokes the refresh token and deletes the file
```

Run `users-cli` with no command in a terminal to open an interactive shell, with history and tab
completion. `users-cli config path` shows where the configuration, session, and history files are,
and `users-cli completions bash` prints a completion script. In scripts, pass
`--password-stdin` to `login` and `--yes` to `delete`.

## Troubleshooting

- **`403` or `404` right after a deploy:** for a few seconds, requests can still reach the previous
  deployment. Wait about 30 seconds and retry.
- **`401` with a fresh token:** make sure you sent the access token, not the ID token, and that it
  came from this stack's app client.
- **`502` and `signal: illegal instruction` in the Lambda logs:** the binary was built for the
  wrong CPU (see "Building by hand?" under Deploy).

## Logs and tracing

| Log group | Contents |
|-----------|----------|
| `/aws/lambda/workshop-users` | One JSON line per request (`method`, `resource`, `path`, `status`, `request_id`), plus an `ERROR` line with details when a DynamoDB call fails |
| `/aws/lambda/workshop-authorizer` | `token accepted`, or `token rejected` with a `reason` (tokens are never logged). The Lambda runtime adds an `ERROR` line reading `Unauthorized` for each rejection |
| `/aws/apigateway/workshop-users-api/prod` | API Gateway access logs (JSON), one line per request, including requests rejected before reaching a Lambda |

The names shown use the default `workshop` prefix. All three keep logs for 30 days. API Gateway
itself rejects a missing `Authorization` header, or one that isn't a JWT (optionally prefixed with
`Bearer `), without invoking the authorizer, so those requests appear only in the access log.
X-Ray tracing is on for both Lambda functions and the API stage.

To follow a log live: `aws logs tail /aws/lambda/workshop-users --follow`.

## Clean up

This deletes everything the stack created, **including all user records and Cognito users**:

```bash
cd infrastructure
terraform destroy
```
