use std::{
    fmt::{self, Display},
    sync::{OnceLock, mpsc},
};

use semver::Version;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use velopack::{UpdateCheck, UpdateInfo, UpdateManager, UpdateOptions, VelopackAsset, sources};

pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: Option<&str> = option_env!("ICE_RELEASE_REPOSITORY");

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Channel {
    #[default]
    Nightly,
    Stable,
}

pub(super) fn build_channel() -> Channel {
    if repository().is_some() && Version::parse(VERSION).is_ok_and(|v| v.pre.is_empty()) {
        Channel::Stable
    } else {
        Channel::Nightly
    }
}

pub(super) fn configured() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        repository().is_some_and(|repo| update_manager(repo, build_channel()).is_ok())
    })
}

pub(super) fn startup_error() -> Option<String> {
    None
}

fn repository() -> Option<&'static str> {
    REPOSITORY.filter(|repo| is_valid_repository(repo))
}

fn is_valid_repository(repo: &str) -> bool {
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
}

fn notes_url_for(repo: &str, version: &str) -> String {
    format!("https://github.com/{repo}/releases/tag/v{version}")
}

fn update_manager(repo: &str, channel: Channel) -> Result<UpdateManager, String> {
    let url = format!("https://github.com/{repo}");
    let source = sources::GithubSource::new(&url, None, channel == Channel::Nightly);
    let options = UpdateOptions {
        AllowVersionDowngrade: channel != build_channel(),
        ..Default::default()
    };
    UpdateManager::new(source, Some(options), None).map_err(error)
}

#[derive(Clone)]
pub(super) struct Release {
    pub version: String,
    pub notes_url: String,
    channel: Channel,
    info: Box<UpdateInfo>,
}

impl fmt::Debug for Release {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Release")
            .field("version", &self.version)
            .field("notes_url", &self.notes_url)
            .field("channel", &self.channel)
            .finish()
    }
}

#[derive(Clone)]
pub(super) struct Download {
    pub version: String,
    pub notes_url: String,
    channel: Channel,
    asset: VelopackAsset,
}

impl fmt::Debug for Download {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Download")
            .field("version", &self.version)
            .field("notes_url", &self.notes_url)
            .field("channel", &self.channel)
            .finish()
    }
}

fn error(e: impl Display) -> String {
    e.to_string()
}

pub(super) async fn check(channel: Channel) -> Result<Option<Release>, String> {
    let repo = repository().ok_or("This build has no configured release repository.")?;
    tokio::task::spawn_blocking(move || {
        let manager = update_manager(repo, channel)?;
        match manager.check_for_updates().map_err(error)? {
            UpdateCheck::RemoteIsEmpty | UpdateCheck::NoUpdateAvailable => Ok(None),
            UpdateCheck::UpdateAvailable(info) => {
                let version = info.TargetFullRelease.Version.clone();
                Ok(Some(Release {
                    notes_url: notes_url_for(repo, &version),
                    version,
                    channel,
                    info,
                }))
            }
        }
    })
    .await
    .map_err(error)?
}

pub(super) async fn download(
    release: Release,
    progress: watch::Sender<u8>,
) -> Result<Download, String> {
    let repo = repository().ok_or("This build has no configured release repository.")?;
    tokio::task::spawn_blocking(move || {
        let manager = update_manager(repo, release.channel)?;
        let (tx, rx) = mpsc::channel::<i16>();
        let forward = std::thread::spawn(move || {
            for value in rx {
                let percent = value.clamp(0, 100) as u8;
                progress.send_if_modified(|previous| {
                    if *previous == percent {
                        return false;
                    }
                    *previous = percent;
                    true
                });
            }
        });
        let result = manager
            .download_updates(&release.info, Some(tx))
            .map_err(error);
        let _ = forward.join();
        result?;
        Ok(Download {
            version: release.version,
            notes_url: release.notes_url,
            channel: release.channel,
            asset: release.info.TargetFullRelease,
        })
    })
    .await
    .map_err(error)?
}

pub(super) fn install(download: &Download) -> Result<(), String> {
    let repo = repository().ok_or("This build has no configured release repository.")?;
    let manager = update_manager(repo, download.channel)?;
    manager
        .wait_exit_then_apply_updates(&download.asset, false, true, Vec::<String>::new())
        .map_err(error)
}

#[cfg(test)]
mod tests;
