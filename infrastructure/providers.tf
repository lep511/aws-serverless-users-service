terraform {
  required_version = ">= 1.10"

  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = ">= 6.0"
    }
    archive = {
      source  = "hashicorp/archive"
      version = ">= 2.0"
    }
  }
}

# The region comes from AWS_REGION and credentials from the instance role; neither is set here.
provider "aws" {
  default_tags {
    tags = {
      Environment = "Workshop"
      Project     = "Serverless with AI"
    }
  }
}

data "aws_region" "current" {}
