use iced_futures::futures::StreamExt;
use std::{collections::HashMap, io};
use tokio::sync::oneshot;
use zbus::{Connection, Proxy, zvariant::Value};

pub(super) async fn show(
    title: &str,
    body: &str,
    _tag: &str,
    _long: bool,
    cancel: oneshot::Receiver<()>,
) -> io::Result<bool> {
    let connection = Connection::session().await.map_err(io::Error::other)?;
    let proxy = Proxy::new(
        &connection,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await
    .map_err(io::Error::other)?;
    let mut actions = proxy
        .receive_signal("ActionInvoked")
        .await
        .map_err(io::Error::other)?;
    let mut closed = proxy
        .receive_signal("NotificationClosed")
        .await
        .map_err(io::Error::other)?;
    let hints = HashMap::from([("suppress-sound", Value::Bool(true))]);
    let body = body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let id: u32 = proxy
        .call(
            "Notify",
            &(
                "Ice Code",
                0u32,
                "",
                title,
                body,
                vec!["default", "Open"],
                hints,
                -1i32,
            ),
        )
        .await
        .map_err(io::Error::other)?;
    tokio::pin!(cancel);
    loop {
        tokio::select! {
            biased;
            _ = &mut cancel => {
                let _: () = proxy.call("CloseNotification", &(id,)).await.map_err(io::Error::other)?;
                return Ok(false);
            }
            event = actions.next() => {
                let Some(event) = event else { return Ok(false) };
                if event.body().deserialize::<(u32, String)>().is_ok_and(|(n, action)| n == id && action == "default") {
                    return Ok(true);
                }
            }
            event = closed.next() => {
                let Some(event) = event else { return Ok(false) };
                if event.body().deserialize::<(u32, u32)>().is_ok_and(|(n, _)| n == id) {
                    return Ok(false);
                }
            }
        }
    }
}
pub(super) async fn sound(completion: bool) {
    use std::io::Write;
    let result = async {
        let mut wav = tempfile::Builder::new().suffix(".wav").tempfile()?;
        wav.write_all(super::audio(completion))?;
        for player in ["pw-play", "paplay", "aplay"] {
            if tokio::process::Command::new(player)
                .arg(wav.path())
                .kill_on_drop(true)
                .status()
                .await
                .is_ok_and(|s| s.success())
            {
                return Ok(());
            }
        }
        Err(io::Error::other(
            "No system audio player could play the notification sound",
        ))
    }
    .await;
    if let Err(e) = result {
        tracing::warn!(kind = ?e.kind(), "could not play notification sound");
    }
}
