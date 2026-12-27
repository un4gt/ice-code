use ice_desktop_i18n::updates::Channel;
use semver::Version;
use velopack::{HttpOptions, UpdateCheck, UpdateManager, VelopackAsset, sources::HttpSource};

use super::{DOWNLOAD_TIMEOUT_MS, feed, is_valid_repository, update_options};

const REPOSITORY: Option<&str> = option_env!("ICE_CNB_REPOSITORY");

pub(super) fn preferred(channel: Channel) -> Option<&'static str> {
    let repo = REPOSITORY.filter(|repo| is_valid_repository(repo))?;
    if channel != Channel::Nightly {
        return None;
    }
    let enabled = match std::env::var("ICE_UPDATE_SOURCE").as_deref() {
        Ok("github") => false,
        Ok("cnb") => true,
        _ => mainland_region(),
    };
    enabled.then_some(repo)
}

#[cfg(windows)]
fn mainland_region() -> bool {
    use windows_sys::Win32::Globalization::GetUserDefaultGeoName;

    let mut region = [0u16; 16];
    // SAFETY: the buffer is writable for the specified number of UTF-16 units.
    let count = unsafe { GetUserDefaultGeoName(region.as_mut_ptr(), region.len() as i32) };
    count > 0 && region.starts_with(&[b'C' as u16, b'N' as u16, 0])
}

#[cfg(target_os = "linux")]
fn mainland_region() -> bool {
    ["LC_ALL", "LC_ADDRESS", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|value| mainland_locale(&value))
}

#[cfg(any(target_os = "linux", test))]
fn mainland_locale(value: &str) -> bool {
    let Some(locale) = value.split(['.', '@']).next() else {
        return false;
    };
    locale
        .rsplit_once(['_', '-'])
        .is_some_and(|(_, region)| region.eq_ignore_ascii_case("CN"))
}

fn manager(url: &str) -> Result<UpdateManager, velopack::Error> {
    let source = HttpSource::new_with_options(
        url,
        HttpOptions {
            TimeoutMilliseconds: DOWNLOAD_TIMEOUT_MS,
            ..Default::default()
        },
    );
    UpdateManager::new(source, Some(update_options(Channel::Nightly)), None)
}

pub(super) async fn check(client: &ice::http::Client, repo: &str) -> std::io::Result<UpdateCheck> {
    let url = format!("https://cnb.cool/{repo}/-/releases/download/ice-nightly");
    let result = feed::mirror(client, &url).await?;
    match &result {
        UpdateCheck::NoUpdateAvailable => Ok(result),
        UpdateCheck::UpdateAvailable(info)
            if info.DeltasToTarget.is_empty() && valid_package(&info.TargetFullRelease) =>
        {
            Ok(result)
        }
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Invalid CNB nightly feed",
        )),
    }
}

pub(super) fn download(
    mirror: &str,
    github: &str,
    info: &velopack::UpdateInfo,
    progress: std::sync::mpsc::Sender<i16>,
) -> Result<(), velopack::Error> {
    // Keep the exact tag and SHA-256 from the check, even if a newer release
    // appears or the selected version leaves GitHub's first page of results.
    let version = &info.TargetFullRelease.Version;
    let primary = format!("https://cnb.cool/{mirror}/-/releases/download/v{version}");
    let fallback = format!("https://github.com/{github}/releases/download/v{version}");
    let download = |url: &str| manager(url)?.download_updates(info, Some(progress.clone()));
    if let Err(error) = download(&primary) {
        tracing::warn!(%error, "CNB update download failed, trying GitHub");
        let _ = progress.send(0);
        download(&fallback)?;
    }
    Ok(())
}

fn valid_package(asset: &VelopackAsset) -> bool {
    let Ok(version) = Version::parse(&asset.Version) else {
        return false;
    };
    let platform = if cfg!(windows) { "" } else { "-linux" };
    asset.PackageId == "IceCode"
        && asset.Type == "Full"
        && version.pre.as_str().starts_with("nightly.")
        && version.build.is_empty()
        && asset.FileName == format!("IceCode-{version}{platform}-full.nupkg")
        && asset.Size > 0
        && asset.SHA256.len() == 64
        && asset.SHA256.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_uses_region_independently_of_language() {
        for value in ["zh_CN.UTF-8", "en-CN", "bo_CN", "zh-Hans-CN"] {
            assert!(mainland_locale(value));
        }
        for value in ["C", "zh", "zh_TW", "zh_HK", "zh_MO", "zh_SG", "en_US"] {
            assert!(!mainland_locale(value));
        }
    }

    #[test]
    fn mirror_accepts_only_the_pinned_platform_package_with_sha256() {
        let version = "0.7.4-nightly.20261221.1.1";
        let platform = if cfg!(windows) { "" } else { "-linux" };
        let mut asset = VelopackAsset {
            PackageId: "IceCode".into(),
            Version: version.into(),
            Type: "Full".into(),
            FileName: format!("IceCode-{version}{platform}-full.nupkg"),
            SHA256: "ab".repeat(32),
            Size: 123,
            ..Default::default()
        };
        assert!(valid_package(&asset));
        asset.FileName.insert_str(0, "../");
        assert!(!valid_package(&asset));
        asset.FileName.drain(..3);
        asset.SHA256.clear();
        assert!(!valid_package(&asset));
    }
}
