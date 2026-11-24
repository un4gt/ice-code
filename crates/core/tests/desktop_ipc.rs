#![cfg(any(target_os = "windows", target_os = "linux"))]

use std::{io, time::Duration};

use t3coder_core::desktop_ipc::{Listener, connect};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

#[tokio::test]
async fn exchanges_bytes_with_multiple_clients() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    #[cfg(target_os = "windows")]
    let endpoint = std::path::PathBuf::from(format!(
        r"\\.\pipe\ice-platform-test-{}-{}",
        std::process::id(),
        directory.path().file_name().unwrap().to_string_lossy()
    ));
    #[cfg(target_os = "linux")]
    let endpoint = directory.path().join("desktop.sock");

    let mut listener = Listener::bind(&endpoint)?;
    assert!(Listener::bind(&endpoint).is_err());

    timeout(Duration::from_secs(5), async {
        let mut connections = Vec::new();
        for (request, reply) in [(1, 11), (2, 22)] {
            let mut client = connect(&endpoint).await?;
            let mut desktop = listener.accept().await?;

            client.write_u8(request).await?;
            assert_eq!(desktop.read_u8().await?, request);
            desktop.write_u8(reply).await?;
            assert_eq!(client.read_u8().await?, reply);

            // Keep each accepted connection alive until the next client is served.
            connections.push((client, desktop));
        }
        Ok(())
    })
    .await
    .expect("desktop IPC exchange timed out")
}
