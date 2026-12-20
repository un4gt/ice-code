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

#[test]
fn downloaded_update_stays_ready_after_cancelling_restart() {
    use crate::{Event, Updater};
    use ice_desktop_platform::updates::{Command, Phase};

    let mut updater = Updater::new(Channel::Stable);
    updater.enabled = true;
    let notes = notes_url_for("owner/project", "1.0.0");
    let release = Release {
        version: "1.0.0".into(),
        notes_url: notes.clone(),
        channel: Channel::Stable,
        mirror: None,
        info: Box::default(),
    };
    // Deliver the responses directly without running the network tasks.
    let _ = updater.update(Event::Poll);
    let _ = updater.update(Event::Checked(updater.generation, Ok(Some(release))));
    assert_eq!(updater.status().action(), Some(Command::Download));
    let _ = updater.update(Event::Command(Command::Download));
    assert_eq!(updater.status().phase, Phase::Downloading(0));
    let download = Download {
        version: "1.0.0".into(),
        notes_url: notes.clone(),
        channel: Channel::Stable,
        asset: VelopackAsset::default(),
    };
    let _ = updater.update(Event::Downloaded(Ok(download)));
    let status = updater.status();
    assert_eq!(status.action(), Some(Command::Restart));
    assert_eq!(status.notes_url(), Some(notes.as_str()));

    let _ = updater.update(Event::Command(Command::Restart));
    assert!(updater.status().confirming());
    assert_eq!(updater.status().action(), None);
    let _ = updater.update(Event::Confirmed(false));
    assert_eq!(updater.status().action(), Some(Command::Restart));
}
