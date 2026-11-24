#![cfg(any(target_os = "windows", target_os = "linux"))]

use std::{io, time::Duration};

use t3coder_core::{
    desktop_activation::{Listener, open_workspace, read_request, write_response},
    runtime::RuntimePaths,
};
use tokio::{io::AsyncWriteExt, time::timeout};

#[tokio::test]
async fn a_successful_acknowledgement_must_match_the_request() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let paths = RuntimePaths::resolve(Some(directory.path().join("ice data")))?;
    let mut listener = Listener::bind(&paths)?;

    for matching_id in [false, true] {
        let cli = open_workspace(&paths, directory.path());
        let desktop = async {
            let mut connection = listener.accept().await?;
            let request = read_request(&mut connection).await?;
            request.validate().expect("valid open request");
            assert_eq!(request.workspace_root, directory.path());
            if matching_id {
                write_response(&mut connection, &request.opened()).await
            } else {
                connection
                    .write_all(b"{\"version\":1,\"requestId\":\"00000000-0000-0000-0000-000000000000\",\"ok\":true}\n")
                    .await
            }
        };
        let (cli, desktop) = timeout(Duration::from_secs(5), async { tokio::join!(cli, desktop) })
            .await
            .expect("activation exchange completed");
        desktop?;
        if matching_id {
            cli?;
        } else {
            assert_eq!(cli.unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_oversized_frame_is_rejected_without_waiting_for_a_newline() -> io::Result<()> {
    let bytes = vec![b'a'; 64 * 1024 + 1];
    let (mut client, mut desktop) = tokio::io::duplex(bytes.len());
    client.write_all(&bytes).await?;
    let result = timeout(Duration::from_secs(1), read_request(&mut desktop))
        .await
        .expect("frame size checked before EOF");
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    Ok(())
}
