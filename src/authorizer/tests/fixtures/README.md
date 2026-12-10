Test-only RSA keys used by `tests/authorizer.rs` to sign tokens and build a local JWKS.
They are not used anywhere else and grant no access to anything.

- `test_signing_key.pem`: the key whose public half is in the test JWKS.
- `other_signing_key.pem`: an unrelated key, used to check that forged signatures are rejected.
