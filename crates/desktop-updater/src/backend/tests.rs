use super::*;
use crate::{Event, Updater};
use ice::orchestration::{ModelSelection, Workspace};
use ice_desktop_platform::updates::{Command, Phase};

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

#[tokio::test]
async fn stalled_feed_body_releases_the_connection_and_allows_retry() -> io::Result<()> {
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/releases.json", listener.local_addr()?);
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await?;
        let mut reader = BufReader::new(&mut socket);
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if line == "\r\n" {
                break;
            }
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 128\r\n\r\n{")
            .await?;
        let mut byte = [0];
        match socket.read(&mut byte).await {
            Ok(0) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::ConnectionReset => Ok(()),
            _ => Err(io::Error::other(
                "the cancelled check kept its connection open",
            )),
        }
    });

    let workspace = Workspace::default();
    let mut state = Updater::new(Channel::Nightly);
    state.enabled = true;
    let _ = state.update(Event::Command(Command::Check), &workspace);
    let id = state.generation;
    let client = Client::new(Options::default())?;
    let request = feed::json::<serde_json::Value>(&client, &url);
    let failure = bounded_check(Duration::from_millis(500), request)
        .await
        .expect_err("partial body");
    assert_eq!(failure, i18n::updates().check_timed_out);
    let _ = state.update(Event::Checked(id, Err(failure)), &workspace);
    assert_eq!(state.phase, Phase::Idle);
    assert_eq!(state.status().action(), Some(Command::Check));
    assert_eq!(
        state.status().description(),
        i18n::updates().check_timed_out
    );
    let _ = state.update(Event::Command(Command::Check), &workspace);
    assert!(state.status().error.is_none());
    let _ = state.update(Event::Checked(id, Ok(None)), &workspace);
    assert_eq!(state.phase, Phase::Checking);
    let closed = tokio::time::timeout(Duration::from_secs(2), server).await?;
    closed?
}

// Deliver responses directly, without running a network or installer task.
fn available_update(workspace: &Workspace, downgrade: bool) -> (Updater, Download) {
    let mut updater = Updater::new(Channel::Stable);
    updater.enabled = true;
    let notes = notes_url_for("owner/project", "1.0.0");
    let release = Release {
        version: "1.0.0".into(),
        notes_url: notes.clone(),
        channel: Channel::Stable,
        source: Source::Cnb("owner/mirror"),
        info: Box::new(UpdateInfo {
            IsDowngrade: downgrade,
            ..Default::default()
        }),
    };
    let _ = updater.update(Event::Poll, workspace);
    let _ = updater.update(
        Event::Checked(updater.generation, Ok(Some(release))),
        workspace,
    );
    let download = Download {
        version: "1.0.0".into(),
        notes_url: notes,
        apply_on_startup: !downgrade,
        channel: Channel::Stable,
        asset: VelopackAsset::default(),
    };
    (updater, download)
}

#[test]
fn upgrade_downloads_in_background_and_stays_available_after_deferral() {
    let workspace = Workspace::default();
    let (mut updater, download) = available_update(&workspace, false);
    assert_eq!(updater.phase, Phase::Downloading(0));
    let _ = updater.update(Event::Downloaded(Err("Disconnected".into())), &workspace);
    assert_eq!(updater.status().action(), Some(Command::Download));
    let _ = updater.update(Event::Command(Command::Download), &workspace);
    assert!(updater.status().error.is_none());
    let _ = updater.update(Event::Downloaded(Ok(download)), &workspace);
    let status = updater.status();
    assert_eq!(status.phase, Phase::Ready);
    assert_eq!(status.action(), Some(Command::Restart));
    assert_eq!(
        status.notes_url(),
        Some("https://github.com/owner/project/releases/tag/v1.0.0")
    );
    let _ = updater.update(Event::Command(Command::Later), &workspace);
    let _ = updater.update(Event::Poll, &workspace);
    let _ = updater.update(Event::ChangeChannel(Channel::Nightly), &workspace);
    let _ = updater.update(Event::Command(Command::RestartNow), &workspace);
    assert_eq!(updater.phase, Phase::Idle);
    assert_eq!(updater.channel, Channel::Stable);
    assert!(!updater.status().can_change_channel());
    let _ = updater.update(Event::Command(Command::Restart), &workspace);
    assert!(updater.status().confirming());
    assert_eq!(updater.status().action(), None);
    let _ = updater.update(Event::Confirmed(false), &workspace);
    assert_eq!(updater.status().action(), Some(Command::Restart));
}

#[test]
fn restart_now_requires_confirmation_if_a_local_task_started_after_download() -> io::Result<()> {
    let mut workspace = Workspace::default();
    let (mut updater, download) = available_update(&workspace, false);
    let _ = updater.update(Event::Downloaded(Ok(download)), &workspace);
    workspace.add_project("p".into(), Default::default(), "Project".into(), None)?;
    workspace.open_thread(
        "t".into(),
        "p".into(),
        "Title".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    workspace
        .thread_mut("t")?
        .begin("first".into(), "prompt".into(), None)?;
    let _ = updater.update(Event::Command(Command::RestartNow), &workspace);
    assert_eq!(updater.phase, Phase::Confirming);
    assert_eq!(
        updater.confirmation_message(&workspace),
        Some(i18n::current().update_confirm_message("1.0.0", true))
    );
    let _ = updater.update(Event::Confirmed(true), &workspace);
    assert!(updater.installing());
    Ok(())
}

#[test]
fn explicit_restart_while_idle_allows_retry_when_installer_fails() {
    let workspace = Workspace::default();
    let (mut updater, download) = available_update(&workspace, false);
    let _ = updater.update(Event::Downloaded(Ok(download)), &workspace);
    let _ = updater.update(Event::Command(Command::RestartNow), &workspace);
    assert!(updater.installing());
    let _ = updater.update(
        Event::InstallerStarted(Err("Failed to launch".into())),
        &workspace,
    );
    assert_eq!(updater.status().action(), Some(Command::Restart));
    assert_eq!(updater.status().error.as_deref(), Some("Failed to launch"));
}

#[test]
fn channel_downgrade_still_requires_manual_download_and_restart() {
    let workspace = Workspace::default();
    let (mut updater, download) = available_update(&workspace, true);
    assert_eq!(updater.status().action(), Some(Command::Download));
    let _ = updater.update(Event::Command(Command::Download), &workspace);
    let _ = updater.update(Event::Downloaded(Ok(download)), &workspace);
    assert_eq!(updater.phase, Phase::Idle);
    assert!(updater.status().can_change_channel());
    assert_eq!(
        updater.status().description(),
        i18n::current().update_ready_to_install("1.0.0")
    );
    let _ = updater.update(Event::Command(Command::RestartNow), &workspace);
    assert!(!updater.installing());
}
