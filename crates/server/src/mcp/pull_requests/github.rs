use std::io;

use serde_json::{Map, Value, json};

use super::{
    Context, Error, Github, Repository, Result, forge, identity, insert, same, update_link,
};
use crate::local::repository;

pub(super) async fn call(context: &Context<'_>, name: &str, args: Value) -> Result<Value> {
    let thread = &context.caller.thread_id;
    let scope = forge::project(context, None, None).await?;
    let repo = forge::configured_repo(&scope, args["repository"].as_str())?;
    let client = forge::client()?;
    if name == "pull_request_list" {
        return list(&client, &repo, &args).await;
    }
    if name == "pull_request_create" {
        return create(context, &client, &scope, &repo, &args).await;
    }
    let number = match args["number"].as_u64().filter(|number| *number > 0) {
        Some(number) => number,
        None => branch_pull(&client, &repo, &scope.root)
            .await?
            .ok_or_else(|| Error::invalid("The current branch has no open pull request."))?,
    };
    let route = format!("/repos/{repo}/pulls/{number}");
    let (pull, _) = forge::request(&client, "GET", &route, None).await?;
    let id = identity(&repo, number);
    if matches!(name, "ci_logs" | "ci_rerun") {
        let sha = pull["head"]["sha"]
            .as_str()
            .ok_or_else(|| Error::invalid("GitHub omitted the pull request head."))?;
        let checks = super::ci::call(context, &client, &repo, sha, name, &args).await?;
        if name == "ci_rerun" && checks.iter().any(|c| c["rerun"] == true) {
            // The rerun has already been accepted. A watch update must not prompt a retry.
            if let Err(error) = context.service.edit(|workspace| {
                let thread = workspace.thread_mut(thread)?;
                if let Some(link) = thread
                    .metadata
                    .pull_requests
                    .iter_mut()
                    .find(|link| same(link, &id) && link["watching"] == true)
                {
                    link["observed"]["checks"] = json!("pending");
                }
                Ok(())
            }) {
                tracing::warn!(kind = ?error.kind(), "could not update the pull request watch after a CI rerun");
            }
        }
        return Ok(forge::object_with(id, json!({"checks":checks})));
    }
    if name == "pull_request_read" {
        sync_link(context, thread, &id, &pull, None)?;
        return read(&client, &repo, number, pull, &args).await;
    }
    context
        .service
        .read(|workspace| context.write_thread(workspace, thread).map(|_| ()))??;
    let updated = match name {
        "pull_request_update" => update(&client, &repo, number, &route, &pull, &args).await?,
        "pull_request_respond" => return respond(&client, &repo, number, id, &args).await,
        "pull_request_review" => {
            review(&client, &route, &pull, &args).await?;
            return Ok(id);
        }
        "pull_request_merge" => {
            let merged = merge(&client, &route, &pull, &args).await?;
            let mut latest = pull;
            if merged {
                latest["merged"] = json!(true);
            }
            sync_link(context, thread, &id, &latest, None)?;
            return Ok(forge::object_with(id, json!({"state":state(&latest)})));
        }
        _ => return Err(Error::invalid("Unknown pull request operation.")),
    };
    sync_link(context, thread, &id, &updated, None)?;
    Ok(id)
}

pub(super) fn state(pull: &Value) -> &'static str {
    if pull["merged"] == true || !pull["merged_at"].is_null() {
        "merged"
    } else if pull["state"] == "closed" {
        "closed"
    } else {
        "open"
    }
}

async fn branch_pull(
    client: &Github,
    repo: &Repository,
    cwd: &std::path::Path,
) -> Result<Option<u64>> {
    let root = cwd.to_owned();
    let (branch, head_repo) = tokio::task::spawn_blocking(move || {
        let branch = repository::current_branch(&root);
        let head = repository::current_push_repository(&root);
        (branch, head)
    })
    .await
    .map_err(io::Error::other)?;
    let Some(branch) = branch else {
        return Ok(None);
    };
    let (head_repo, branch) = head_repo.unwrap_or_else(|| (repo.clone(), branch));
    Ok(open_pull(client, repo, &head_repo, &branch, None)
        .await?
        .and_then(|pull| pull["number"].as_u64()))
}

async fn open_pull(
    client: &Github,
    repo: &Repository,
    head_repo: &Repository,
    branch: &str,
    base: Option<&str>,
) -> Result<Option<Value>> {
    let head = format!("{}:{branch}", head_repo.owner);
    let mut query = vec![
        ("state", "open"),
        ("head", head.as_str()),
        ("per_page", "100"),
    ];
    if let Some(base) = base {
        query.push(("base", base));
    }
    let route = forge::query(&format!("/repos/{repo}/pulls"), &query);
    let (rows, _) = forge::request(client, "GET", &route, None).await?;
    Ok(rows
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| {
            row["head"]["ref"] == branch
                && row["head"]["repo"]["full_name"]
                    .as_str()
                    .and_then(Repository::parse)
                    .as_ref()
                    == Some(head_repo)
        })
        .cloned())
}

fn sync_link(
    context: &Context<'_>,
    thread: &str,
    id: &Value,
    pull: &Value,
    source: Option<&str>,
) -> Result<()> {
    if source.is_none()
        && !context.service.read(|workspace| {
            workspace.threads.get(thread).is_some_and(|thread| {
                thread
                    .metadata
                    .pull_requests
                    .iter()
                    .any(|link| same(link, id))
            })
        })?
    {
        return Ok(());
    }
    context.service.edit(|workspace| {
        context.write_thread(workspace, thread)?;
        let record = workspace.thread_mut(thread)?;
        let links = &mut record.metadata.pull_requests;
        if let Some(source) = source {
            insert(links, id, source);
        }
        if let Some(link) = links.iter_mut().find(|link| same(link, id)) {
            update_link(link, pull);
            if state(pull) == "merged" {
                link["watching"] = json!(false);
                if !record.runs.last().is_some_and(|run| run.status.is_active()) {
                    record.metadata.settled_at = Some(super::timestamp());
                }
            }
        }
        Ok(())
    })?;
    Ok(())
}

async fn create(
    context: &Context<'_>,
    client: &Github,
    scope: &forge::ProjectScope,
    repo: &Repository,
    args: &Value,
) -> Result<Value> {
    let title = forge::body(&args["title"], "title", 1024)?;
    let body = args["body"]
        .as_str()
        .ok_or_else(|| Error::invalid("body is required"))?;
    if args["private"] == true {
        return Err(Error::invalid(
            "GitHub does not support writer-only pull requests.",
        ));
    }
    let thread = &context.caller.thread_id;
    context
        .service
        .read(|workspace| context.write_thread(workspace, thread).map(|_| ()))??;
    let labels = names(&args["labels"], "labels")?;
    let requested = args["head"].as_str().map(str::to_owned);
    let root = scope.root.clone();
    let (branch, head_repo, published) = tokio::task::spawn_blocking(move || -> io::Result<_> {
        let branch = requested
            .or_else(|| repository::current_branch(&root))
            .ok_or_else(|| io::Error::other("Select a local branch to create a pull request."))?;
        let reference = format!("refs/heads/{branch}");
        repository::checked(&root, &["check-ref-format", &reference])?;
        repository::checked(&root, &["show-ref", "--verify", &reference])?;
        let (repo, published) = repository::push_repository(&root, &branch)
            .ok_or_else(|| io::Error::other("No GitHub push remote for this branch"))?;
        Ok((branch, repo, published))
    })
    .await
    .map_err(io::Error::other)??;
    let head = format!("{}:{published}", head_repo.owner);
    let requested_base = args["base"].as_str();
    let existing = open_pull(client, repo, &head_repo, &published, requested_base).await?;
    let mut notes = Vec::new();
    let (created, pull) = if let Some(pull) = existing {
        (false, pull)
    } else {
        let base = if let Some(base) = args["base"].as_str() {
            tools_text(base, "base")?.to_owned()
        } else {
            let (info, _) = forge::request(client, "GET", &format!("/repos/{repo}"), None).await?;
            info["default_branch"]
                .as_str()
                .ok_or_else(|| Error::invalid("The repository has no default branch."))?
                .to_owned()
        };
        let root = scope.root.clone();
        let allow_hooks = context.caller.options.permissions
            == Some(ice::orchestration::PermissionMode::FullAccess);
        tokio::task::spawn_blocking(move || repository::push_branch(&root, &branch, allow_hooks))
            .await
            .map_err(io::Error::other)??;
        if !allow_hooks {
            notes.push("The branch was pushed with pre-push hooks disabled in this runtime mode.");
        }
        let data = json!({
            "title":title,"body":body,"base":base,"head":if head_repo == *repo { &published } else { &head },
            "draft":args["draft"].as_bool().unwrap_or_default()
        });
        match forge::request(client, "POST", &format!("/repos/{repo}/pulls"), Some(data)).await {
            Ok((pull, _)) => (true, pull),
            Err(error) => {
                match open_pull(client, repo, &head_repo, &published, Some(&base)).await {
                    Ok(Some(pull)) => (false, pull),
                    _ => return Err(error),
                }
            }
        }
    };
    let number = pull["number"]
        .as_u64()
        .ok_or_else(|| Error::invalid("GitHub returned no pull request number."))?;
    let id = identity(repo, number);
    sync_link(context, thread, &id, &pull, Some("created"))?;
    let mut result = forge::object_with(id, json!({"created":created,"headBranch":published}));
    if !labels.is_empty()
        && forge::request(
            client,
            "POST",
            &format!("/repos/{repo}/issues/{number}/labels"),
            Some(json!({"labels":labels})),
        )
        .await
        .is_err()
    {
        notes.push("The pull request is open, but GitHub did not confirm its labels.");
    }
    if !notes.is_empty() {
        result["note"] = json!(notes.join(" "));
    }
    super::child_report(context, thread, &mut result)?;
    Ok(result)
}

async fn list(client: &Github, repo: &Repository, args: &Value) -> Result<Value> {
    let state_filter = args["state"].as_str().unwrap_or("open");
    let involvement = args["involvement"].as_str().unwrap_or("all");
    let page = forge::page(args["cursor"].as_str())?;
    let limit = args["limit"].as_u64().unwrap_or(20);
    if !(1..=100).contains(&limit)
        || !matches!(state_filter, "open" | "closed" | "merged" | "all")
        || !matches!(involvement, "all" | "reviewing" | "authored")
    {
        return Err(Error::invalid("Invalid pull request filters."));
    }
    let page_text = page.to_string();
    let limit = limit.to_string();
    let search = args["query"]
        .as_str()
        .map(|query| super::tools::text(query, "query", 200))
        .transpose()?;
    let (rows, more) = if search.is_some() || involvement != "all" || state_filter == "merged" {
        let mut query = format!("repo:{repo} is:pr");
        if state_filter != "all" {
            query.push_str(&format!(" is:{state_filter}"));
        }
        if involvement == "reviewing" {
            query.push_str(" review-requested:@me");
        }
        if involvement == "authored" {
            query.push_str(" author:@me");
        }
        if let Some(search) = search {
            query.push(' ');
            query.push_str(search);
        }
        let url = forge::query(
            "/search/issues",
            &[
                ("q", &query),
                ("sort", "updated"),
                ("page", &page_text),
                ("per_page", &limit),
            ],
        );
        let (result, more) = forge::request(client, "GET", &url, None).await?;
        let mut rows = Vec::new();
        for number in result["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["number"].as_u64())
        {
            let (pull, _) = forge::request(
                client,
                "GET",
                &format!("/repos/{repo}/pulls/{number}"),
                None,
            )
            .await?;
            rows.push(pull);
        }
        (rows, more)
    } else {
        let url = forge::query(
            &format!("/repos/{repo}/pulls"),
            &[
                ("state", state_filter),
                ("sort", "updated"),
                ("direction", "desc"),
                ("page", &page_text),
                ("per_page", &limit),
            ],
        );
        let (rows, more) = forge::request(client, "GET", &url, None).await?;
        (rows.as_array().cloned().unwrap_or_default(), more)
    };
    let rows=rows.iter().map(|pull|json!({"number":pull["number"],"title":pull["title"],"url":pull["html_url"],
        "author":pull["user"]["login"],"headBranch":pull["head"]["ref"],"baseBranch":pull["base"]["ref"],"state":state(pull),
        "isDraft":pull["draft"].as_bool().unwrap_or_default(),"reviewDecision":null,"checksState":null,"updatedAt":pull["updated_at"]})).collect::<Vec<_>>();
    Ok(
        json!({"pullRequests":rows,"truncated":more,"nextCursor":more.then(||page.saturating_add(1).to_string())}),
    )
}

async fn read(
    client: &Github,
    repo: &Repository,
    number: u64,
    pull: Value,
    args: &Value,
) -> Result<Value> {
    let include = |section: &str| {
        args["include"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item == section))
    };
    let sha = pull["head"]["sha"].as_str().unwrap_or_default();
    let (check_runs, incomplete) = checks(client, repo, sha).await;
    let counts = counts(&check_runs, incomplete);
    let page = forge::page(args["cursor"].as_str())?;
    let thread_page = if include("threads") { page } else { 1 };
    let (threads, threads_more) = review_threads(client, repo, number, thread_page)
        .await
        .unwrap_or((Vec::new(), true));
    let unresolved = threads
        .iter()
        .filter(|thread| thread["isResolved"] != true)
        .count();
    let mergeability = match pull["mergeable"].as_bool() {
        Some(true) => "mergeable",
        Some(false) => "conflicting",
        None => "unknown",
    };
    let mut result = forge::object_with(
        identity(repo, number),
        json!({
            "title":pull["title"],"state":state(&pull),"isDraft":pull["draft"].as_bool().unwrap_or_default(),
            "author":pull["user"]["login"],"headBranch":pull["head"]["ref"],"baseBranch":pull["base"]["ref"],"headSha":pull["head"]["sha"],
            "mergeability":mergeability,"behindBy":null,"autoMergeEnabled":null,"checks":counts,"unresolvedThreads":unresolved
        }),
    );
    if threads_more {
        result["unresolvedThreadsTruncated"] = json!(true);
    }
    if include("body") {
        result["body"] = json!(pull["body"].as_str().unwrap_or_default());
    }
    if include("checks") {
        result["checkRuns"] = json!(check_runs);
    }
    if include("threads") || include("comments") {
        let mut conversation = json!({"truncated":false,"nextCursor":null});
        let mut more = false;
        if include("threads") {
            conversation["reviewThreads"] = json!(
                threads
                    .into_iter()
                    .filter(|thread| {
                        args["includeResolved"] == true || thread["isResolved"] != true
                    })
                    .collect::<Vec<_>>()
            );
            more = threads_more;
        }
        if include("comments") {
            let (comments, truncated) = comments(client, repo, number, page).await?;
            conversation["comments"] = json!(comments);
            more |= truncated;
        }
        conversation["truncated"] = json!(more);
        conversation["nextCursor"] = json!(more.then(|| page.saturating_add(1).to_string()));
        result["conversation"] = conversation;
    }
    if include("diff") {
        let url = forge::query(
            &format!("/repos/{repo}/pulls/{number}/files"),
            &[("per_page", "20"), ("page", &page.to_string())],
        );
        let (files, more) = forge::request(client, "GET", &url, None).await?;
        let mut patch = String::new();
        let mut truncated = more;
        for file in files.as_array().into_iter().flatten() {
            if let (Some(name), Some(hunks)) = (file["filename"].as_str(), file["patch"].as_str()) {
                let previous = file["previous_filename"].as_str().unwrap_or(name);
                let file_patch = format!(
                    "diff --git a/{previous} b/{name}\n--- a/{previous}\n+++ b/{name}\n{hunks}\n"
                );
                if patch.len().saturating_add(file_patch.len()) > 128 * 1024 {
                    truncated = true;
                    break;
                }
                patch.push_str(&file_patch);
            } else {
                truncated = true;
            }
        }
        result["diff"] = json!({"patch":patch,"truncated":truncated,"nextCursor":more.then(||page.saturating_add(1).to_string())});
    }
    Ok(result)
}

pub(super) async fn checks(client: &Github, repo: &Repository, sha: &str) -> (Vec<Value>, bool) {
    if sha.is_empty() || !sha.bytes().all(|ch| ch.is_ascii_hexdigit()) {
        return (Vec::new(), true);
    }
    let check_runs = format!("/repos/{repo}/commits/{sha}/check-runs?per_page=100");
    let combined_status = format!("/repos/{repo}/commits/{sha}/status?per_page=100");
    let (runs, statuses) = tokio::join!(
        forge::request(client, "GET", &check_runs, None),
        forge::request(client, "GET", &combined_status, None)
    );
    let mut incomplete = false;
    let mut checks = Vec::new();
    if let Ok((runs, more)) = runs {
        incomplete |= more;
        for run in runs["check_runs"].as_array().into_iter().flatten() {
            let state = if run["status"] != "completed" {
                "pending"
            } else {
                match run["conclusion"].as_str() {
                    Some("success") => "success",
                    Some("skipped") => "skipped",
                    Some("neutral") => "neutral",
                    Some("action_required") => "action-required",
                    Some("cancelled") => "cancelled",
                    _ => "failure",
                }
            };
            checks.push(json!({"name":run["name"],"status":state,"description":run["output"]["title"],"url":run["details_url"]}));
        }
    } else {
        incomplete = true;
    }
    if let Ok((statuses, more)) = statuses {
        incomplete |= more;
        for item in statuses["statuses"].as_array().into_iter().flatten() {
            let state = match item["state"].as_str() {
                Some("success") => "success",
                Some("error" | "failure") => "failure",
                _ => "pending",
            };
            checks.push(json!({"name":item["context"],"status":state,"description":item["description"],"url":item["target_url"]}));
        }
    } else {
        incomplete = true;
    }
    (checks, incomplete)
}

fn counts(checks: &[Value], incomplete: bool) -> Value {
    let mut value = json!({"passed":checks.iter().filter(|check|matches!(check["status"].as_str(),Some("success"|"skipped"|"neutral"))).count(),
        "pending":checks.iter().filter(|check|check["status"]=="pending").count(),
        "failed":checks.iter().filter(|check|matches!(check["status"].as_str(),Some("failure"|"cancelled"|"action-required"))).map(|check|check["name"].clone()).collect::<Vec<_>>()});
    if incomplete {
        value["incomplete"] = json!(true);
    }
    value
}

pub(super) async fn observation(
    client: &Github,
    repo: &Repository,
    number: u64,
) -> Result<(Value, Value)> {
    let (pull, _) = forge::request(
        client,
        "GET",
        &format!("/repos/{repo}/pulls/{number}"),
        None,
    )
    .await?;
    let (checks, incomplete) = checks(
        client,
        repo,
        pull["head"]["sha"].as_str().unwrap_or_default(),
    )
    .await;
    let checks_state = if checks.iter().any(|check| {
        matches!(
            check["status"].as_str(),
            Some("failure" | "cancelled" | "action-required")
        )
    }) {
        "failing"
    } else if incomplete || checks.iter().any(|check| check["status"] == "pending") {
        "pending"
    } else {
        "passing"
    };
    let status = json!({"state":state(&pull),"checks":checks_state,"sha":pull["head"]["sha"],
        "comments":pull["comments"],"reviewComments":pull["review_comments"],"mergeable":pull["mergeable"]});
    Ok((pull, status))
}

async fn graphql(client: &Github, query: &str, variables: Value) -> Result<Value> {
    let (result, _) = forge::request(
        client,
        "POST",
        "/graphql",
        Some(json!({"query":query,"variables":variables})),
    )
    .await?;
    if let Some(error) = result["errors"]
        .as_array()
        .and_then(|errors| errors.first())
    {
        return Err(Error::code(
            "orchestration_error",
            error["message"]
                .as_str()
                .unwrap_or("GitHub GraphQL failed."),
        ));
    }
    Ok(result["data"].clone())
}

async fn review_threads(
    client: &Github,
    repo: &Repository,
    number: u64,
    page: u64,
) -> Result<(Vec<Value>, bool)> {
    const QUERY: &str = "query($owner:String!,$name:String!,$number:Int!,$after:String){repository(owner:$owner,name:$name){pullRequest(number:$number){reviewThreads(first:50,after:$after){pageInfo{hasNextPage endCursor} nodes{id path line isResolved isOutdated comments(first:20){pageInfo{hasNextPage} nodes{author{login} body createdAt}}}}}}}";
    let mut after = Value::Null;
    for step in 1..=page.min(20) {
        let data = graphql(
            client,
            QUERY,
            json!({"owner":repo.owner,"name":repo.name,"number":number,"after":after}),
        )
        .await?;
        let threads = &data["repository"]["pullRequest"]["reviewThreads"];
        let more = threads["pageInfo"]["hasNextPage"] == true;
        if step == page {
            let nodes=threads["nodes"].as_array().into_iter().flatten().map(|thread|{
                let comments=thread["comments"]["nodes"].as_array().into_iter().flatten().map(|comment|json!({
                    "author":comment["author"]["login"],"body":comment["body"],"createdAt":comment["createdAt"]
                })).collect::<Vec<_>>();
                json!({"id":thread["id"],"path":thread["path"],"line":thread["line"],"isResolved":thread["isResolved"],
                    "isOutdated":thread["isOutdated"],"comments":comments,"moreComments":thread["comments"]["pageInfo"]["hasNextPage"]})
            }).collect();
            return Ok((nodes, more));
        }
        if !more {
            break;
        }
        after = threads["pageInfo"]["endCursor"].clone();
    }
    Ok((Vec::new(), false))
}

async fn comments(
    client: &Github,
    repo: &Repository,
    number: u64,
    page: u64,
) -> Result<(Vec<Value>, bool)> {
    let page = page.to_string();
    let issue = forge::query(
        &format!("/repos/{repo}/issues/{number}/comments"),
        &[("per_page", "50"), ("page", &page)],
    );
    let review = forge::query(
        &format!("/repos/{repo}/pulls/{number}/reviews"),
        &[("per_page", "50"), ("page", &page)],
    );
    let (discussion, reviews) = tokio::join!(
        forge::request(client, "GET", &issue, None),
        forge::request(client, "GET", &review, None)
    );
    let (discussion, more) = discussion?;
    let (reviews, more_reviews) = reviews?;
    let mut result = Vec::new();
    for (items, review) in [(&discussion, false), (&reviews, true)] {
        result.extend(items.as_array().into_iter().flatten().map(|item|json!({
            "id":item["id"].to_string(),"author":item["user"]["login"],"body":item["body"].as_str().unwrap_or_default(),
            "createdAt":if review{&item["submitted_at"]}else{&item["created_at"]},
            "kind":if review{"review"}else{"issue-comment"},"path":null,"reviewState":item["state"]
        })));
    }
    result.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    Ok((result, more || more_reviews))
}

async fn update(
    client: &Github,
    repo: &Repository,
    number: u64,
    route: &str,
    pull: &Value,
    args: &Value,
) -> Result<Value> {
    let mut changes = Map::new();
    if let Some(title) = args["title"].as_str() {
        changes.insert("title".into(), json!(tools_text(title, "title")?));
    }
    if let Some(body) = args["body"].as_str() {
        changes.insert("body".into(), json!(body));
    }
    if let Some(state) = args["state"].as_str() {
        if !matches!(state, "open" | "closed") {
            return Err(Error::invalid("state must be open or closed."));
        }
        changes.insert("state".into(), json!(state));
    }
    let issue = format!("/repos/{repo}/issues/{number}");
    let reviewers = names(&args["requestReviewers"], "requestReviewers")?;
    let add = names(&args["addLabels"], "addLabels")?;
    let remove = names(&args["removeLabels"], "removeLabels")?;
    if changes.is_empty()
        && args["ready"].is_null()
        && reviewers.is_empty()
        && add.is_empty()
        && remove.is_empty()
    {
        return Err(Error::invalid(
            "Pass a title, body, state, ready flag, label change, or reviewer.",
        ));
    }
    let mut result = pull.clone();
    if !changes.is_empty() {
        result = forge::request(client, "PATCH", route, Some(Value::Object(changes)))
            .await?
            .0;
    }
    if !add.is_empty() {
        forge::request(
            client,
            "POST",
            &format!("{issue}/labels"),
            Some(json!({"labels":add})),
        )
        .await?;
    }
    for label in remove {
        let encoded = url::form_urlencoded::byte_serialize(label.as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        forge::request(client, "DELETE", &format!("{issue}/labels/{encoded}"), None).await?;
    }
    if !reviewers.is_empty() {
        let users = reviewers
            .iter()
            .filter(|name| !name.contains('/'))
            .collect::<Vec<_>>();
        let teams = reviewers
            .iter()
            .filter_map(|name| name.split_once('/').map(|(_, team)| team))
            .collect::<Vec<_>>();
        forge::request(
            client,
            "POST",
            &format!("{route}/requested_reviewers"),
            Some(json!({"reviewers":users,"team_reviewers":teams})),
        )
        .await?;
    }
    if let Some(ready) = args["ready"].as_bool()
        && result["draft"] == ready
    {
        let field = if ready {
            "markPullRequestReadyForReview"
        } else {
            "convertPullRequestToDraft"
        };
        let query = format!(
            "mutation($id:ID!){{{field}(input:{{pullRequestId:$id}}){{pullRequest{{isDraft}}}}}}"
        );
        graphql(client, &query, json!({"id":result["node_id"]})).await?;
        result["draft"] = json!(!ready);
    }
    Ok(result)
}

async fn respond(
    client: &Github,
    repo: &Repository,
    number: u64,
    id: Value,
    args: &Value,
) -> Result<Value> {
    let body = args["body"]
        .as_str()
        .map(|body| tools_text(body, "body"))
        .transpose()?;
    let resolved = args["resolved"].as_bool();
    if body.is_none() && resolved.is_none() {
        return Err(Error::invalid("Give body or resolved."));
    }
    if let Some(thread) = args["reviewThreadId"].as_str() {
        let thread = tools_text(thread, "reviewThreadId")?;
        let mut found = false;
        for page in 1..=20 {
            let (threads, more) = review_threads(client, repo, number, page).await?;
            if threads.iter().any(|candidate| candidate["id"] == thread) {
                found = true;
                break;
            }
            if !more {
                break;
            }
        }
        if !found {
            return Err(Error::invalid(
                "The review thread does not belong to this pull request.",
            ));
        }
        if let Some(body) = body {
            graphql(client,"mutation($id:ID!,$body:String!){addPullRequestReviewThreadReply(input:{pullRequestReviewThreadId:$id,body:$body}){comment{id}}}",
                json!({"id":thread,"body":body})).await?;
        }
        if let Some(resolved) = resolved {
            let field = if resolved {
                "resolveReviewThread"
            } else {
                "unresolveReviewThread"
            };
            let query = format!(
                "mutation($id:ID!){{{field}(input:{{threadId:$id}}){{thread{{id isResolved}}}}}}"
            );
            graphql(client, &query, json!({"id":thread})).await.map_err(|error| {
                if body.is_some() {
                    Error::code("orchestration_error", format!("The reply was posted, but setting resolved failed: {}. Retry without body.", error.into_message()))
                } else {
                    error
                }
            })?;
        }
    } else {
        if resolved.is_some() {
            return Err(Error::invalid(
                "Pass reviewThreadId to resolve a review thread.",
            ));
        }
        forge::request(
            client,
            "POST",
            &format!("/repos/{repo}/issues/{number}/comments"),
            Some(json!({"body":body})),
        )
        .await?;
    }
    Ok(forge::object_with(
        id,
        json!({"replied":body.is_some(),"resolved":resolved}),
    ))
}

async fn review(client: &Github, route: &str, pull: &Value, args: &Value) -> Result<()> {
    let event = match args["verdict"].as_str() {
        Some("approve") => "APPROVE",
        Some("request-changes") => "REQUEST_CHANGES",
        Some("comment") => "COMMENT",
        _ => return Err(Error::invalid("Invalid review verdict.")),
    };
    let mut comments = Vec::new();
    if let Some(lines) = args["comments"].as_array() {
        if lines.len() > 50 {
            return Err(Error::invalid("At most 50 line comments are allowed."));
        }
        for line in lines {
            let number = line["line"]
                .as_u64()
                .filter(|line| *line > 0)
                .ok_or_else(|| Error::invalid("line must be a positive integer"))?;
            let side = match line["side"].as_str() {
                Some("old") => "LEFT",
                None | Some("new") => "RIGHT",
                _ => return Err(Error::invalid("side must be old or new")),
            };
            let mut comment = json!({"path":forge::body(&line["path"],"path",1024)?,"line":number,
                "side":side,"body":forge::body(&line["body"],"body",65_536)?});
            if let Some(start) = line["startLine"]
                .as_u64()
                .filter(|start| *start > 0 && *start <= number)
            {
                comment["start_line"] = json!(start);
                comment["start_side"] = json!(side);
            }
            comments.push(comment);
        }
    }
    let body = args["body"].as_str().unwrap_or_default();
    let mut payload = json!({"event":event,"body":body,"comments":comments});
    if let Some(sha) = args["expectedHeadSha"].as_str() {
        if pull["head"]["sha"] != sha {
            return Err(Error::invalid("The pull request head moved."));
        }
        payload["commit_id"] = json!(sha);
    } else if event == "APPROVE" {
        return Err(Error::invalid(
            "Approving requires expectedHeadSha from pull_request_read.",
        ));
    }
    forge::request(client, "POST", &format!("{route}/reviews"), Some(payload)).await?;
    Ok(())
}

async fn merge(client: &Github, route: &str, pull: &Value, args: &Value) -> Result<bool> {
    let head = args["expectedHeadSha"]
        .as_str()
        .filter(|head| !head.is_empty())
        .ok_or_else(|| Error::invalid("expectedHeadSha is required"))?;
    if pull["head"]["sha"] != head {
        return Err(Error::invalid("The pull request head moved."));
    }
    let method = args["method"].as_str().unwrap_or("merge");
    if !matches!(method, "merge" | "squash" | "rebase") || args["stack"] == true {
        return Err(Error::invalid(
            "This GitHub repository does not support fast-forward or atomic stack merges.",
        ));
    }
    if args["auto"] == true {
        graphql(client,"mutation($id:ID!,$method:PullRequestMergeMethod!,$head:GitObjectID!){enablePullRequestAutoMerge(input:{pullRequestId:$id,mergeMethod:$method,expectedHeadOid:$head}){pullRequest{merged}}}",
            json!({"id":pull["node_id"],"method":method.to_ascii_uppercase(),"head":head})).await?;
        return Ok(false);
    }
    let (result, _) = forge::request(
        client,
        "PUT",
        &format!("{route}/merge"),
        Some(json!({"sha":head,"merge_method":method})),
    )
    .await?;
    if result["merged"] != true {
        return Err(Error::code(
            "orchestration_error",
            result["message"]
                .as_str()
                .unwrap_or("The pull request was not merged."),
        ));
    }
    Ok(true)
}

fn names<'a>(value: &'a Value, name: &str) -> Result<Vec<&'a str>> {
    let Some(items) = value.as_array() else {
        return Ok(Vec::new());
    };
    if !(1..=25).contains(&items.len()) {
        return Err(Error::invalid(format!("{name} accepts 1–25 names.")));
    }
    items
        .iter()
        .map(|item| tools_text(item.as_str().unwrap_or_default(), name))
        .collect()
}

fn tools_text<'a>(value: &'a str, name: &str) -> Result<&'a str> {
    super::tools::text(value, name, 65_536)
}
