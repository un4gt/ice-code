use super::{Context, Error, Github, Repository, Result, forge};
use crate::local::pull_request::Error as GithubError;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use t3coder_core::http::{Client, Options, header};

fn action_job(repo: &Repository, check: &Value) -> Option<u64> {
    let url = url::Url::parse(check["url"].as_str()?).ok()?;
    if url.host_str() != Some("github.com") {
        return None;
    }
    let path = url
        .path()
        .strip_prefix('/')?
        .strip_prefix(&format!("{repo}/"))?;
    let parts: Vec<_> = path.trim_end_matches('/').split('/').collect();
    match parts.as_slice() {
        ["actions", "runs", run, "job" | "jobs", job] if run.parse::<u64>().is_ok() => {
            job.parse().ok()
        }
        ["runs", job] => job.parse().ok(),
        _ => None,
    }
}

async fn logs(
    client: &Github,
    repo: &Repository,
    check: &Value,
    tail: usize,
    http: &Client,
) -> Result<Value> {
    let mut entry =
        json!({"name":check["name"],"url":check["url"],"log":null,"truncated":false,"detail":null});
    let Some(job) = action_job(repo, check) else {
        entry["detail"] = json!("GitHub does not host a job log for this check.");
        return Ok(entry);
    };
    let mut request = http
        .get(format!(
            "https://api.github.com/repos/{repo}/actions/jobs/{job}/logs"
        ))
        .header(header::USER_AGENT, "ice-code")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Ok(token) = std::env::var("ICE_GITHUB_TOKEN") {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let mut response = request
        .send()
        .await
        .map_err(|_| Error::code("orchestration_error", "GitHub log request failed."))?;
    if !response.status().is_success() {
        let status = response.status();
        let message = format!("GitHub job log returned HTTP {status}.");
        if matches!(status.as_u16(), 401 | 403 | 429) {
            return Err(Error::code("orchestration_error", message));
        }
        let route = format!("/repos/{repo}/check-runs/{job}");
        let (run, annotations) = tokio::join!(forge::request(client, "GET", &route, None), async {
            forge::request(
                client,
                "GET",
                &format!("{route}/annotations?per_page=50"),
                None,
            )
            .await
        });
        let mut detail = vec![message];
        if let Ok((run, _)) = &run {
            detail.extend(
                ["title", "summary"]
                    .iter()
                    .filter_map(|key| run["output"][*key].as_str().map(str::to_owned)),
            );
        }
        if let Ok((items, _)) = &annotations {
            detail.extend(forge::strings(items, "message"));
        }
        entry["detail"] = json!(detail.join("\n"));
        return Ok(entry);
    }
    const LIMIT: usize = 4 * 1024 * 1024;
    let mut bytes = Vec::new();
    let mut limited = false;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Error::code("orchestration_error", "GitHub log download failed."))?
    {
        let remaining = LIMIT - bytes.len();
        bytes.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if chunk.len() > remaining {
            limited = true;
            break;
        }
    }
    let log = String::from_utf8_lossy(&bytes);
    let mut stream = log.lines().rev();
    let lines: Vec<_> = stream.by_ref().take(tail).collect();
    let start = stream.next().is_some();
    entry["log"] = json!(lines.into_iter().rev().collect::<Vec<_>>().join("\n"));
    entry["truncated"] = json!(limited || start);
    if limited {
        entry["detail"] = json!("The log is too large; this is from its start.");
    }
    Ok(entry)
}

async fn rerun(
    context: &Context<'_>,
    client: &Github,
    repo: &Repository,
    selected: &[Value],
    sha: &str,
) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    let mut groups = BTreeMap::<u64, Vec<(usize, u64)>>::new();
    for check in selected {
        let mut row = json!({"name":check["name"],"rerun":false,"detail":null});
        if let Some(job) = action_job(repo, check) {
            let job_info = client
                .api("GET", &format!("/repos/{repo}/actions/jobs/{job}"), None)
                .await;
            match job_info {
                Ok((info, _)) => {
                    if let Some(run) = info["run_id"].as_u64().filter(|_| info["head_sha"] == sha) {
                        groups.entry(run).or_default().push((rows.len(), job));
                    } else {
                        row["detail"] = json!("The job no longer matches the pull request head.");
                    }
                }
                Err(
                    error @ (GithubError::Permission(404)
                    | GithubError::Http(_)
                    | GithubError::InvalidResponse),
                ) => {
                    row["detail"] = json!(error.to_string());
                }
                Err(error) => return Err(Error::code("orchestration_error", error.to_string())),
            }
        } else {
            row["detail"] = json!("GitHub does not host this check as an Actions job.");
        }
        rows.push(row);
    }
    for (run, jobs) in groups {
        let mut together = false;
        if jobs.len() > 1 {
            let (info, more) = forge::request(
                client,
                "GET",
                &format!("/repos/{repo}/actions/runs/{run}/jobs?filter=latest&per_page=100"),
                None,
            )
            .await?;
            if let Some(list) = info["jobs"].as_array() {
                let failed: BTreeSet<_> = list
                    .iter()
                    .filter(|j| {
                        matches!(
                            j["conclusion"].as_str(),
                            Some(
                                "failure"
                                    | "cancelled"
                                    | "timed_out"
                                    | "action_required"
                                    | "startup_failure"
                            )
                        )
                    })
                    .filter_map(|j| j["id"].as_u64())
                    .collect();
                together = !more
                    && info["total_count"].as_u64() == Some(list.len() as u64)
                    && failed == jobs.iter().map(|(_, id)| *id).collect();
            }
        }
        let first = jobs[0].1;
        let path = if together {
            format!("/repos/{repo}/actions/runs/{run}/rerun-failed-jobs")
        } else {
            format!("/repos/{repo}/actions/jobs/{first}/rerun")
        };
        context
            .service
            .read(|workspace| context.active_caller(workspace).map(|_| ()))??;
        let result = forge::request(client, "POST", &path, None).await;
        let detail = result.err().map(Error::into_message);
        for (index, job) in jobs {
            if together || job == first {
                rows[index]["rerun"] = json!(detail.is_none());
                rows[index]["detail"] = json!(detail);
            } else {
                rows[index]["detail"] =
                    json!("GitHub accepts one job rerun at a time for this workflow run.");
            }
        }
    }
    Ok(rows)
}

pub(super) async fn call(
    context: &Context<'_>,
    client: &Github,
    repo: &Repository,
    sha: &str,
    name: &str,
    args: &Value,
) -> Result<Vec<Value>> {
    let (checks, incomplete) = super::github::checks(client, repo, sha).await;
    if incomplete {
        return Err(Error::code(
            "orchestration_error",
            "GitHub returned an incomplete list of checks for this head.",
        ));
    }
    let wanted = args["check"].as_str();
    let selected: Vec<_> = checks
        .into_iter()
        .filter(|c| match wanted {
            Some(wanted) => c["name"].as_str() == Some(wanted),
            None => matches!(
                c["status"].as_str(),
                Some("failure" | "cancelled" | "action-required")
            ),
        })
        .collect();
    if wanted.is_some() && selected.is_empty() {
        return Err(Error::invalid(
            "That check is absent from this pull request.",
        ));
    }
    if name == "ci_rerun" {
        return rerun(context, client, repo, &selected, sha).await;
    }
    let tail = args["tailLines"].as_u64().unwrap_or(200);
    if !(1..=2000).contains(&tail) {
        return Err(Error::invalid("tailLines must be between 1 and 2000."));
    }
    let http = Client::new(Options {
        https_only: true,
        follow_redirects: true,
        use_env_proxy: true,
        timeout: Some(Duration::from_secs(60)),
        ..Default::default()
    })
    .map_err(|e| Error::code("orchestration_error", e.to_string()))?;
    let mut rows = Vec::new();
    for check in &selected {
        rows.push(logs(client, repo, check, tail as usize, &http).await?);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests;
