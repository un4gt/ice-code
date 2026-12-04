use std::{env, time::Duration};

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use t3coder_core::http::{Client, Method, Options, header};
use url::form_urlencoded;

use super::{
    Candidate, Check, Checkout, Comment, CommitStatus, Error, File, Page, PageEnd, Repository,
    Summary,
};

#[cfg(test)]
mod tests;

const API_URL: &str = "https://api.github.com";
const API_VERSION: &str = "2022-11-28";
const TIMEOUT: Duration = Duration::from_secs(8);
const PAGE_SIZE: u32 = 20;
const MAX_PAGES: u32 = 5;
const MAX_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PATCH_BYTES: usize = 128 * 1024;

pub(crate) struct Github {
    client: Client,
    base: String,
    authorization: Option<String>,
}

impl Github {
    pub(crate) fn new() -> Result<Self, Error> {
        let token = match env::var("ICE_GITHUB_TOKEN") {
            Ok(token) => Some(token),
            Err(env::VarError::NotPresent) => None,
            Err(env::VarError::NotUnicode(_)) => return Err(Error::Credentials),
        };
        Self::build(API_URL, token)
    }

    pub(crate) fn build(base: &str, token: Option<String>) -> Result<Self, Error> {
        if token
            .as_ref()
            .is_some_and(|value| !value.bytes().all(|byte| byte.is_ascii_graphic()))
        {
            return Err(Error::Credentials);
        }
        let client = Client::new(Options::default()).map_err(|_| Error::Connection)?;
        Ok(Self {
            client,
            base: base.to_owned(),
            authorization: token
                .filter(|token| !token.is_empty())
                .map(|token| format!("Bearer {token}")),
        })
    }

    pub(super) async fn candidates(
        &self,
        checkout: &Checkout,
        page: u32,
    ) -> Result<Page<Candidate>, Error> {
        let head = format!("{}:{}", checkout.head.owner, checkout.published_ref);
        let (pulls, more): (Vec<Pull>, _) = self
            .page(
                &format!("/repos/{}/pulls", checkout.base),
                page,
                &[("state", "open"), ("head", &head)],
            )
            .await?;
        let mut items = Vec::new();
        for pull in pulls {
            if pull.matches(checkout) {
                pull.validate()?;
                items.push(Candidate {
                    number: pull.number,
                    title: pull.title,
                    base_ref: pull.base.reference,
                    head_sha: pull.head.sha,
                });
            }
        }
        Ok(Page {
            items,
            end: page_end(page, more, false),
        })
    }

    pub(super) async fn summary(&self, checkout: &Checkout, number: u64) -> Result<Summary, Error> {
        let (pull, _): (Pull, _) = self
            .get(&format!("/repos/{}/pulls/{number}", checkout.base))
            .await?;
        if pull.number != number || !pull.matches(checkout) {
            return Err(Error::PullChanged);
        }
        pull.validate()?;
        Ok(Summary {
            number,
            title: pull.title,
            author: pull.user.map(|user| user.login),
            draft: pull.draft,
            updated_at: pull.updated_at.ok_or(Error::InvalidResponse)?,
            body: pull.body,
            changed_files: pull.changed_files.ok_or(Error::InvalidResponse)?,
            base_ref: pull.base.reference,
            head_sha: pull.head.sha,
            base_sha: pull.base.sha,
        })
    }

    pub(super) async fn comments(
        &self,
        checkout: &Checkout,
        number: u64,
        page: u32,
    ) -> Result<Page<Comment>, Error> {
        let (comments, more): (Vec<DiscussionComment>, _) = self
            .page(
                &format!("/repos/{}/issues/{number}/comments", checkout.base),
                page,
                &[],
            )
            .await?;
        let items = comments
            .into_iter()
            .map(|comment| Comment {
                author: comment.user.map(|user| user.login),
                created_at: comment.created_at,
                body: comment.body.unwrap_or_default(),
            })
            .collect();
        Ok(Page {
            items,
            end: page_end(page, more, false),
        })
    }

    pub(super) async fn files(
        &self,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<(File, Option<String>)>, Error> {
        let (files, more): (Vec<PullFile>, _) = self
            .page(
                &format!("/repos/{}/pulls/{}/files", checkout.base, summary.number),
                page,
                &[],
            )
            .await?;

        // The files endpoint is keyed by PR number and can change between pages.
        let current = self.summary(checkout, summary.number).await?;
        if current.head_sha != summary.head_sha
            || current.base_sha != summary.base_sha
            || current.base_ref != summary.base_ref
            || current.changed_files != summary.changed_files
        {
            return Err(Error::PullChanged);
        }
        let incomplete = returned_so_far(page, files.len()) < summary.changed_files;
        let items = files
            .into_iter()
            .map(|file| {
                let patch = file
                    .patch
                    .filter(|patch| !patch.is_empty() && patch.len() <= MAX_PATCH_BYTES);
                let entry = File {
                    path: file.filename,
                    previous_path: file.previous_filename,
                    status: file.status,
                    additions: file.additions,
                    deletions: file.deletions,
                    page,
                    has_patch: patch.is_some(),
                };
                (entry, patch)
            })
            .collect();
        Ok(Page {
            items,
            end: page_end(page, more, incomplete),
        })
    }

    pub(super) async fn checks(
        &self,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<Check>, Error> {
        let (result, more): (CheckRuns, _) = self
            .page(
                &format!(
                    "/repos/{}/commits/{}/check-runs",
                    checkout.base, summary.head_sha
                ),
                page,
                &[],
            )
            .await?;
        if result
            .check_runs
            .iter()
            .any(|check| check.head_sha != summary.head_sha)
        {
            return Err(Error::InvalidResponse);
        }
        let incomplete = returned_so_far(page, result.check_runs.len()) < result.total_count;
        let items = result
            .check_runs
            .into_iter()
            .map(|check| Check {
                name: check.name,
                status: check.status,
                conclusion: check.conclusion,
            })
            .collect();
        Ok(Page {
            items,
            end: page_end(page, more, incomplete),
        })
    }

    pub(super) async fn statuses(
        &self,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<CommitStatus>, Error> {
        let (result, more): (CombinedStatuses, _) = self
            .page(
                &format!(
                    "/repos/{}/commits/{}/status",
                    checkout.base, summary.head_sha
                ),
                page,
                &[],
            )
            .await?;
        if result.sha != summary.head_sha {
            return Err(Error::InvalidResponse);
        }
        let incomplete = returned_so_far(page, result.statuses.len()) < result.total_count;
        let items = result
            .statuses
            .into_iter()
            .map(|status| CommitStatus {
                context: status.context,
                state: status.state,
                description: status.description,
            })
            .collect();
        Ok(Page {
            items,
            end: page_end(page, more, incomplete),
        })
    }

    async fn page<T: DeserializeOwned>(
        &self,
        path: &str,
        page: u32,
        query: &[(&str, &str)],
    ) -> Result<(T, bool), Error> {
        if !(1..=MAX_PAGES).contains(&page) {
            return Err(Error::Limit);
        }
        let route = {
            let mut params = form_urlencoded::Serializer::new(String::new());
            params.extend_pairs(query);
            params.append_pair("page", &page.to_string());
            params.append_pair("per_page", &PAGE_SIZE.to_string());
            format!("{path}?{}", params.finish())
        };
        self.get(&route).await
    }

    async fn get<T: DeserializeOwned>(&self, route: &str) -> Result<(T, bool), Error> {
        self.request("GET", route, None).await
    }

    pub(crate) async fn api(
        &self,
        method: &str,
        route: &str,
        body: Option<Value>,
    ) -> Result<(Value, bool), Error> {
        self.request(method, route, body.as_ref()).await
    }

    async fn request<T: DeserializeOwned>(
        &self,
        method: &str,
        route: &str,
        body: Option<&Value>,
    ) -> Result<(T, bool), Error> {
        tokio::time::timeout(TIMEOUT, async {
            let method = match method {
                "GET" => Method::GET,
                "POST" => Method::POST,
                "PATCH" => Method::PATCH,
                "PUT" => Method::PUT,
                "DELETE" => Method::DELETE,
                _ => return Err(Error::InvalidResponse),
            };
            let mut request = self
                .client
                .request(method, format!("{}{route}", self.base))
                .header(
                    header::USER_AGENT,
                    concat!("ice-code-server/", env!("CARGO_PKG_VERSION")),
                )
                .header(header::ACCEPT, "application/vnd.github+json")
                .header("x-github-api-version", API_VERSION);
            if let Some(token) = &self.authorization {
                request = request.header(header::AUTHORIZATION, token);
            }
            if let Some(body) = body {
                request = request.json(body);
            }
            let mut response = request.send().await.map_err(|_| Error::Connection)?;
            let code = response.status().as_u16();
            let headers = response.headers();
            let number = |name: &str| {
                headers
                    .get(name)
                    .and_then(|value| value.to_str().ok())?
                    .parse::<u64>()
                    .ok()
            };
            if !response.status().is_success() {
                let retry_after = number("retry-after");
                let reset = number("x-ratelimit-reset");
                return Err(match code {
                    429 => Error::RateLimited { retry_after, reset },
                    403 if headers.contains_key("retry-after")
                        || number("x-ratelimit-remaining") == Some(0) =>
                    {
                        Error::RateLimited { retry_after, reset }
                    }
                    401 | 403 | 404 => Error::Permission(code),
                    _ => Error::Http(code),
                });
            }
            if number("content-length").is_some_and(|size| size > MAX_RESPONSE_BYTES) {
                return Err(Error::Limit);
            }
            // Numbered endpoints are requested through our own route. Never follow
            // an arbitrary URL provided in a Link header.
            let more = headers.get_all("link").iter().any(|value| {
                value.to_str().is_ok_and(|links| {
                    links.split(',').any(|link| {
                        link.split_once('>').is_some_and(|(_, params)| {
                            params
                                .split(';')
                                .any(|param| param.trim() == "rel=\"next\"")
                        })
                    })
                })
            });
            let value = if code == 204 || number("content-length") == Some(0) {
                serde_json::from_value(Value::Null).map_err(|_| Error::InvalidResponse)?
            } else {
                let mut bytes = Vec::new();
                while let Some(chunk) =
                    response.chunk().await.map_err(|_| Error::InvalidResponse)?
                {
                    if chunk.len() > MAX_RESPONSE_BYTES as usize - bytes.len() {
                        return Err(Error::Limit);
                    }
                    bytes.extend_from_slice(&chunk);
                }
                serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)?
            };
            Ok((value, more))
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
}

fn page_end(page: u32, more: bool, incomplete: bool) -> PageEnd {
    match (more, incomplete) {
        (true, _) if page < MAX_PAGES => PageEnd::More(page + 1),
        (true, _) | (false, true) => PageEnd::Limited,
        (false, false) => PageEnd::Complete,
    }
}

fn returned_so_far(page: u32, current: usize) -> u64 {
    u64::from((page - 1) * PAGE_SIZE) + current as u64
}

#[derive(Deserialize)]
struct Pull {
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    draft: bool,
    user: Option<User>,
    head: Ref,
    base: Ref,
    updated_at: Option<String>,
    body: Option<String>,
    changed_files: Option<u64>,
}

impl Pull {
    fn matches(&self, checkout: &Checkout) -> bool {
        let identity = |reference: &Ref| {
            reference
                .repo
                .as_ref()
                .and_then(|repo| Repository::parse(&repo.full_name))
        };
        self.state == "open"
            && self.head.reference == checkout.published_ref
            && identity(&self.base).as_ref() == Some(&checkout.base)
            && identity(&self.head).as_ref() == Some(&checkout.head)
    }

    fn validate(&self) -> Result<(), Error> {
        let sha_is_valid = |sha: &str| {
            sha.len() == 40 && sha.bytes().all(|character| character.is_ascii_hexdigit())
        };
        if self.number == 0
            || !sha_is_valid(&self.head.sha)
            || !sha_is_valid(&self.base.sha)
            || self.base.reference.is_empty()
        {
            return Err(Error::InvalidResponse);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Ref {
    #[serde(rename = "ref")]
    reference: String,
    sha: String,
    repo: Option<Repo>,
}

#[derive(Deserialize)]
struct Repo {
    full_name: String,
}

#[derive(Deserialize)]
struct User {
    login: String,
}

#[derive(Deserialize)]
struct DiscussionComment {
    user: Option<User>,
    created_at: String,
    body: Option<String>,
}

#[derive(Deserialize)]
struct PullFile {
    filename: String,
    previous_filename: Option<String>,
    status: String,
    additions: u64,
    deletions: u64,
    patch: Option<String>,
}

#[derive(Deserialize)]
struct CheckRuns {
    total_count: u64,
    check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
struct CheckRun {
    name: String,
    head_sha: String,
    status: String,
    conclusion: Option<String>,
}

#[derive(Deserialize)]
struct CombinedStatuses {
    sha: String,
    total_count: u64,
    statuses: Vec<Status>,
}

#[derive(Deserialize)]
struct Status {
    context: String,
    state: String,
    description: Option<String>,
}
