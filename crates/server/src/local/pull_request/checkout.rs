use std::{collections::BTreeSet, io, path::Path};

use git2::{Config, Direction, ErrorCode, Remote};
use url::Url;

use super::{Checkout, Error, Repository, Unavailable};

#[cfg(test)]
mod tests;

const HEADS: &str = "refs/heads/";

enum Problem {
    Unavailable(Unavailable),
    ReadFailed,
}

impl From<Unavailable> for Problem {
    fn from(value: Unavailable) -> Self {
        Self::Unavailable(value)
    }
}

impl From<git2::Error> for Problem {
    fn from(_: git2::Error) -> Self {
        Self::ReadFailed
    }
}

pub(super) fn resolve(root: &Path) -> Result<Result<Checkout, Unavailable>, Error> {
    let repository = match super::super::git_repository::open(root) {
        Ok(repository) => repository,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Err(Unavailable::Repository));
        }
        Err(_) => {
            return Err(Error::Checkout(
                "Could not open the Git checkout. Check its path and permissions.",
            ));
        }
    };
    match resolve_repository(&repository) {
        Ok(checkout) => Ok(Ok(checkout)),
        Err(Problem::Unavailable(reason)) => Ok(Err(reason)),
        Err(Problem::ReadFailed) => Err(Error::Checkout(
            "Could not read the Git branches or remote configuration.",
        )),
    }
}

fn resolve_repository(repository: &git2::Repository) -> Result<Checkout, Problem> {
    let head = match repository.head() {
        Ok(head) => head,
        Err(error) if error.code() == ErrorCode::UnbornBranch => {
            return Err(Unavailable::Empty.into());
        }
        Err(error) => return Err(error.into()),
    };
    let local_ref = head.name()?;
    let branch = local_ref.strip_prefix(HEADS).ok_or(Unavailable::Detached)?;
    let local_sha = head.peel_to_commit()?.id().to_string();

    let config = repository.config()?.snapshot()?;
    let mut remotes = Vec::new();
    for name in repository.remotes()?.iter() {
        let name = name?.ok_or(Unavailable::AmbiguousHead)?.to_owned();
        let remote = repository.find_remote(&name)?;
        let fetch = github_repository(remote.url()?);
        remotes.push((name, remote, fetch));
    }
    if !remotes.iter().any(|(_, _, identity)| identity.is_some()) {
        return Err(Unavailable::UnsupportedHost.into());
    }

    let tracking_remote = optional(repository.branch_upstream_remote(local_ref))?;
    let tracking_ref = optional(repository.branch_upstream_merge(local_ref))?;
    let tracking = match (tracking_remote.as_ref(), tracking_ref.as_ref()) {
        (Some(remote), Some(reference)) => Some((remote.as_str()?, reference.as_str()?)),
        (None, None) => None,
        _ => return Err(Unavailable::AmbiguousHead.into()),
    };
    let explicit_push = optional(config.get_string(&format!("branch.{branch}.pushRemote")))?
        .or(optional(config.get_string("remote.pushDefault"))?);
    let origin_has_push = remotes.iter().any(|(name, remote, _)| {
        name == "origin"
            && (remote.pushurl_bytes().is_some()
                || remote
                    .refspecs()
                    .any(|spec| spec.direction() == Direction::Push))
    });

    let (head, published_ref, published_sha) = if let Some(remote_name) = explicit_push
        .as_deref()
        .or(tracking.map(|(remote, _)| remote))
        .or(origin_has_push.then_some("origin"))
    {
        let (_, remote, fetch) = remotes
            .iter()
            .find(|(name, _, _)| name == remote_name)
            .ok_or(Unavailable::AmbiguousHead)?;
        let push_url = remote.pushurl()?;
        let push = match push_url {
            Some(url) => Some(github_repository(url).ok_or(Unavailable::UnsupportedHost)?),
            None => fetch.clone(),
        };
        let head = push.ok_or(Unavailable::UnsupportedHost)?;
        require_single_url(&config, remote_name, "pushurl", Unavailable::AmbiguousHead)?;
        if push_url.is_none() {
            require_single_url(&config, remote_name, "url", Unavailable::AmbiguousHead)?;
        }

        let tracking_ref = tracking
            .filter(|(name, _)| *name == remote_name && fetch.as_ref() == Some(&head))
            .map(|(_, reference)| reference);
        let push_ref = configured_push_ref(remote, local_ref, branch)?;
        let push_default = optional(config.get_string("push.default"))?;
        let remote_ref = if let Some(reference) = push_ref {
            reference
        } else if matches!(push_default.as_deref(), Some("current" | "matching")) {
            local_ref.to_owned()
        } else if let Some(reference) = tracking_ref {
            if reference != local_ref && is_default_tracking_ref(repository, remote, reference)? {
                return Err(Unavailable::AmbiguousHead.into());
            }
            reference.to_owned()
        } else if explicit_push.is_some() || push_url.is_some() {
            match push_default.as_deref() {
                None | Some("simple") => local_ref.to_owned(),
                _ => return Err(Unavailable::AmbiguousHead.into()),
            }
        } else {
            return Err(Unavailable::AmbiguousHead.into());
        };
        let published_ref = remote_ref
            .strip_prefix(HEADS)
            .ok_or(Unavailable::AmbiguousHead)?;
        let mut commits = BTreeSet::new();
        for (_, fetch_remote, identity) in &remotes {
            if identity.as_ref() == Some(&head) {
                commits.extend(tracking_commits(repository, fetch_remote, &remote_ref)?);
            }
        }
        let published_sha = match commits.len() {
            0 => return Err(Unavailable::Unpublished.into()),
            1 => commits.pop_first().unwrap(),
            _ => return Err(Unavailable::AmbiguousHead.into()),
        };
        (head, published_ref.to_owned(), published_sha)
    } else {
        let mut published = BTreeSet::new();
        for (name, remote, identity) in &remotes {
            if let Some(identity) = identity {
                for sha in tracking_commits(repository, remote, local_ref)? {
                    require_single_url(&config, name, "url", Unavailable::AmbiguousHead)?;
                    published.insert((identity.clone(), branch.to_owned(), sha));
                }
            }
        }
        match published.len() {
            0 => return Err(Unavailable::Unpublished.into()),
            1 => published.pop_first().unwrap(),
            _ => return Err(Unavailable::AmbiguousHead.into()),
        }
    };

    let upstream = remotes.iter().find(|(name, _, _)| name == "upstream");
    let base = if let Some((_, _, Some(base))) = upstream {
        require_single_url(&config, "upstream", "url", Unavailable::AmbiguousBase)?;
        base.clone()
    } else {
        if upstream.is_some()
            || remotes
                .iter()
                .filter_map(|(_, _, identity)| identity.as_ref())
                .any(|identity| identity != &head)
        {
            return Err(Unavailable::AmbiguousBase.into());
        }
        head.clone()
    };

    Ok(Checkout {
        local_ref: local_ref.to_owned(),
        local_sha,
        published_sha,
        base,
        head,
        published_ref,
    })
}

fn configured_push_ref(
    remote: &Remote<'_>,
    local_ref: &str,
    branch: &str,
) -> Result<Option<String>, Problem> {
    let mut configured = false;
    let mut destinations = BTreeSet::new();
    for spec in remote
        .refspecs()
        .filter(|spec| spec.direction() == Direction::Push)
    {
        configured = true;
        let value = spec.str()?.trim_start_matches('+');
        match value.split_once(':') {
            Some(("", "")) => {
                destinations.insert(local_ref.to_owned());
            }
            Some((source, destination))
                if source == branch || source == local_ref || source == "HEAD" =>
            {
                let full_name = if destination.starts_with("refs/") {
                    destination.to_owned()
                } else {
                    format!("{HEADS}{destination}")
                };
                destinations.insert(full_name);
            }
            None if value == local_ref || value == branch => {
                destinations.insert(local_ref.to_owned());
            }
            Some((source, _)) if source.contains('*') && spec.src_matches(local_ref) => {
                let target = spec.transform(local_ref)?;
                destinations.insert(target.as_str()?.to_owned());
            }
            _ => {}
        }
    }
    match destinations.len() {
        0 if !configured => Ok(None),
        1 => Ok(destinations.pop_first()),
        _ => Err(Unavailable::AmbiguousHead.into()),
    }
}

fn is_default_tracking_ref(
    repository: &git2::Repository,
    remote: &Remote<'_>,
    reference: &str,
) -> Result<bool, Problem> {
    let default = format!(
        "refs/remotes/{}/HEAD",
        remote.name()?.ok_or(Unavailable::AmbiguousHead)?
    );
    let Some(default) = optional(repository.find_reference(&default))? else {
        return Ok(false);
    };
    for spec in remote
        .refspecs()
        .filter(|spec| spec.direction() == Direction::Fetch && spec.src_matches(reference))
    {
        if spec.str()?.contains(':')
            && Some(spec.transform(reference)?.as_str()?) == default.symbolic_target()?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn tracking_commits(
    repository: &git2::Repository,
    remote: &Remote<'_>,
    reference: &str,
) -> Result<BTreeSet<String>, Problem> {
    let mut commits = BTreeSet::new();
    for spec in remote
        .refspecs()
        .filter(|spec| spec.direction() == Direction::Fetch && spec.src_matches(reference))
    {
        if !spec.str()?.contains(':') {
            continue;
        }
        let tracking_ref = spec.transform(reference)?;
        let tracking_ref = tracking_ref.as_str()?;
        if !tracking_ref.starts_with("refs/remotes/") {
            continue;
        }
        if let Some(reference) = optional(repository.find_reference(tracking_ref))?
            && let Some(target) = reference.target()
        {
            commits.insert(target.to_string());
        }
    }
    Ok(commits)
}

fn require_single_url(
    config: &Config,
    remote: &str,
    key: &str,
    unavailable: Unavailable,
) -> Result<(), Problem> {
    let Some(mut values) = optional(config.multivar(&format!("remote.{remote}.{key}"), None))?
    else {
        return Ok(());
    };
    if let Some(first) = values.next() {
        first?;
        if let Some(second) = values.next() {
            second?;
            return Err(unavailable.into());
        }
    }
    Ok(())
}

fn optional<T>(value: Result<T, git2::Error>) -> Result<Option<T>, git2::Error> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn github_repository(remote: &str) -> Option<Repository> {
    let path;
    if let Some((scheme, _)) = remote.split_once("://") {
        let url = Url::parse(remote).ok()?;
        if !matches!(scheme, "https" | "ssh")
            || !url.host_str()?.eq_ignore_ascii_case("github.com")
            || url.port().is_some_and(|port| scheme != "ssh" || port != 22)
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        path = url.path().strip_prefix('/')?.to_owned();
    } else {
        let (server, remote_path) = remote.split_once(':')?;
        let host = server.rsplit_once('@').map_or(server, |(_, host)| host);
        if !host.eq_ignore_ascii_case("github.com") {
            return None;
        }
        path = remote_path.to_owned();
    }
    let path = path.trim_end_matches('/');
    Repository::parse(path.strip_suffix(".git").unwrap_or(path))
}
