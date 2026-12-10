# Sign-in for API callers. Users are created by an administrator (no self sign-up) and sign in
# with their email address and password from the CLI (USER_PASSWORD_AUTH or SRP).
resource "aws_cognito_user_pool" "users" {
  name                     = "${var.workshop_stack_base_name}-users-pool"
  username_attributes      = ["email"]
  auto_verified_attributes = ["email"]
  mfa_configuration        = "OFF"
  deletion_protection      = "INACTIVE"

  admin_create_user_config {
    allow_admin_create_user_only = true
  }

  password_policy {
    minimum_length                   = 12
    require_lowercase                = true
    require_uppercase                = true
    require_numbers                  = true
    require_symbols                  = true
    temporary_password_validity_days = 7
  }

  account_recovery_setting {
    recovery_mechanism {
      name     = "verified_email"
      priority = 1
    }
  }

  tags = {
    Name = "${var.workshop_stack_base_name}-users-pool"
  }
}

resource "aws_cognito_user_pool_client" "cli" {
  name         = "${var.workshop_stack_base_name}-users-cli-client"
  user_pool_id = aws_cognito_user_pool.users.id

  # Public client (no secret) so the CLI can call InitiateAuth directly.
  generate_secret = false
  explicit_auth_flows = [
    "ALLOW_USER_PASSWORD_AUTH",
    "ALLOW_USER_SRP_AUTH",
    "ALLOW_REFRESH_TOKEN_AUTH",
  ]
  prevent_user_existence_errors = "ENABLED"
  enable_token_revocation       = true

  access_token_validity  = 60
  id_token_validity      = 60
  refresh_token_validity = 30
  auth_session_validity  = 3

  token_validity_units {
    access_token  = "minutes"
    id_token      = "minutes"
    refresh_token = "days"
  }
}

locals {
  # Issuer of the pool's tokens: https://cognito-idp.<region>.amazonaws.com/<user pool id>
  cognito_issuer = "https://${aws_cognito_user_pool.users.endpoint}"
}
