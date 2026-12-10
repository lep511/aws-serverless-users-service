variable "workshop_stack_base_name" {
  description = "Prefix for every resource name. The account only allows names that start with \"workshop\"."
  type        = string
  default     = "workshop"

  validation {
    condition     = startswith(var.workshop_stack_base_name, "workshop")
    error_message = "workshop_stack_base_name must start with \"workshop\"."
  }
}

locals {
  project_root = abspath("${path.module}/..")

  # RUSTFLAGS for Lambda builds. Lambda arm64 runs on Graviton2 (Neoverse N1). The workstation's
  # shell sets RUSTFLAGS="-C target-cpu=neoverse-v2" (Graviton4), whose SVE/SVE2 instructions crash
  # on Lambda with "illegal instruction", so each build overrides it for its own process only.
  lambda_rustflags = "-C target-cpu=neoverse-n1"
}
