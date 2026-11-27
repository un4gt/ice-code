//! Read-only GitHub pull requests for the project's actual checkout.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use super::Session;

mod checkout;
pub(crate) mod github;

pub(crate) use checkout::github_repository;
use github::Github;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Repository {
    pub(crate) owner: String,
    pub(crate) name: String,
}

impl Repository {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        let (owner, name) = name.split_once('/')?;
        let valid = |part: &str| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        };
        (valid(owner) && valid(name)).then(|| Self {
            owner: owner.to_ascii_lowercase(),
            name: name.to_ascii_lowercase(),
        })
    }
}

pub(crate) fn repositories(root: &Path) -> Vec<Repository> {
    let Ok(repository) = git2::Repository::discover(root) else {
        return Vec::new();
    };
    let Ok(names) = repository.remotes() else {
        return Vec::new();
    };
    let mut names: Vec<_> = names
        .iter()
        .filter_map(|name| name.ok().flatten())
        .collect();
    names.sort_by_key(|name| match *name {
        "upstream" => 0,
        "origin" => 1,
        _ => 2,
    });
    let mut repositories = Vec::new();
    for name in names {
        if let Ok(remote) = repository.find_remote(name)
            && let Some(repo) = remote.url().ok().and_then(checkout::github_repository)
            && !repositories.contains(&repo)
        {
            repositories.push(repo);
        }
    }
    repositories
}

impl fmt::Display for Repository {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.owner, self.name)
    }
}

/// Includes the local revision and publication information for stale response checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkout {
    local_ref: String,
    local_sha: String,
    published_sha: String,
    base: Repository,
    head: Repository,
    published_ref: String,
}

impl Checkout {
    pub fn branch(&self) -> &str {
        self.local_ref.trim_start_matches("refs/heads/")
    }

    pub fn published_branch(&self) -> String {
        format!("{}:{}", self.head, self.published_ref)
    }

    pub fn target_branch(&self, base_ref: &str) -> String {
        format!("{}:{base_ref}", self.base)
    }

    pub fn pull_request_number(&self, link: &url::Url) -> Option<u64> {
        if link.scheme() != "https" || link.host_str() != Some("github.com") {
            return None;
        }
        let mut segments = link.path_segments()?;
        let owner = segments.next()?;
        let repo = segments.next()?;
        if !owner.eq_ignore_ascii_case(&self.base.owner)
            || !repo.eq_ignore_ascii_case(&self.base.name)
            || segments.next()? != "pull"
        {
            return None;
        }
        segments.next()?.parse().ok()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unavailable {
    Repository,
    Empty,
    Detached,
    UnsupportedHost,
    Unpublished,
    AmbiguousHead,
    AmbiguousBase,
}

impl fmt::Display for Unavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Repository => "This project has no Git checkout.",
            Self::Empty => "The checkout has no commits.",
            Self::Detached => "Check out a branch to find its pull request.",
            Self::UnsupportedHost => "A github.com remote is required for pull requests.",
            Self::Unpublished => {
                "No published branch could be verified from the local Git references."
            }
            Self::AmbiguousHead => {
                "The Git configuration does not identify a single published branch."
            }
            Self::AmbiguousBase => {
                "The Git configuration does not identify a single target repository."
            }
        })
    }
}

#[derive(Clone, Debug)]
pub enum Error {
    Checkout(&'static str),
    CheckoutChanged,
    PullChanged,
    Credentials,
    Permission(u16),
    RateLimited {
        retry_after: Option<u64>,
        reset: Option<u64>,
    },
    Http(u16),
    Connection,
    Timeout,
    InvalidResponse,
    Limit,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Checkout(message) => formatter.write_str(message),
            Self::CheckoutChanged => formatter.write_str("The Git checkout changed. Refresh to find its pull request."),
            Self::PullChanged => formatter.write_str("The pull request changed on GitHub. Refresh to load its current revision."),
            Self::Credentials => formatter.write_str("Could not configure the Ice GitHub client. Check the service's ICE_GITHUB_TOKEN setting."),
            Self::Permission(404) => formatter.write_str("GitHub could not find the resource or grant access (HTTP 404)."),
            Self::Permission(code) => write!(formatter, "GitHub denied access (HTTP {code}). Check the Ice service's GitHub credentials and repository permissions."),
            Self::RateLimited { retry_after: Some(seconds), .. } => write!(formatter, "GitHub rate limit reached. Try again in {seconds}s."),
            Self::RateLimited { reset: Some(reset), .. } => {
                let time = i64::try_from(*reset)
                    .ok()
                    .and_then(|seconds| time::OffsetDateTime::from_unix_timestamp(seconds).ok())
                    .and_then(|date| date.format(&time::format_description::well_known::Rfc3339).ok());
                match time {
                    Some(time) => write!(formatter, "GitHub rate limit reached. It resets at {time}."),
                    None => formatter.write_str("GitHub rate limit reached. Try again later."),
                }
            }
            Self::RateLimited { .. } => formatter.write_str("GitHub rate limit reached. Try again later."),
            Self::Http(code) => write!(formatter, "GitHub returned HTTP {code}."),
            Self::Connection => formatter.write_str("Could not connect to GitHub."),
            Self::Timeout => formatter.write_str("The GitHub request timed out."),
            Self::InvalidResponse => formatter.write_str("GitHub returned an unexpected response."),
            Self::Limit => formatter.write_str("The GitHub response exceeded the read limit."),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageEnd {
    More(u32),
    Complete,
    Limited,
}

#[derive(Clone, Debug)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub end: PageEnd,
}

#[derive(Clone, Debug)]
pub enum Lookup {
    Unavailable(Unavailable),
    Published(Box<Checkout>, Page<Candidate>),
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub number: u64,
    pub title: String,
    pub base_ref: String,
    head_sha: String,
}

#[derive(Clone, Debug)]
pub struct Summary {
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub draft: bool,
    pub updated_at: String,
    pub body: Option<String>,
    pub changed_files: u64,
    pub base_ref: String,
    pub head_sha: String,
    base_sha: String,
}

impl Summary {
    pub fn url(&self, checkout: &Checkout) -> String {
        format!("https://github.com/{}/pull/{}", checkout.base, self.number)
    }
}

#[derive(Clone, Debug)]
pub struct Comment {
    pub author: Option<String>,
    pub created_at: String,
    pub body: String,
}

#[derive(Clone, Debug)]
pub struct File {
    pub path: String,
    pub previous_path: Option<String>,
    pub status: String,
    pub additions: u64,
    pub deletions: u64,
    page: u32,
    pub has_patch: bool,
}

#[derive(Clone, Debug)]
pub struct Check {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CommitStatus {
    pub context: String,
    pub state: String,
    pub description: Option<String>,
}

impl Session {
    pub async fn pull_request_candidates(
        &self,
        project_id: &str,
        previous: Option<(&Checkout, u32)>,
    ) -> Result<Lookup, Error> {
        let root = self.pull_request_root(project_id)?;
        let (checkout, page) = match previous {
            Some((checkout, page)) => {
                verify_checkout(&root, checkout).await?;
                (checkout.clone(), page)
            }
            None => match read_checkout(root.clone()).await? {
                Ok(checkout) => (checkout, 1),
                Err(unavailable) => return Ok(Lookup::Unavailable(unavailable)),
            },
        };
        let result = Github::new()?.candidates(&checkout, page).await;
        verify_checkout(&root, &checkout).await?;
        Ok(Lookup::Published(Box::new(checkout), result?))
    }

    pub async fn pull_request_summary(
        &self,
        project_id: &str,
        checkout: &Checkout,
        candidate: &Candidate,
    ) -> Result<Summary, Error> {
        self.read_pull_request(project_id, checkout, async move |github: Github| {
            let summary = github.summary(checkout, candidate.number).await?;
            if summary.head_sha != candidate.head_sha || summary.base_ref != candidate.base_ref {
                return Err(Error::PullChanged);
            }
            Ok(summary)
        })
        .await
    }

    pub async fn pull_request_comments(
        &self,
        project_id: &str,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<Comment>, Error> {
        self.read_pull_request(project_id, checkout, async move |github: Github| {
            github.comments(checkout, summary.number, page).await
        })
        .await
    }

    pub async fn pull_request_files(
        &self,
        project_id: &str,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<File>, Error> {
        self.read_pull_request(project_id, checkout, async move |github: Github| {
            let files = github.files(checkout, summary, page).await?;
            Ok(Page {
                items: files.items.into_iter().map(|(file, _)| file).collect(),
                end: files.end,
            })
        })
        .await
    }

    pub async fn pull_request_patch(
        &self,
        project_id: &str,
        checkout: &Checkout,
        summary: &Summary,
        file: &File,
    ) -> Result<Option<String>, Error> {
        self.read_pull_request(project_id, checkout, async move |github: Github| {
            let page = github.files(checkout, summary, file.page).await?;
            page.items
                .into_iter()
                .find(|(entry, _)| entry.path == file.path)
                .map(|(_, patch)| patch)
                .ok_or(Error::PullChanged)
        })
        .await
    }

    pub async fn pull_request_checks(
        &self,
        project_id: &str,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<Check>, Error> {
        self.read_pull_request(project_id, checkout, async move |github: Github| {
            github.checks(checkout, summary, page).await
        })
        .await
    }

    pub async fn pull_request_statuses(
        &self,
        project_id: &str,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<CommitStatus>, Error> {
        self.read_pull_request(project_id, checkout, async move |github: Github| {
            github.statuses(checkout, summary, page).await
        })
        .await
    }

    async fn read_pull_request<T>(
        &self,
        project_id: &str,
        checkout: &Checkout,
        read: impl AsyncFnOnce(Github) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let root = self.pull_request_root(project_id)?;
        verify_checkout(&root, checkout).await?;
        let result = read(Github::new()?).await;
        verify_checkout(&root, checkout).await?;
        result
    }

    fn pull_request_root(&self, project_id: &str) -> Result<PathBuf, Error> {
        self.project_root(project_id)
            .map_err(|_| Error::Checkout("The project directory is unavailable."))
    }
}

async fn verify_checkout(root: &Path, expected: &Checkout) -> Result<(), Error> {
    match read_checkout(root.to_path_buf()).await? {
        Ok(current) if &current == expected => Ok(()),
        _ => Err(Error::CheckoutChanged),
    }
}

async fn read_checkout(root: PathBuf) -> Result<Result<Checkout, Unavailable>, Error> {
    tokio::task::spawn_blocking(move || checkout::resolve(&root))
        .await
        .map_err(|_| Error::Checkout("Could not read the Git checkout."))?
}
