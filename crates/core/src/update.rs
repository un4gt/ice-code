use std::io;

const REPOSITORY: Option<&str> = option_env!("ICE_RELEASE_REPOSITORY");

/// Explain how to update the invoking ICE Code binary.
pub fn run(package: &str, version: &str) -> io::Result<()> {
    let message = match package {
        "ice-code-cli" => format!(
            "ICE Code CLI v{version} is bundled with ICE Code Desktop. Open Settings -> About in the desktop app to check for and install updates."
        ),
        _ => match repository() {
            Some(repo) => format!(
                "ice-server v{version} does not bundle a self-updater. Download a newer release or run ice-server-installer.sh from https://github.com/{repo}/releases (stop running instances before replacing the binary)."
            ),
            None => format!(
                "ice-server v{version} does not bundle a self-updater. Download a newer release or run ice-server-installer.sh from the GitHub Releases page (stop running instances before replacing the binary)."
            ),
        },
    };
    Err(io::Error::new(io::ErrorKind::Unsupported, message))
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
