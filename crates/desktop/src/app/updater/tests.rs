use super::*;

#[test]
fn validates_release_repository_identifiers() {
    assert!(is_valid_repository("un4gt/ice-code"));
    assert!(is_valid_repository("my.org/repo_1-test"));
    assert!(!is_valid_repository(""));
    assert!(!is_valid_repository("no-slash"));
    assert!(!is_valid_repository("../escape"));
    assert!(!is_valid_repository("owner/.."));
    assert!(!is_valid_repository("owner/repo/extra"));
    assert!(!is_valid_repository("owner/bad repo"));
}

#[test]
fn formats_semver_release_notes_url() {
    assert_eq!(
        notes_url_for("un4gt/ice-code", "0.1.0-nightly.20261208.12.1"),
        "https://github.com/un4gt/ice-code/releases/tag/v0.1.0-nightly.20261208.12.1"
    );
}
