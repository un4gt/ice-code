//! Fetch metadata asynchronously. Velopack's built-in GitHub source has no
//! request deadline, and a blocked Tokio worker can prevent desktop shutdown.
use std::{io, path::Path, sync::mpsc::Sender};

use ice::http::{Client, header};
use ice_desktop_i18n::updates::Channel;
use semver::Version;
use serde::{Deserialize, de::DeserializeOwned};
use velopack::{
    HttpOptions, UpdateCheck, UpdateManager, VelopackAsset, VelopackAssetFeed, bundle::Manifest,
    constants::DEFAULT_CHANNEL_NAME, download, sources::UpdateSource,
};

use super::{DOWNLOAD_TIMEOUT_MS, update_options};

#[derive(Deserialize)]
struct Release {
    prerelease: bool,
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

#[derive(Default)]
struct Feed {
    metadata: VelopackAssetFeed,
    downloads: Vec<Asset>,
}

fn filename() -> String {
    format!("releases.{DEFAULT_CHANNEL_NAME}.json")
}

pub(super) fn is_desktop_package(asset: &VelopackAsset) -> bool {
    let platform = if cfg!(windows) { "" } else { "-linux" };
    asset.PackageId == "IceCode"
        && asset.Type == "Full"
        && asset.FileName == format!("IceCode-{}{platform}-full.nupkg", asset.Version)
        && asset.Size > 0
}

pub(super) fn valid_full_package(asset: &VelopackAsset) -> bool {
    is_desktop_package(asset)
        && asset.SHA256.len() == 64
        && asset.SHA256.bytes().all(|byte| byte.is_ascii_hexdigit())
}

struct Candidate {
    version: Version,
    index: String,
    downloads: Vec<Asset>,
}

fn latest(releases: Vec<Release>, channel: Channel) -> Option<Candidate> {
    // Each Ice release publishes its own full package and versioned feed.
    // Reading older feeds as well makes a single check depend on every old CDN link.
    let name = filename();
    releases
        .into_iter()
        .filter(|release| channel == Channel::Nightly || !release.prerelease)
        .filter_map(|mut release| {
            let tag = release
                .tag_name
                .strip_prefix('v')
                .unwrap_or(&release.tag_name);
            let version = Version::parse(tag).ok()?;
            let index = release
                .assets
                .iter()
                .position(|asset| asset.name.eq_ignore_ascii_case(&name))?;
            Some(Candidate {
                version,
                index: release.assets.swap_remove(index).browser_download_url,
                downloads: release.assets,
            })
        })
        .max_by(|a, b| a.version.cmp(&b.version))
}

pub(super) async fn json<T: DeserializeOwned>(client: &Client, url: &str) -> io::Result<T> {
    const MAX_BYTES: usize = 10 * 1024 * 1024;
    let mut response = client
        .get(url)
        .header(
            header::USER_AGENT,
            concat!("IceCode/", env!("CARGO_PKG_VERSION")),
        )
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > MAX_BYTES - bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Update metadata exceeds 10 MiB.",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

pub(super) async fn github(
    client: &Client,
    repo: &str,
    channel: Channel,
) -> io::Result<(UpdateCheck, UpdateManager)> {
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=10&page=1");
    let releases = json(client, &url).await?;
    let mut feed = Feed::default();
    if let Some(release) = latest(releases, channel) {
        feed.metadata = json(client, &release.index).await?;
        feed.downloads = release.downloads;
        let version = release.version.to_string();
        feed.metadata.Assets.retain(|asset| {
            asset.PackageId == "IceCode"
                && asset.Version == version
                && (asset.Type != "Full" || valid_full_package(asset))
                && feed
                    .downloads
                    .iter()
                    .any(|file| file.name == asset.FileName)
        });
        if !feed
            .metadata
            .Assets
            .iter()
            .any(|asset| asset.Type == "Full")
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid GitHub update feed",
            ));
        }
    }
    check(channel, feed).await
}

pub(super) async fn mirror(client: &Client, base: &str) -> io::Result<UpdateCheck> {
    let metadata = json(client, &format!("{base}/{}", filename())).await?;
    let feed = Feed {
        metadata,
        downloads: Vec::new(),
    };
    let (result, _) = check(Channel::Nightly, feed).await?;
    Ok(result)
}

async fn check(channel: Channel, feed: Feed) -> io::Result<(UpdateCheck, UpdateManager)> {
    // Only local manifest discovery and package selection run on the blocking pool.
    tokio::task::spawn_blocking(move || {
        let manager = UpdateManager::new(feed, Some(update_options(channel)), None)
            .map_err(io::Error::other)?;
        let result = manager.check_for_updates().map_err(io::Error::other)?;
        Ok((result, manager))
    })
    .await
    .map_err(io::Error::other)?
}

impl UpdateSource for Feed {
    fn get_release_feed(
        &self,
        channel: &str,
        _: &Manifest,
        _: &str,
    ) -> Result<VelopackAssetFeed, velopack::Error> {
        if channel != DEFAULT_CHANNEL_NAME {
            return Err(velopack::Error::NotSupported(format!(
                "Unexpected update channel: {channel}"
            )));
        }
        Ok(self.metadata.clone())
    }

    fn download_release_entry(
        &self,
        asset: &VelopackAsset,
        path: &Path,
        progress: Option<Sender<i16>>,
    ) -> Result<(), velopack::Error> {
        // Use the original release listing instead of repeating the unbounded API request.
        let file = self
            .downloads
            .iter()
            .find(|file| file.name.eq_ignore_ascii_case(&asset.FileName))
            .ok_or_else(|| velopack::Error::InvalidPackage(asset.FileName.clone()))?;
        let options = HttpOptions {
            TimeoutMilliseconds: DOWNLOAD_TIMEOUT_MS,
            ..HttpOptions::default()
        };
        download::download_url_to_file(
            &file.browser_download_url,
            path,
            Some(&options),
            |percent| {
                if let Some(sender) = &progress {
                    let _ = sender.send(percent);
                }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_selects_newest_platform_feed_by_version_and_channel() {
        let releases = || {
            let release = |tag: &str, prerelease, name| Release {
                tag_name: tag.to_owned(),
                prerelease,
                assets: vec![Asset {
                    name,
                    browser_download_url: tag.to_owned(),
                }],
            };
            vec![
                release("v0.9.0", false, "other-platform.json".to_owned()),
                release("v0.8.1-nightly.20261227.10.1", true, filename()),
                release("v0.8.1-nightly.20261227.9.1", true, filename()),
                release("v0.8.0", false, filename()),
            ]
        };
        let stable = latest(releases(), Channel::Stable).expect("stable");
        let nightly = latest(releases(), Channel::Nightly).expect("nightly");
        assert_eq!(stable.index, "v0.8.0");
        assert_eq!(nightly.index, "v0.8.1-nightly.20261227.10.1");
    }
}
