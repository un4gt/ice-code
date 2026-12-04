use super::Launch;
use std::{collections::BTreeMap, io, process::Stdio, time::Duration};
use t3coder_core::provider::antigravity::SignIn;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{Mutex, oneshot, watch},
    time::timeout,
};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct Logins(Mutex<BTreeMap<String, Pending>>);
struct Pending {
    owner: Option<String>,
    id: Uuid,
    state: Option<String>,
    input: Option<oneshot::Sender<String>>,
    cancel: watch::Sender<bool>,
    done: watch::Receiver<Option<Result<(), String>>>,
}

const REDIRECT: &str = "https://antigravity.google/oauth-callback";

fn parameter(url: &url::Url, name: &str) -> Option<String> {
    let mut values = url.query_pairs().filter(|(key, _)| key == name);
    let value = values.next()?.1;
    (!value.is_empty() && values.next().is_none()).then(|| value.into_owned())
}

fn login_url(line: &str) -> Option<(String, String)> {
    let url = url::Url::parse(line.trim()).ok()?;
    let state = parameter(&url, "state")?;
    (url.origin().ascii_serialization() == "https://accounts.google.com"
        && url.path() == "/o/oauth2/auth"
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && parameter(&url, "redirect_uri").as_deref() == Some(REDIRECT)
        && parameter(&url, "response_type").as_deref() == Some("code")
        && state.len() <= 512
        && !state.contains(char::is_whitespace))
    .then(|| (url.to_string(), state))
}

fn valid_response(response: &str, state: &str) -> bool {
    if response.len() <= 2048
        && !response.is_empty()
        && response
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_./~-".contains(&c))
    {
        return true;
    }
    url::Url::parse(response).is_ok_and(|url| {
        url.origin().ascii_serialization() == "https://antigravity.google"
            && url.path() == "/oauth-callback"
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && parameter(&url, "state").as_deref() == Some(state)
            && parameter(&url, "code").is_some()
    })
}

impl Logins {
    pub(crate) async fn start(
        &self,
        id: &str,
        launch: &std::sync::Arc<Launch>,
        owner: Option<&str>,
    ) -> io::Result<SignIn> {
        let (url_tx, url_rx) = oneshot::channel();
        let (input, answer) = oneshot::channel::<String>();
        let (cancel, mut cancelled) = watch::channel(false);
        let (finished, done) = watch::channel(None);
        let flow = Uuid::new_v4();
        {
            let mut flows = self.0.lock().await;
            flows.retain(|_, v| v.done.borrow().is_none());
            if flows.contains_key(id) {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Google sign-in is already active for this instance",
                ));
            }
            let work = tempfile::tempdir()?;
            let mut child = launch
                .acp_command()?
                .arg("--login")
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .current_dir(work.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("Missing login output"))?;
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| io::Error::other("Missing login input"))?;
            let lease = launch.clone();
            tokio::spawn(async move {
                let _lease = lease;
                let run = async {
                    let mut lines = BufReader::new(stdout.take(256 * 1024)).lines();
                    let mut sender = Some(url_tx);
                    let mut response = Some(answer);
                    loop {
                        tokio::select! {
                            line=lines.next_line() => {
                                let Some(line)=line? else { break };
                                if let Some(url)=login_url(&line)
                                    && let Some(sender)=sender.take() {
                                    sender.send(url).map_err(|_| io::Error::other("Login requester disconnected"))?;
                                }
                            }
                            value=async { match response.as_mut() {Some(rx)=>rx.await.ok(),None=>std::future::pending().await} } => {
                                let Some(value)=value else {return Err(io::Error::new(io::ErrorKind::Interrupted,"Google login cancelled"));};
                                stdin.write_all(value.as_bytes()).await?;
                                stdin.write_all(b"\n").await?;
                                stdin.shutdown().await?;
                                response=None;
                            }
                        }
                    }
                    if child.wait().await?.success() {
                        Ok(())
                    } else {
                        Err(io::Error::other("Google sign-in failed"))
                    }
                };
                let result = tokio::select! {
                    _=cancelled.changed()=>Err(io::Error::new(io::ErrorKind::Interrupted,"Google sign-in cancelled")),
                    result=timeout(Duration::from_secs(600),run)=>result.map_err(|_|io::Error::new(io::ErrorKind::TimedOut,"Google sign-in expired")).and_then(|r|r),
                };
                if result.is_err() {
                    let _ = child.kill().await;
                }
                drop(work);
                drop(_lease);
                finished.send_replace(Some(result.map_err(|e| e.to_string())));
            });
            flows.insert(
                id.into(),
                Pending {
                    id: flow,
                    state: None,
                    owner: owner.map(str::to_owned),
                    input: Some(input),
                    cancel,
                    done,
                },
            );
        }
        match timeout(Duration::from_secs(30), url_rx).await {
            Ok(Ok((url, state))) => {
                let mut flows = self.0.lock().await;
                let pending = flows
                    .get_mut(id)
                    .filter(|p| p.id == flow)
                    .ok_or_else(|| io::Error::other("Sign-in flow expired"))?;
                pending.state = Some(state);
                Ok(SignIn {
                    flow: flow.to_string(),
                    url,
                })
            }
            _ => {
                let _ = self.finish(id, &flow.to_string(), None, owner).await;
                Err(io::Error::other(
                    "Antigravity did not supply a Google sign-in link",
                ))
            }
        }
    }

    pub(crate) async fn finish(
        &self,
        id: &str,
        flow: &str,
        response: Option<String>,
        owner: Option<&str>,
    ) -> io::Result<()> {
        if response.as_ref().is_some_and(|s| {
            s.trim().is_empty() || s.len() > 16384 || s.contains(['\n', '\r', '\0'])
        }) {
            return Err(io::Error::other("Invalid sign-in response"));
        }
        let expected = Uuid::parse_str(flow).map_err(io::Error::other)?;
        let cancel = response.is_none();
        let mut done = {
            let mut flows = self.0.lock().await;
            let pending = flows
                .get_mut(id)
                .filter(|p| p.id == expected && p.owner.as_deref() == owner)
                .ok_or_else(|| io::Error::other("Sign-in flow expired"))?;
            if let Some(response) = response {
                let response = response.trim();
                if !pending
                    .state
                    .as_deref()
                    .is_some_and(|state| valid_response(response, state))
                {
                    return Err(io::Error::other(
                        "Enter the code or callback URL for this Google sign-in",
                    ));
                }
                if let Some(input) = pending.input.take() {
                    let _ = input.send(response.to_owned());
                }
            } else {
                pending.cancel.send_replace(true);
            }
            pending.done.clone()
        };
        let result = done
            .wait_for(|r| r.is_some())
            .await
            .map_err(io::Error::other)?
            .clone();
        self.0.lock().await.retain(|_, p| p.id != expected);
        if cancel {
            Ok(())
        } else {
            result
                .ok_or_else(|| io::Error::other("Login process disconnected"))?
                .map_err(io::Error::other)
        }
    }

    pub(crate) async fn stop(&self, id: &str) {
        let flow = self
            .0
            .lock()
            .await
            .get(id)
            .map(|p| (p.id.to_string(), p.owner.clone()));
        if let Some((flow, owner)) = flow {
            let _ = self.finish(id, &flow, None, owner.as_deref()).await;
        }
    }
}
