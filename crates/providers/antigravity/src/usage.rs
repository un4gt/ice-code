use super::Launch;
use chrono::DateTime;
use ice::{
    orchestration::timestamp,
    provider::{UsageLimits, UsageWindow},
};
use serde::Deserialize;
use std::{fs, io, time::Duration};
use tokio::io::AsyncReadExt;

#[derive(Deserialize)]
struct Output {
    status: String,
    command: UsageCommand,
}
#[derive(Deserialize)]
struct UsageCommand {
    name: String,
    data: Data,
}
#[derive(Deserialize)]
struct Data {
    #[serde(default)]
    description: Option<String>,
    groups: Vec<Group>,
}
#[derive(Deserialize)]
struct Group {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    buckets: Vec<Bucket>,
}
#[derive(Deserialize)]
struct Bucket {
    id: String,
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    window: Option<String>,
    remaining_fraction: Option<f64>,
    reset_time: Option<String>,
}

pub(super) async fn read(launch: &Launch) -> io::Result<UsageLimits> {
    let mut cmd = launch.command()?;
    let home = if launch.environment_auth {
        tempfile::tempdir()?
    } else {
        let home = tempfile::tempdir_in(&launch.profile)?;
        let dir = home.path().join(".gemini/antigravity-cli");
        fs::create_dir_all(&dir)?;
        let token = launch.app_data().join("antigravity-oauth-token");
        super::safe_path(&token)?;
        fs::copy(token, dir.join("antigravity-oauth-token")).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                io::Error::other("Sign in to this instance to check subscription quota")
            } else {
                e
            }
        })?;
        cmd.env_remove("GEMINI_HOME")
            .env("HOME", home.path())
            .env("USERPROFILE", home.path());
        home
    };
    cmd.args(["usage", "--json"])
        .current_dir(home.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Missing usage output"))?
        .take(256 * 1024 + 1);
    let mut bytes = Vec::new();
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("Missing quota command stderr"))?
        .take(16385);
    let mut diagnostic = Vec::new();
    let result = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::try_join!(
            stdout.read_to_end(&mut bytes),
            stderr.read_to_end(&mut diagnostic)
        )?;
        if bytes.len() > 256 * 1024 || diagnostic.len() > 16384 {
            return Err(io::Error::other("Antigravity quota output too large"));
        }
        if !child.wait().await?.success() {
            let message = String::from_utf8_lossy(&diagnostic).to_ascii_lowercase();
            if message.contains("unexpected argument \"usage\"")
                || message.contains("unknown command \"usage\"")
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Update Antigravity to read subscription quota",
                ));
            }
            if message.contains("please sign in") {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Sign in to this instance to check subscription quota",
                ));
            }
            return Err(io::Error::other("Antigravity's usage command exited unsuccessfully. Check its CLI log and retry the quota refresh."));
        }
        parse(&bytes)
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Antigravity quota check timed out"))
    .and_then(|r| r);
    if result.is_err() {
        let _ = child.kill().await;
    }
    result
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

fn parse(data: &[u8]) -> io::Result<UsageLimits> {
    let output: Output = serde_json::from_slice(data).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Antigravity quota command returned invalid JSON or missing fields",
        )
    })?;
    if output.command.name != "usage" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The Antigravity CLI returned a different command's result instead of quota data.",
        ));
    }
    if output.status != "SUCCESS" {
        return Err(io::Error::other(
            "Antigravity reported that the quota lookup failed. Check the CLI log and retry.",
        ));
    }
    let description = non_empty(output.command.data.description);
    let mut windows = Vec::new();
    for group in output.command.data.groups {
        let group_name = group.name.trim().to_owned();
        let group_description = non_empty(group.description);
        for bucket in group.buckets {
            let Some(fraction) = bucket
                .remaining_fraction
                .filter(|f| (0.0..=1.0).contains(f))
            else {
                continue;
            };
            let (kind, label, mins) = match bucket.window.as_deref() {
                Some("5h") => ("session", "5-hour", Some(300)),
                Some("weekly") => ("weekly", "Weekly", Some(10080)),
                _ => ("other", bucket.name.as_deref().unwrap_or("Quota"), None),
            };
            let full_label = if group_name.is_empty() {
                label.to_owned()
            } else {
                format!("{group_name} · {label}")
            };
            windows.push(UsageWindow {
                id: bucket.id,
                kind: kind.into(),
                label: full_label,
                group: (!group_name.is_empty()).then(|| group_name.clone()),
                group_description: group_description.clone(),
                description: non_empty(bucket.description),
                used_percent: (1.0 - fraction) * 100.0,
                resets_at: bucket
                    .reset_time
                    .filter(|s| DateTime::parse_from_rfc3339(s).is_ok_and(|t| t.timestamp() > 0)),
                window_duration_mins: mins,
            });
        }
    }
    if windows.is_empty() {
        return Err(io::Error::other("Antigravity returned no quota windows"));
    }
    Ok(UsageLimits {
        checked_at: timestamp(),
        windows,
        description,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_preserves_group_metadata_and_descriptions() -> io::Result<()> {
        let sample = br#"{
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "description": "Within each group, models share a weekly limit and a 5-hour limit.",
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "description": "Models within this group: Gemini 4 Neon, Gemini 4 Carbon",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "description": "Will refresh in 5 days, 12 hours.",
                                    "window": "weekly",
                                    "remaining_fraction": 0.82,
                                    "reset_time": "2026-12-12T21:56:11Z"
                                },
                                {
                                    "id": "gemini-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 0.80,
                                    "reset_time": "2026-12-07T10:36:28Z"
                                }
                            ]
                        }
                    ]
                }
            }
        }"#;
        let limits = parse(sample)?;
        assert_eq!(
            limits.description.as_deref(),
            Some("Within each group, models share a weekly limit and a 5-hour limit.")
        );
        assert_eq!(limits.windows.len(), 2);
        assert_eq!(limits.windows[0].group.as_deref(), Some("Gemini Models"));
        assert_eq!(
            limits.windows[0].group_description.as_deref(),
            Some("Models within this group: Gemini 4 Neon, Gemini 4 Carbon")
        );
        assert_eq!(
            limits.windows[0].description.as_deref(),
            Some("Will refresh in 5 days, 12 hours.")
        );
        assert_eq!(limits.windows[0].kind, "weekly");
        assert_eq!(limits.windows[1].kind, "session");
        Ok(())
    }
}
