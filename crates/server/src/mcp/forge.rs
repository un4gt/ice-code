use std::{io, path::PathBuf};

use serde_json::{Value, json};
use url::Url;

use super::tools::{self, Context, Error, Result};
use crate::local::pull_request::{Repository, github::Github, repositories};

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

pub(super) fn client() -> Result<Github> {
    Github::new().map_err(host_error)
}

pub(super) async fn request(
    client: &Github,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<(Value, bool)> {
    if !path.starts_with('/') || path.starts_with("//") {
        return Err(Error::invalid("Invalid GitHub API route."));
    }
    client.api(method, path, body).await.map_err(host_error)
}

fn host_error(error: crate::local::pull_request::Error) -> Error {
    Error::code("orchestration_error", error.to_string())
}

pub(super) fn query(route: &str, params: &[(&str, &str)]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.extend_pairs(params);
    format!("{route}?{}", query.finish())
}

pub(super) fn strings(list: &Value, key: &str) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value[key].as_str().map(str::to_owned))
        .collect()
}

pub(super) fn page(cursor: Option<&str>) -> Result<u64> {
    cursor
        .map(|cursor| {
            cursor
                .parse::<u64>()
                .ok()
                .filter(|page| *page > 0)
                .ok_or_else(|| Error::invalid("Invalid page cursor."))
        })
        .transpose()
        .map(|page| page.unwrap_or(1))
}

pub(super) fn body(value: &Value, name: &str, max: usize) -> Result<String> {
    let value = value
        .as_str()
        .ok_or_else(|| Error::invalid(format!("{name} is required")))?;
    Ok(tools::text(value, name, max)?.to_owned())
}

pub(super) fn object_with(base: Value, extra: Value) -> Value {
    let mut object = base.as_object().cloned().unwrap_or_default();
    object.extend(extra.as_object().cloned().unwrap_or_default());
    json!(object)
}
