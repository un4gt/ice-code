use std::{
    fmt::{self, Display},
    fs::OpenOptions,
    io,
    path::Path,
    sync::{OnceLock, mpsc},
    time::Duration,
};

use ice::http::{Client, Options};
use ice_desktop_i18n::{self as i18n, updates::Channel};
use iced_futures::futures::channel::{mpsc::UnboundedSender, oneshot};
use semver::Version;
use velopack::{UpdateCheck, UpdateInfo, UpdateManager, UpdateOptions, VelopackAsset, sources};

mod cnb;
mod feed;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: Option<&str> = option_env!("ICE_RELEASE_REPOSITORY");
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const MIRROR_TIMEOUT: Duration = Duration::from_secs(8);
const DOWNLOAD_TIMEOUT_MS: u64 = 600_000;

pub fn build_channel() -> Channel {
    if repository().is_some() && Version::parse(VERSION).is_ok_and(|v| v.pre.is_empty()) {
        Channel::Stable
    } else {
        Channel::Nightly
    }
}

pub(super) fn configured() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| repository().is_some() && local_manager(build_channel()).is_ok())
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

fn local_manager(channel: Channel) -> Result<UpdateManager, String> {
    UpdateManager::new(sources::NoneSource {}, Some(update_options(channel)), None).map_err(error)
}

fn update_options(channel: Channel) -> UpdateOptions {
    UpdateOptions {
        AllowVersionDowngrade: channel != build_channel(),
        ..Default::default()
    }
}

#[derive(Clone)]
enum Source {
    Cnb(&'static str),
    Github(UpdateManager),
}

#[derive(Clone)]
pub struct Release {
    pub(super) version: String,
    pub(super) notes_url: String,
    channel: Channel,
    source: Source,
    pub(super) info: Box<UpdateInfo>,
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
    pub(super) apply_on_startup: bool,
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

async fn check_for_updates(repo: &str, channel: Channel) -> io::Result<(UpdateCheck, Source)> {
    let client = Client::new(Options {
        use_env_proxy: true,
        https_only: true,
        follow_redirects: true,
        ..Options::default()
    })?;
    if let Some(mirror) = cnb::preferred(channel) {
        match tokio::time::timeout(MIRROR_TIMEOUT, cnb::check(&client, mirror)).await {
            Ok(Ok(result)) => return Ok((result, Source::Cnb(mirror))),
            Ok(Err(error)) => tracing::warn!(%error, "CNB update check failed, trying GitHub"),
            Err(_) => tracing::warn!("CNB update check timed out, trying GitHub"),
        }
    }
    let (result, manager) = feed::github(&client, repo, channel).await?;
    Ok((result, Source::Github(manager)))
}

// One deadline covers the mirror, fallback, redirects and every response body.
async fn bounded_check<T>(
    limit: Duration,
    operation: impl Future<Output = io::Result<T>>,
) -> Result<T, String> {
    match tokio::time::timeout(limit, operation).await {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(err)) if err.kind() != io::ErrorKind::TimedOut => Err(error(err)),
        _ => {
            tracing::warn!(
                timeout_ms = limit.as_millis(),
                "desktop update check timed out"
            );
            Err(i18n::updates().check_timed_out.to_owned())
        }
    }
}

pub(super) async fn check(channel: Channel) -> Result<Option<Release>, String> {
    let repo = repository().ok_or("This build has no configured release repository.")?;
    let (result, source) = bounded_check(CHECK_TIMEOUT, check_for_updates(repo, channel)).await?;
    match result {
        UpdateCheck::RemoteIsEmpty | UpdateCheck::NoUpdateAvailable => Ok(None),
        UpdateCheck::UpdateAvailable(info) => {
            let version = info.TargetFullRelease.Version.clone();
            Ok(Some(Release {
                notes_url: notes_url_for(repo, &version),
                version,
                channel,
                source,
                info,
            }))
        }
    }
}

pub(super) async fn download(
    release: Release,
    progress: UnboundedSender<u8>,
) -> Result<Download, String> {
    let repo = repository().ok_or("This build has no configured release repository.")?;
    // Tokio waits for blocking workers on shutdown. A slow automatic download
    // must not keep the desktop alive. Velopack stages unfinished files as .partial.
    let (done, result) = oneshot::channel();
    std::thread::Builder::new()
        .name("desktop-update-download".into())
        .spawn(move || {
            let _ = done.send(download_package(repo, release, progress));
        })
        .map_err(error)?;
    result.await.map_err(error)?
}

fn download_package(
    repo: &str,
    release: Release,
    progress: UnboundedSender<u8>,
) -> Result<Download, String> {
    let (tx, rx) = mpsc::channel::<i16>();
    let forward = std::thread::Builder::new()
        .name("desktop-update-progress".into())
        .spawn(move || {
            for value in rx {
                // The package is not ready until Velopack verifies the bytes.
                let percent = value.clamp(0, 99) as u8;
                if progress.unbounded_send(percent).is_err() {
                    break;
                }
            }
        })
        .map_err(error)?;
    let result = match release.source {
        Source::Cnb(mirror) => cnb::download(mirror, repo, &release.info, tx),
        Source::Github(manager) => manager.download_updates(&release.info, Some(tx)),
    };
    let _ = forward.join();
    result.map_err(error)?;
    Ok(Download {
        version: release.version,
        notes_url: release.notes_url,
        apply_on_startup: !release.info.IsDowngrade,
        channel: release.channel,
        asset: release.info.TargetFullRelease,
    })
}

pub(super) fn install(download: &Download) -> Result<(), String> {
    let manager = local_manager(download.channel)?;
    apply(&manager, &download.asset)
}

fn apply(manager: &UpdateManager, asset: &VelopackAsset) -> Result<(), String> {
    let silent = true;
    let restart = true;
    manager
        .wait_exit_then_apply_updates(asset, silent, restart, std::env::args_os().skip(1))
        .map_err(error)
}

/// Called on a normal desktop launch before the server opens the workspace.
/// Return true only when Velopack is waiting for this process to exit.
pub fn apply_pending(userdata: &Path) -> Result<bool, String> {
    if !configured() {
        return Ok(false);
    }
    let manager = local_manager(build_channel())?;
    let Some(asset) = manager.get_update_pending_restart() else {
        return Ok(false);
    };
    // The local package scan selects by version, without checking the app or platform.
    if !feed::is_desktop_package(&asset) {
        return Ok(false);
    }
    // Opening a project in an already running desktop must not interrupt its agents.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(userdata.join("workspace.lock"));
    let _guard = match lock {
        Ok(file) => {
            match file.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
                Err(e) => return Err(error(e)),
            }
            Some(file)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(error(e)),
    };
    apply(&manager, &asset)?;
    Ok(true)
}

#[cfg(test)]
mod tests;
