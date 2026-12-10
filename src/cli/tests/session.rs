//! The saved session: expiry math, private file permissions, and token redaction.

use std::time::Duration;

use users_cli::auth::Tokens;
use users_cli::error::hint_of;
use users_cli::session::{REFRESH_MARGIN_SECS, Session, format_duration};

fn tokens(access: &str, refresh: Option<&str>, expires_in: u64) -> Tokens {
    Tokens {
        access_token: access.to_owned(),
        refresh_token: refresh.map(str::to_owned),
        expires_in,
    }
}

#[test]
fn expiry_and_refresh_margin() {
    let session = Session::new(
        "ada@example.com",
        "client",
        tokens("a", Some("r"), 3600),
        1_000,
    );
    assert_eq!(session.expires_at, 4_600);
    assert!(!session.is_expired(1_000));
    assert!(!session.needs_refresh(4_600 - REFRESH_MARGIN_SECS - 1));
    assert!(session.needs_refresh(4_600 - REFRESH_MARGIN_SECS));
    assert!(session.is_expired(4_600));
    assert_eq!(session.remaining(4_000), Duration::from_secs(600));
    assert_eq!(session.remaining(9_999), Duration::ZERO);
}

#[test]
fn refresh_keeps_the_refresh_token_unless_cognito_rotates_it() {
    let mut session = Session::new("ada@example.com", "client", tokens("a", Some("r1"), 60), 0);
    session.apply_refresh(tokens("a2", None, 3600), 100);
    assert_eq!(session.access_token, "a2");
    assert_eq!(session.refresh_token.as_deref(), Some("r1"));
    assert_eq!(session.expires_at, 3_700);

    session.apply_refresh(tokens("a3", Some("r2"), 3600), 200);
    assert_eq!(session.refresh_token.as_deref(), Some("r2"));
}

#[test]
fn debug_output_never_shows_tokens() {
    let session = Session::new(
        "ada@example.com",
        "client",
        tokens("secret-access", Some("secret-refresh"), 60),
        0,
    );
    let debug = format!("{session:?}");
    assert!(!debug.contains("secret-access"));
    assert!(!debug.contains("secret-refresh"));
    assert!(debug.contains("<redacted>"));
    assert!(debug.contains("ada@example.com"));
}

#[test]
fn save_load_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state").join("session.toml");
    assert_eq!(Session::load(&path).unwrap(), None);

    let session = Session::new("ada@example.com", "client", tokens("a", Some("r"), 60), 10);
    session.save(&path).unwrap();
    assert_eq!(Session::load(&path).unwrap(), Some(session));
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("# users-cli session")
    );

    assert!(Session::remove(&path).unwrap());
    assert!(!Session::remove(&path).unwrap());
    assert_eq!(Session::load(&path).unwrap(), None);
}

#[test]
fn session_without_refresh_token_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.toml");
    let session = Session::new("ada@example.com", "client", tokens("a", None, 60), 10);
    session.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("refresh_token"));
    assert_eq!(Session::load(&path).unwrap(), Some(session));
}

#[cfg(unix)]
#[test]
fn session_file_is_private() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let path = state.join("session.toml");
    let session = Session::new("ada@example.com", "client", tokens("a", Some("r"), 60), 10);
    session.save(&path).unwrap();
    let mode =
        |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&state), 0o700);

    // An existing file with loose permissions is tightened on the next save.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    session.save(&path).unwrap();
    assert_eq!(mode(&path), 0o600);
}

#[test]
fn damaged_session_file_suggests_logout() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.toml");
    std::fs::write(&path, "access_token = 12\n").unwrap();
    let err = Session::load(&path).unwrap_err();
    assert!(err.to_string().contains("damaged"));
    assert!(hint_of(&err).unwrap().contains("logout"));
}

#[test]
fn durations_are_short_and_readable() {
    assert_eq!(format_duration(Duration::from_secs(0)), "0s");
    assert_eq!(format_duration(Duration::from_secs(40)), "40s");
    assert_eq!(
        format_duration(Duration::from_secs(59 * 60 + 12)),
        "59m 12s"
    );
    assert_eq!(
        format_duration(Duration::from_secs(2 * 3600 + 5 * 60 + 9)),
        "2h 5m"
    );
}
