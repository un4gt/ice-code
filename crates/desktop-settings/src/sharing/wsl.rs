use super::{Message, SettingsMessage, msg};
use crate::providers::remote::Remote;
use iced::{Task, futures::SinkExt};
use std::{io, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::{mpsc, watch},
    time::timeout,
};

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Target {
    #[default]
    Off,
    Default,
    Distribution(String),
}
impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Off => "Off",
            Self::Default => "Default distribution",
            Self::Distribution(name) => name,
        })
    }
}

fn command() -> Command {
    let mut cmd = Command::new("wsl.exe");
    // Velopack starts Desktop in its replaceable "current" directory.
    // wslhost retains the Windows working directory even after Linux changes
    // directory or the server exits, blocking the next install.
    cmd.current_dir(std::env::home_dir().unwrap_or_else(std::env::temp_dir))
        .creation_flags(0x08000000)
        .kill_on_drop(true);
    cmd
}
pub(super) async fn distributions() -> io::Result<Vec<Target>> {
    let result = timeout(
        Duration::from_secs(10),
        command().args(["--list", "--quiet"]).output(),
    )
    .await??;
    if !result.status.success() {
        return Err(io::Error::other("Could not list WSL distributions"));
    }
    let bytes = result.stdout;
    let names = if bytes.contains(&0) {
        String::from_utf16_lossy(
            &bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>(),
        )
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok(names
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| Target::Distribution(s.into()))
        .collect())
}

// The server watches stdin so closing the desktop (including abrupt exit) also stops the Linux process.
const LAUNCH: &str = r#"
cd "$HOME" || exit 1
if [ -n "$1" ]; then
    server=$(wslpath -u "$1") || exit 1
else
    server=$(command -v ice-server || true)
    if [ -z "$server" ] && [ -x "$HOME/.local/bin/ice-server" ]; then server="$HOME/.local/bin/ice-server"; fi
fi
if [ ! -x "$server" ]; then echo 'Install ice-server in this distribution or use the Windows desktop ZIP with its bundled WSL server.' >&2; exit 1; fi
printf 'wslDistro: %s\n' "$WSL_DISTRO_NAME"
exec "$server" --parent-stdin --port 0
"#;

pub fn start(target: Target) -> (watch::Sender<Target>, Task<SettingsMessage>) {
    let (sender, mut desired) = watch::channel(target);
    let stream = iced::stream::channel(4, async move |mut output| {
        loop {
            let target = desired.borrow_and_update().clone();
            if target != Target::Off {
                let (events, mut statuses) = mpsc::channel(2);
                let mut changes = desired.clone();
                let mut process = Box::pin(run(&target, events, &mut changes));
                loop {
                    tokio::select! {
                        biased;
                        Some(remote) = statuses.recv() => {
                            if output.send(msg(Message::WslStatus(target.clone(), Ok(remote)))).await.is_err() { return; }
                        },
                        result = &mut process => {
                            if let Err(error) = result
                                && output.send(msg(Message::WslStatus(target.clone(), Err(error.to_string())))).await.is_err()
                            { return; }
                            break;
                        }
                    }
                }
            }
            if desired.has_changed().unwrap_or(false) {
                continue;
            }
            if desired.changed().await.is_err() {
                break;
            }
        }
    });
    (sender, Task::run(stream, |m| m))
}

async fn run(
    target: &Target,
    events: mpsc::Sender<Remote>,
    desired: &mut watch::Receiver<Target>,
) -> io::Result<()> {
    let mut cmd = command();
    if let Target::Distribution(distro) = target {
        cmd.args(["--distribution", distro]);
    }
    let bundled = std::env::current_exe()?
        .with_file_name("wsl")
        .join("ice-server");
    let path = if bundled.is_file() {
        bundled
    } else {
        PathBuf::new()
    };
    let mut child = cmd
        .args(["--exec", "sh", "-lc", LAUNCH, "ice-wsl"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("WSL stdout unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("WSL stderr unavailable"))?;
    let errors = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut last = String::new();
        while let Ok(Some(line)) = lines.next_line().await {
            if !line.trim().is_empty() {
                last = line.chars().take(400).collect();
            }
        }
        last
    });
    let session = async {
        let mut lines = BufReader::new(stdout).lines();
        let remote = timeout(Duration::from_secs(60), async {
            // WSL often shares the Windows hostname. The launcher also resolves
            // the distribution name when the user chose the default target.
            let mut label = match target {
                Target::Distribution(name) => format!("WSL · {name}"),
                _ => "WSL".to_owned(),
            };
            while let Some(line) = lines.next_line().await? {
                if let Some(name) = line.strip_prefix("wslDistro: ").map(str::trim)
                    && !name.is_empty()
                {
                    label = format!("WSL · {name}");
                } else if let Some(link) = line.strip_prefix("pairingUrl: ") {
                    let remote = Remote::pair(link.into()).await?;
                    return Ok(remote.with_display_label(label));
                }
            }
            Err(io::Error::other("WSL backend exited before pairing"))
        })
        .await??;
        events.send(remote).await.map_err(io::Error::other)?;
        while lines.next_line().await?.is_some() {}
        Err(io::Error::other("WSL backend disconnected"))
    };
    let outcome = tokio::select! {
        // Leave this revision unread so the owner reconciles the new target after shutdown.
        _=desired.wait_for(|v|v!=target)=>Ok(()),
        result=session=>result
    };
    drop(input);
    match timeout(Duration::from_secs(8), child.wait()).await {
        Ok(status) => {
            status?;
        }
        Err(_) => {
            child.kill().await?;
        }
    }
    let detail = errors.await.map_err(io::Error::other)?;
    outcome.map_err(|e| {
        if detail.is_empty() {
            e
        } else {
            io::Error::other(format!("{e}: {detail}"))
        }
    })
}
