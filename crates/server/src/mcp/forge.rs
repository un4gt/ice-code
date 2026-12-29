use std::{io, path::PathBuf};

pub(super) use ice_server_mcp::forge::{client, object_with, page, query, request, strings};
use url::Url;

use super::tools::{self, Context, Error, Result};
use crate::local::pull_request::{Repository, repositories};

pub(super) struct ProjectScope {
    pub(super) project_id: String,
    pub(super) root: PathBuf,
    pub(super) repos: Vec<Repository>,
}

pub(super) async fn project(
    context: &Context<'_>,
    project: Option<&str>,
    thread: Option<&str>,
) -> Result<ProjectScope> {
    let (project_id, root) = context.service.read(|workspace| -> io::Result<_> {
        let current = tools::thread(workspace, context.thread_id(thread))?;
        let project_id = project.unwrap_or(&current.project_id);
        let project = workspace
            .projects
            .get(project_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The project was not found."))?;
        let root = if project_id == current.project_id {
            current
                .metadata
                .worktree_path
                .as_ref()
                .unwrap_or(&project.root)
        } else {
            &project.root
        };
        Ok((project_id.to_owned(), root.clone()))
    })??;
    let checkout = root.clone();
    let repos = tokio::task::spawn_blocking(move || repositories(&checkout))
        .await
        .map_err(io::Error::other)?;
    Ok(ProjectScope {
        project_id,
        root,
        repos,
    })
}

pub(super) fn from_url(url: &str, kind: &str) -> Result<(Repository, u64)> {
    let url = Url::parse(url).map_err(|_| Error::invalid("Pass a GitHub web URL."))?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::invalid("This GitHub tool needs a github.com URL."));
    }
    let mut parts = url
        .path_segments()
        .ok_or_else(|| Error::invalid("Invalid GitHub URL."))?;
    let owner = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default();
    let repo = Repository::parse(&format!("{owner}/{name}"))
        .ok_or_else(|| Error::invalid("Invalid GitHub repository."))?;
    if parts.next() != Some(kind) {
        return Err(Error::invalid("The URL is not a match for this tool."));
    }
    let number = parts
        .next()
        .and_then(|number| number.parse::<u64>().ok())
        .filter(|number| *number > 0)
        .ok_or_else(|| Error::invalid("Invalid GitHub issue or pull request number."))?;
    Ok((repo, number))
}

pub(super) fn configured_repo(scope: &ProjectScope, name: Option<&str>) -> Result<Repository> {
    let requested = name
        .map(|name| {
            Repository::parse(name)
                .ok_or_else(|| Error::invalid("Pass a repository as owner/name."))
        })
        .transpose()?;
    scope
        .repos
        .iter()
        .find(|repo| {
            requested
                .as_ref()
                .is_none_or(|requested| *repo == requested)
        })
        .cloned()
        .ok_or_else(|| Error::denied("The project does not have a matching GitHub remote."))
}
