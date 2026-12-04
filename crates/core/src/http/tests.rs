use super::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

async fn reply(listener: TcpListener, response: String) -> io::Result<String> {
    let (socket, _) = listener.accept().await?;
    let mut stream = BufReader::new(socket);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        if stream.read_line(&mut headers).await? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    stream.get_mut().write_all(response.as_bytes()).await?;
    Ok(headers)
}

#[tokio::test]
async fn redirected_download_strips_credentials_and_preserves_final_url() -> io::Result<()> {
    let first = TcpListener::bind("127.0.0.1:0").await?;
    let asset = TcpListener::bind("127.0.0.1:0").await?;
    let start = format!("http://user:pass@{}/release#fragment", first.local_addr()?);
    let target = format!("http://{}/asset.svg", asset.local_addr()?);
    let redirect = format!("HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\n\r\n");
    let first_request = tokio::spawn(reply(first, redirect));
    let asset_request = tokio::spawn(reply(
        asset,
        "HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nsvg".into(),
    ));
    let client = Client::new(Options {
        follow_redirects: true,
        timeout: Some(Duration::from_secs(5)),
        ..Options::default()
    })?;
    let mut response = client
        .get(start)
        .header(header::COOKIE, "session=fixture")
        .send()
        .await?;
    assert_eq!(response.url().as_str(), target);
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        body.extend_from_slice(&chunk);
    }
    assert_eq!(body, b"svg");
    let first = first_request.await??.to_ascii_lowercase();
    assert!(first.starts_with("get /release http/1.1\r\n"));
    assert!(first.contains("\r\nauthorization: basic "));
    let second = asset_request.await??.to_ascii_lowercase();
    assert!(!second.contains("authorization:") && !second.contains("cookie:"));
    Ok(())
}

#[tokio::test]
async fn total_timeout_still_applies_to_a_stalled_body() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/slow", listener.local_addr()?);
    let (done, wait) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await?;
        let mut request = String::new();
        BufReader::new(&mut socket).read_line(&mut request).await?;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n")
            .await?;
        let _ = wait.await;
        io::Result::Ok(())
    });
    let client = Client::new(Options::default())?;
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(1))
        .send()
        .await?;
    assert_eq!(
        response.chunk().await.expect_err("stalled body").kind(),
        io::ErrorKind::TimedOut
    );
    drop(done);
    server.await??;
    Ok(())
}
