use std::{
    fmt::{self, Display},
    sync::{OnceLock, mpsc},
};

use ice_desktop_i18n::updates::Channel;
use iced_futures::futures::channel::mpsc::UnboundedSender;
use semver::Version;
use velopack::{UpdateCheck, UpdateInfo, UpdateManager, UpdateOptions, VelopackAsset, sources};

mod cnb;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: Option<&str> = option_env!("ICE_RELEASE_REPOSITORY");

pub fn build_channel() -> Channel {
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
    UpdateManager::new(source, Some(update_options(channel)), None).map_err(error)
}

fn update_options(channel: Channel) -> UpdateOptions {
    UpdateOptions {
        AllowVersionDowngrade: channel != build_channel(),
        ..Default::default()
    }
}

#[derive(Clone)]
pub struct Release {
    pub(super) version: String,
    pub(super) notes_url: String,
    channel: Channel,
    mirror: Option<&'static str>,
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
pub struct Download {
    pub(super) version: String,
    pub(super) notes_url: String,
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

fn check_for_updates(
    repo: &str,
    channel: Channel,
) -> Result<(UpdateCheck, Option<&'static str>), String> {
    if let Some(mirror) = cnb::preferred(channel) {
        match cnb::check(mirror) {
            Ok(result) => return Ok((result, Some(mirror))),
            Err(error) => tracing::warn!(%error, "CNB update check failed, trying GitHub"),
        }
    }
    let result = update_manager(repo, channel)?
        .check_for_updates()
        .map_err(error)?;
    Ok((result, None))
}

pub(super) async fn check(channel: Channel) -> Result<Option<Release>, String> {
    let repo = repository().ok_or("This build has no configured release repository.")?;
    tokio::task::spawn_blocking(move || {
        let (result, mirror) = check_for_updates(repo, channel)?;
        match result {
            UpdateCheck::RemoteIsEmpty | UpdateCheck::NoUpdateAvailable => Ok(None),
            UpdateCheck::UpdateAvailable(info) => {
                let version = info.TargetFullRelease.Version.clone();
                Ok(Some(Release {
                    notes_url: notes_url_for(repo, &version),
                    version,
                    channel,
                    mirror,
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
    progress: UnboundedSender<u8>,
) -> Result<Download, String> {
    let repo = repository().ok_or("This build has no configured release repository.")?;
    tokio::task::spawn_blocking(move || {
        let (tx, rx) = mpsc::channel::<i16>();
        let forward = std::thread::spawn(move || {
            for value in rx {
                // The package is not ready until Velopack verifies the bytes.
                let percent = value.clamp(0, 99) as u8;
                if progress.unbounded_send(percent).is_err() {
                    break;
                }
            }
        });
        let result = match release.mirror {
            Some(mirror) => cnb::download(mirror, repo, &release.info, tx).map_err(error),
            None => update_manager(repo, release.channel).and_then(|manager| {
                manager
                    .download_updates(&release.info, Some(tx))
                    .map_err(error)
            }),
        };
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
