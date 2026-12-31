use flate2::read::GzDecoder;
use ice::http::{Client, Options};
use ice_provider::{
    command,
    discovery::{self, Executable},
};
use ring::digest::{Context, SHA512};
use semver::Version;
use serde::Deserialize;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MANIFESTS: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";
const ASSETS: &str = "https://storage.googleapis.com/antigravity-public/antigravity-cli/";

fn directory(userdata: &Path) -> PathBuf {
    userdata.join("runtimes").join("antigravity")
}
pub fn present(userdata: &Path) -> bool {
    directory(userdata).join("active").is_file()
}
fn binary() -> &'static str {
    if cfg!(windows) {
        "agy.exe"
    } else {
        "antigravity"
    }
}

fn lock_file(userdata: &Path, name: &str) -> io::Result<fs::File> {
    let parent = userdata.join("runtimes");
    fs::create_dir_all(&parent)?;
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join(name))
}

fn lock(userdata: &Path) -> io::Result<fs::File> {
    let file = lock_file(userdata, "antigravity-install.lock")?;
    file.try_lock().map_err(|_| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            "Another operation is using the managed Antigravity runtime",
        )
    })?;
    Ok(file)
}

pub(super) fn lease(userdata: &Path, program: &Path) -> io::Result<Option<fs::File>> {
    let Ok(root) = directory(userdata).canonicalize() else {
        return Ok(None);
    };
    if !program.canonicalize()?.starts_with(root) {
        return Ok(None);
    }
    let lease = lock_file(userdata, "antigravity-use.lock")?;
    lease.try_lock_shared().map_err(io::Error::other)?;
    Ok(Some(lease))
}

pub fn remove<'a>(userdata: &Path, paths: impl Iterator<Item = &'a str>) -> io::Result<()> {
    let _lock = lock(userdata)?;
    let users = lock_file(userdata, "antigravity-use.lock")?;
    users.try_lock().map_err(|_| {
        io::Error::other("A session, login, or quota check is using the managed runtime")
    })?;
    let root = directory(userdata);
    if !root.try_exists()? {
        return Ok(());
    }
    super::safe_path(&root)?;
    let real = root.canonicalize()?;
    for path in paths {
        if Path::new(path).starts_with(&root)
            || fs::canonicalize(path).is_ok_and(|p| p.starts_with(&real))
        {
            return Err(io::Error::other(
                "Clear the Antigravity binary path referencing the managed runtime",
            ));
        }
    }
    fs::remove_dir_all(root)
}

pub async fn resolve(custom: Option<&str>, userdata: &Path) -> io::Result<Executable> {
    let custom = custom.filter(|p| !p.trim().is_empty());
    match discovery::resolve(Path::new(custom.unwrap_or("agy")), None, &["exe"]).await {
        Err(e) if custom.is_none() && e.kind() == io::ErrorKind::NotFound => {
            let root = directory(userdata);
            super::safe_path(&root)?;
            super::safe_path(&root.join("active"))?;
            let record = match fs::read_to_string(root.join("active")) {
                Err(missing) if missing.kind() == io::ErrorKind::NotFound => return Err(e),
                result => result?,
            };
            let version = Version::parse(record.trim()).map_err(io::Error::other)?;
            let program = root.join(version.to_string()).join(binary());
            super::safe_path(&root.join(version.to_string()))?;
            super::safe_path(&program)?;
            if !program.is_file() {
                return Err(io::Error::other(
                    "Managed Antigravity runtime is incomplete; reinstall it",
                ));
            }
            let mut executable = discovery::resolve(&program, None, &["exe"]).await?;
            executable.source = "Managed by ICE Code".into();
            Ok(executable)
        }
        Ok(mut executable) => {
            if let Ok(root) = directory(userdata).canonicalize()
                && executable.program.canonicalize()?.starts_with(root)
            {
                executable.source = "Managed by ICE Code".into();
            }
            Ok(executable)
        }
        Err(error) => Err(error),
    }
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    url: String,
    sha512: String,
}

struct Target {
    manifest: String,
    folder: String,
    filename: String,
}
fn target() -> io::Result<Target> {
    let (os, package) = match std::env::consts::OS {
        "windows" => ("windows", "windows"),
        "macos" => ("darwin", "mac"),
        "linux" => ("linux", "linux"),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Unsupported Antigravity operating system",
            ));
        }
    };
    let (arch, folder_arch) = match std::env::consts::ARCH {
        "x86_64" => ("amd64", "x64"),
        "aarch64" => ("arm64", "arm"),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Unsupported Antigravity architecture",
            ));
        }
    };
    let musl = cfg!(all(target_os = "linux", target_env = "musl"));
    let suffix = if musl { "_musl" } else { "" };
    let folder_suffix = if musl { "-musl" } else { "" };
    let extension = if cfg!(windows) { "exe" } else { "tar.gz" };
    Ok(Target {
        manifest: format!("{os}_{arch}{suffix}"),
        folder: format!("{os}-{folder_arch}{folder_suffix}"),
        filename: format!(
            "cli_{package}_{}{suffix}.{extension}",
            if arch == "amd64" { "x64" } else { "arm64" }
        ),
    })
}

#[cfg(windows)]
fn available_space(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0;
    // The UTF-16 path is terminated and available points to writable storage.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(available)
    }
}
#[cfg(unix)]
fn available_space(path: &Path) -> io::Result<u64> {
    let stats = rustix::fs::statvfs(path)?;
    Ok(stats.f_bavail.saturating_mul(stats.f_frsize))
}

pub async fn install(userdata: &Path, progress: impl Fn(u64)) -> io::Result<()> {
    let target = target()?;
    let root = directory(userdata);
    let _lock = lock(userdata)?;
    super::safe_path(&root)?;
    fs::create_dir_all(&root)?;
    if available_space(&root)? < 1280 * 1024 * 1024 {
        return Err(io::Error::other(
            "Antigravity installation requires 1.25 GiB of free disk space",
        ));
    }
    let client = Client::new(Options {
        https_only: true,
        use_env_proxy: true,
        timeout: Some(Duration::from_secs(600)),
        read_timeout: Some(Duration::from_secs(45)),
        ..Default::default()
    })?;
    let mut response = client
        .get(format!("{MANIFESTS}/{}.json", target.manifest))
        .send()
        .await?
        .error_for_status()?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > 65536 {
            return Err(io::Error::other(
                "Antigravity release manifest is too large",
            ));
        }
        body.extend_from_slice(&chunk);
    }
    let asset: Manifest = serde_json::from_slice(&body)?;
    let (version, checksum) = validate_release(&asset, &target)?;
    install_asset(&root, &client, &asset, version, checksum, progress).await
}

fn validate_release(asset: &Manifest, target: &Target) -> io::Result<(Version, Vec<u8>)> {
    let version = Version::parse(&asset.version).map_err(io::Error::other)?;
    let prefix = format!("{ASSETS}{version}-");
    let (build, path) = asset
        .url
        .strip_prefix(&prefix)
        .and_then(|s| s.split_once('/'))
        .ok_or_else(|| io::Error::other("Unexpected Antigravity release URL"))?;
    if !version.pre.is_empty()
        || !version.build.is_empty()
        || version < Version::new(1, 5, 1)
        || build.is_empty()
        || !build.bytes().all(|b| b.is_ascii_digit())
        || path != format!("{}/{}", target.folder, target.filename)
    {
        return Err(io::Error::other("Unexpected Antigravity release target"));
    }
    let checksum = hex::decode(&asset.sha512).map_err(io::Error::other)?;
    if checksum.len() != 64 {
        return Err(io::Error::other("Invalid Antigravity release checksum"));
    }
    Ok((version, checksum))
}

async fn install_asset(
    root: &Path,
    client: &Client,
    asset: &Manifest,
    version: Version,
    checksum: Vec<u8>,
    progress: impl Fn(u64),
) -> io::Result<()> {
    let staging = tempfile::tempdir_in(root)?;
    let mut archive = tempfile::NamedTempFile::new_in(root)?;
    let mut response = client.get(&asset.url).send().await?.error_for_status()?;
    let mut hash = Context::new(&SHA512);
    let mut downloaded = 0u64;
    while let Some(chunk) = response.chunk().await? {
        let previous = downloaded;
        downloaded += chunk.len() as u64;
        if downloaded / (1024 * 1024) != previous / (1024 * 1024) {
            progress(downloaded);
        }
        if downloaded > MAX_BYTES {
            return Err(io::Error::other(
                "Antigravity release exceeds the download limit",
            ));
        }
        hash.update(&chunk);
        archive.write_all(&chunk)?;
    }
    if hash.finish().as_ref() != checksum {
        return Err(io::Error::other("Antigravity download checksum mismatch"));
    }
    let destination = staging.path().join(binary());
    if cfg!(windows) {
        fs::copy(archive.path(), &destination)?;
    } else {
        let mut tar = tar::Archive::new(GzDecoder::new(fs::File::open(archive.path())?));
        let mut entries = tar.entries()?;
        let mut entry = entries
            .next()
            .transpose()?
            .ok_or_else(|| io::Error::other("Empty Antigravity archive"))?;
        if !entry.header().entry_type().is_file()
            || entry.path()?.as_ref() != Path::new(binary())
            || entry.size() > MAX_BYTES
        {
            return Err(io::Error::other("Unexpected Antigravity archive member"));
        }
        io::copy(
            &mut entry.by_ref().take(MAX_BYTES + 1),
            &mut fs::File::create(&destination)?,
        )?;
        if entries.next().is_some() {
            return Err(io::Error::other(
                "Unexpected extra Antigravity archive member",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&destination, fs::Permissions::from_mode(0o755))?;
        }
    }
    let executable = command::configured(destination.as_os_str())?
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .arg("--version")
        .kill_on_drop(true)
        .output();
    let result = tokio::time::timeout(Duration::from_secs(90), executable)
        .await
        .map_err(io::Error::other)??;
    if !result.status.success()
        || !String::from_utf8_lossy(&result.stdout)
            .split_whitespace()
            .any(|s| s.trim_start_matches('v') == asset.version)
    {
        return Err(io::Error::other(
            "Downloaded Antigravity version failed validation",
        ));
    }
    let release = root.join(version.to_string());
    super::safe_path(&release)?;
    if release.is_dir() {
        // Reinstall only the verified file; keep other versions used by existing sessions.
        let mut replacement = tempfile::NamedTempFile::new_in(&release)?;
        fs::copy(&destination, replacement.path())?;
        replacement.flush()?;
        replacement
            .persist(release.join(binary()))
            .map_err(|e| e.error)?;
    } else {
        fs::rename(staging.path(), &release)?;
    }
    let mut active = tempfile::NamedTempFile::new_in(root)?;
    write!(active, "{version}")?;
    active.persist(root.join("active")).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn failed_update_retains_activation_and_uninstall_respects_users() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let data = temp.path();
        let root = directory(data);
        fs::create_dir_all(root.join("1.5.23"))?;
        let executable = root.join("1.5.23").join(binary());
        fs::write(&executable, "original")?;
        fs::write(root.join("active"), "1.5.23")?;
        let target = target()?;
        let version = Version::new(1, 5, 24);
        let mut asset = Manifest {
            version: version.to_string(),
            url: format!(
                "{ASSETS}{version}-123/{}/{}",
                target.folder, target.filename
            ),
            sha512: "00".repeat(64),
        };
        let (_, checksum) = validate_release(&asset, &target)?;
        asset.url.push_str(".invalid");
        assert!(validate_release(&asset, &target).is_err());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        asset.url = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await?;
            let mut request = BufReader::new(&mut socket).lines();
            while let Some(line) = request.next_line().await? {
                if line.is_empty() {
                    break;
                }
            }
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad")
                .await
        });
        let locked = lock(data)?;
        assert_eq!(
            lock(data).err().map(|e| e.kind()),
            Some(io::ErrorKind::WouldBlock)
        );
        let client = Client::new(Options::default())?;
        let result = install_asset(&root, &client, &asset, version, checksum, |_| {}).await;
        server.await.map_err(io::Error::other)??;
        assert!(result.is_err_and(|e| e.to_string().contains("checksum mismatch")));
        assert_eq!(fs::read_to_string(root.join("active"))?, "1.5.23");
        assert_eq!(fs::read_to_string(&executable)?, "original");
        drop(locked);
        let active_lease = lease(data, &executable)?;
        assert!(remove(data, std::iter::empty()).is_err());
        drop(active_lease);
        let path = executable.to_string_lossy();
        assert!(remove(data, std::iter::once(path.as_ref())).is_err());
        let external = data.join("external");
        fs::write(&external, "external")?;
        assert!(lease(data, &external)?.is_none());
        remove(data, std::iter::empty())?;
        assert_eq!(fs::read(external)?, b"external");
        Ok(())
    }
}
