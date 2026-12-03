use super::*;
use serde_json::json;

fn asset(name: &str) -> serde_json::Value {
    json!({"name":name,"state":"uploaded","size":25,"digest":format!("sha256:{}", "42".repeat(32))})
}

#[test]
fn release_choice_checks_channel_and_exact_platform_asset() -> Result<(), String> {
    let name = "ice-desktop-update-x86_64-pc-windows-msvc.tar.gz";
    for (tag, prerelease, draft, expected) in [
        (
            "v1.1.0-nightly.20261203.7",
            true,
            false,
            Some(Channel::Nightly),
        ),
        ("v1.1.0-rc.1", true, false, None),
        ("v1.1.0", false, false, Some(Channel::Stable)),
        ("v1.1.0", false, true, None),
        ("v1.1.0-nightly.1", false, false, None),
        ("nightly-0123456789ab", true, false, Some(Channel::Nightly)),
        ("nightly", true, false, None),
    ] {
        let published: Published =
            serde_json::from_value(json!({"tag_name":tag,"prerelease":prerelease,"draft":draft,
        "name":"v1.1.0-nightly.20261203.7.1","assets":[asset("ice-server.exe"),asset(name)]}))
            .map_err(error)?;
        for channel in [Channel::Nightly, Channel::Stable] {
            let selected = published.version(channel);
            assert_eq!(selected.is_some(), expected == Some(channel));
            if let Some(version) = selected {
                let result = published.release("example/ice", name, version)?;
                assert_eq!(
                    result.url,
                    format!("https://github.com/example/ice/releases/download/{tag}/{name}")
                );
                assert_eq!(result.sha256, [0x42; 32]);
            }
        }
    }
    Ok(())
}

#[test]
fn missing_asset_digest_or_size_never_reaches_download() -> Result<(), String> {
    for (field, value) in [
        ("name", json!("ice-server")),
        ("digest", serde_json::Value::Null),
        ("digest", json!("md5:abcd")),
        ("digest", json!("sha256:12")),
        ("digest", json!(format!("sha256:{}", "zz".repeat(32)))),
        ("size", json!(0)),
        ("size", json!(MAX_EXECUTABLE_SIZE + 1)),
    ] {
        let mut file = asset("desktop");
        file[field] = value;
        let published: Published = serde_json::from_value(
            json!({"tag_name":"v1.0.0","draft":false,"prerelease":false,"assets":[file]}),
        )
        .map_err(error)?;
        assert!(
            published
                .release("example/ice", "desktop", Version::new(1, 0, 0))
                .is_err()
        );
    }
    Ok(())
}

#[tokio::test]
async fn download_verifies_the_bytes_before_returning_a_staged_file()
-> Result<(), Box<dyn std::error::Error>> {
    // Feed the receiver a real streaming HTTP body without depending on GitHub in CI.
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    let payload = b"A small desktop fixture";
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/test", listener.local_addr()?);
    let server = tokio::spawn(async move {
        for _ in 0..3 {
            let (mut sock, _) = listener.accept().await?;
            let mut request = [0; 2048];
            let _ = sock.read(&mut request).await?;
            sock.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
                .await?;
            sock.write_all(payload).await?;
            sock.shutdown().await?;
        }
        std::io::Result::Ok(())
    });
    let digest: [u8; 32] = Sha256::digest(payload).into();
    for (sha256, bytes, ok) in [
        (digest, payload.len() as u64, true),
        ([0; 32], payload.len() as u64, false),
        (digest, 2, false),
    ] {
        let release = Release {
            version: "1.2.3".into(),
            notes_url: String::new(),
            url: url.clone(),
            bytes,
            sha256,
        };
        let (send, progress) = watch::channel(0);
        let result = receive(
            release,
            Client::builder()
                .no_proxy()
                .build()?
                .get(&url)
                .send()
                .await?,
            send,
        )
        .await;
        assert_eq!(result.is_ok(), ok);
        if let Ok(download) = result {
            assert_eq!(std::fs::read(download.file.as_ref())?, payload);
            assert_eq!(*progress.borrow(), 100);
        }
    }
    server.await??;
    Ok(())
}
