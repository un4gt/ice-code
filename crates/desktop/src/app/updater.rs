use std::{fmt::Display, sync::Arc, time::Duration};

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use t3coder_core::http::{Client, Options, Response, StatusCode};
use tempfile::{NamedTempFile, TempPath};
use tokio::{io::AsyncWriteExt, sync::watch};

mod install;
pub(super) use install::{install, startup_error};

pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");
const USER_AGENT: &str = concat!("ice-desktop/", env!("CARGO_PKG_VERSION"));
const REPOSITORY: Option<&str> = option_env!("ICE_RELEASE_REPOSITORY");
const MAX_EXECUTABLE_SIZE: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Channel {
    #[default]
    Nightly,
    Stable,
}

pub(super) fn build_channel() -> Channel {
    if configured() && Version::parse(VERSION).is_ok_and(|v| v.pre.is_empty()) {
        Channel::Stable
    } else {
        Channel::Nightly
    }
}

pub(super) fn configured() -> bool {
    repository().is_some() && asset_name().is_some()
}

fn repository() -> Option<&'static str> {
    REPOSITORY.filter(|repo| {
        let valid = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        };
        repo.split_once('/')
            .is_some_and(|(owner, name)| valid(owner) && valid(name))
    })
}

fn asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("ice-desktop-update-x86_64-pc-windows-msvc.tar.gz"),
        ("linux", "x86_64") => Some("ice-desktop-update-x86_64-unknown-linux-gnu.tar.gz"),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub(super) struct Release {
    pub version: String,
    pub notes_url: String,
    url: String,
    bytes: u64,
    sha256: [u8; 32],
}

#[derive(Debug, Clone)]
pub(super) struct Download {
    pub version: String,
    pub notes_url: String,
    file: Arc<TempPath>,
    bytes: u64,
    sha256: [u8; 32],
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

impl Published {
    fn version(&self, channel: Channel) -> Option<Version> {
        if self.draft {
            return None;
        }
        let version = if let Some(hash) = self.tag_name.strip_prefix("nightly-") {
            if !self.prerelease
                || !(7..=40).contains(&hash.len())
                || !hash.bytes().all(|c| c.is_ascii_hexdigit())
            {
                return None;
            }
            Version::parse(self.name.as_deref()?.strip_prefix('v')?).ok()?
        } else {
            Version::parse(self.tag_name.strip_prefix('v')?).ok()?
        };
        match channel {
            Channel::Stable if !self.prerelease && version.pre.is_empty() => Some(version),
            Channel::Nightly if self.prerelease && version.pre.as_str().starts_with("nightly.") => {
                Some(version)
            }
            _ => None,
        }
    }

    fn release(&self, repo: &str, name: &str, version: Version) -> Result<Release, String> {
        let asset = self
            .assets
            .iter()
            .find(|asset| asset.name == name && asset.state == "uploaded")
            .ok_or_else(|| format!("Desktop download {name} is missing from {}.", self.tag_name))?;
        if asset.size == 0 || asset.size > MAX_EXECUTABLE_SIZE {
            return Err("The published Desktop download has an invalid size.".into());
        }
        let hex = asset
            .digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or("The published Desktop download has no valid SHA-256 digest.")?;
        let mut sha256 = [0; 32];
        for (index, byte) in sha256.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).map_err(error)?;
        }
        Ok(Release {
            version: version.to_string(),
            notes_url: format!("https://github.com/{repo}/releases/tag/{}", self.tag_name),
            url: format!(
                "https://github.com/{repo}/releases/download/{}/{name}",
                self.tag_name
            ),
            bytes: asset.size,
            sha256,
        })
    }
}

fn error(e: impl Display) -> String {
    e.to_string()
}

fn client() -> Result<Client, String> {
    Client::new(Options {
        https_only: true,
        use_env_proxy: true,
        follow_redirects: true,
        connect_timeout: Some(Duration::from_secs(10)),
        read_timeout: Some(Duration::from_secs(45)),
        ..Options::default()
    })
    .map_err(error)
}

async fn metadata(client: &Client, url: &str) -> Result<Option<Vec<u8>>, String> {
    let response = client
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(error)?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let mut response = response.error_for_status().map_err(error)?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(error)? {
        if body.len() + chunk.len() > 16 * 1024 * 1024 {
            return Err("Release metadata is too large.".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

pub(super) async fn check(channel: Channel) -> Result<Option<Release>, String> {
    let repo = repository().ok_or("This build has no configured release repository.")?;
    let name = asset_name().ok_or("Desktop updates are unavailable for this system.")?;
    let current = Version::parse(VERSION).map_err(error)?;
    let client = client()?;
    let base = format!("https://api.github.com/repos/{repo}/releases");
    let found = match channel {
        Channel::Stable => {
            let Some(body) = metadata(&client, &format!("{base}/latest")).await? else {
                return Ok(None);
            };
            let published: Published = serde_json::from_slice(&body).map_err(error)?;
            published
                .version(channel)
                .map(|version| (published, version))
        }
        Channel::Nightly => {
            let mut page = 1;
            loop {
                let Some(body) =
                    metadata(&client, &format!("{base}?per_page=25&page={page}")).await?
                else {
                    return Err("Release repository was not found.".into());
                };
                let published: Vec<Published> = serde_json::from_slice(&body).map_err(error)?;
                let last = published.len() < 25;
                if let Some(found) = published
                    .into_iter()
                    .filter_map(|p| p.version(channel).map(|v| (p, v)))
                    .max_by(|a, b| a.1.cmp_precedence(&b.1))
                {
                    break Some(found);
                }
                if last {
                    break None;
                }
                page += 1;
            }
        }
    };
    let Some((published, version)) = found else {
        return Ok(None);
    };
    let precedence = version.cmp_precedence(&current);
    if precedence.is_eq() || (channel == build_channel() && precedence.is_lt()) {
        return Ok(None);
    }
    published.release(repo, name, version).map(Some)
}

pub(super) async fn download(
    release: Release,
    progress: watch::Sender<u8>,
) -> Result<Download, String> {
    let response = client()?
        .get(&release.url)
        .header("User-Agent", USER_AGENT)
        .timeout(Duration::from_secs(15 * 60))
        .send()
        .await
        .map_err(error)?
        .error_for_status()
        .map_err(error)?;
    receive(release, response, progress).await
}

async fn receive(
    release: Release,
    mut response: Response,
    progress: watch::Sender<u8>,
) -> Result<Download, String> {
    if response
        .content_length()
        .is_some_and(|size| size != release.bytes)
    {
        return Err("Desktop download length does not match the release.".into());
    }
    let (file, path) = NamedTempFile::new().map_err(error)?.into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut hash = Sha256::new();
    let mut written = 0;
    while let Some(chunk) = response.chunk().await.map_err(error)? {
        written += chunk.len() as u64;
        if written > release.bytes {
            return Err("Desktop download exceeded its published size.".into());
        }
        hash.update(&chunk);
        file.write_all(&chunk).await.map_err(error)?;
        let percent = (written * 100 / release.bytes) as u8;
        progress.send_if_modified(|previous| {
            if *previous == percent {
                return false;
            }
            *previous = percent;
            true
        });
    }
    if written != release.bytes || <[u8; 32]>::from(hash.finalize()) != release.sha256 {
        return Err("Desktop download failed SHA-256 or length verification.".into());
    }
    file.flush().await.map_err(error)?;
    Ok(Download {
        version: release.version,
        notes_url: release.notes_url,
        file: Arc::new(path),
        bytes: written,
        sha256: release.sha256,
    })
}

#[cfg(test)]
mod tests;
