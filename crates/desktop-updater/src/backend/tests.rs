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

#[tokio::test]
async fn stalled_feed_body_releases_the_connection_and_allows_retry() -> io::Result<()> {
    use crate::{Event, Updater};
    use ice_desktop_platform::updates::{Command, Phase};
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

    let mut state = Updater::new(Channel::Nightly);
    state.enabled = true;
    let _ = state.update(Event::Command(Command::Check));
    let id = state.generation;
    let client = Client::new(Options::default())?;
    let request = feed::json::<serde_json::Value>(&client, &url);
    let failure = bounded_check(Duration::from_millis(500), request)
        .await
        .expect_err("partial body");
    assert_eq!(failure, i18n::updates().check_timed_out);
    let _ = state.update(Event::Checked(id, Err(failure)));
    assert_eq!(state.phase, Phase::Idle);
    assert_eq!(state.status().action(), Some(Command::Check));
    assert_eq!(
        state.status().description(),
        i18n::updates().check_timed_out
    );
    let _ = state.update(Event::Command(Command::Check));
    assert!(state.status().error.is_none());
    let _ = state.update(Event::Checked(id, Ok(None)));
    assert_eq!(state.phase, Phase::Checking);
    let closed = tokio::time::timeout(Duration::from_secs(2), server).await?;
    closed?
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
        source: Source::Cnb("owner/mirror"),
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
