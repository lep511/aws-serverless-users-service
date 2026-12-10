resource "aws_dynamodb_table" "users" {
  name         = "${var.workshop_stack_base_name}-users"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "userid"

  attribute {
    name = "userid"
    type = "S"
  }

  attribute {
    name = "email"
    type = "S"
  }

  # Looks up users by email so create and update can reject duplicates (best effort).
  global_secondary_index {
    name            = "email-index"
    projection_type = "KEYS_ONLY"

    key_schema {
      attribute_name = "email"
      key_type       = "HASH"
    }
  }

  # Encrypt with the AWS managed key (alias/aws/dynamodb) instead of the default AWS owned key,
  # so key use is visible in this account's KMS and CloudTrail. No kms_key_arn: no custom key.
  server_side_encryption {
    enabled = true
  }

  tags = {
    Name = "${var.workshop_stack_base_name}-users"
  }
}
