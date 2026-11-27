use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    forge,
    tools::{self, Context, Error, Result},
};
use crate::local::pull_request::Repository;

pub(super) fn definitions() -> Vec<Value> {
    let string = json!({"type":"string"});
    let target = json!({"url":string,"key":string,"projectId":string});
    let thread_target = forge::object_with(target.clone(), json!({"threadId":string}));
    let def = tools::local_definition;
    vec![
        def(
            "list_issues",
            "List issues in a project's tracker.",
            json!({"projectId":string,
            "state":{"enum":["all","open","closed"]},"query":string,"limit":{"type":"integer","minimum":1,"maximum":100},"cursors":{"type":"object"}}),
            &[],
            true,
        ),
        def(
            "read_issue",
            "Read the issue, comments, labels, and states.",
            target.clone(),
            &[],
            true,
        ),
        def(
            "create_issue",
            "Create a new issue in the project's tracker.",
            json!({"projectId":string,"scope":string,
            "title":string,"body":string,"labels":{"type":"array","items":string},"assignees":{"type":"array","items":string}}),
            &["title"],
            false,
        ),
        def(
            "comment_on_issue",
            "Post a comment on an issue.",
            forge::object_with(target.clone(), json!({"body":string})),
            &["body"],
            false,
        ),
        def(
            "set_issue_state",
            "Move an issue to one of the states shown by read_issue.",
            forge::object_with(target, json!({"state":string})),
            &["state"],
            false,
        ),
        def(
            "link_issue",
            "Link an issue to a thread.",
            thread_target.clone(),
            &[],
            false,
        ),
        def(
            "unlink_issue",
            "Remove the issue link from a thread.",
            thread_target,
            &[],
            false,
        ),
        def(
            "list_thread_issues",
            "Read the issues linked to a thread.",
            json!({"threadId":string}),
            &[],
            true,
        ),
    ]
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    url: Option<String>,
    key: Option<String>,
    project_id: Option<String>,
    thread_id: Option<String>,
    scope: Option<String>,
    title: Option<String>,
    body: Option<String>,
    labels: Option<Vec<String>>,
    assignees: Option<Vec<String>>,
    state: Option<String>,
    query: Option<String>,
    limit: Option<usize>,
    cursors: Option<std::collections::BTreeMap<String, String>>,
}

pub(super) async fn call(context: &Context<'_>, name: &str, args: Value) -> Result<Value> {
    let input: Input = tools::decode(args)?;
    let thread = context.thread_id(input.thread_id.as_deref());
    if name == "list_thread_issues" {
        return Ok(context.service.read(|workspace| {
            tools::thread(workspace, thread).map(|thread| json!({"issues":thread.metadata.issues}))
        })??);
    }
    if matches!(name, "link_issue" | "unlink_issue") {
        context
            .service
            .read(|workspace| context.write_thread(workspace, thread).map(|_| ()))??;
    }
    let scope = forge::project(
        context,
        input.project_id.as_deref(),
        input.thread_id.as_deref(),
    )
    .await?;
    if name == "list_issues" {
        return list(&scope, input).await;
    }
    if name == "create_issue" {
        let repo = forge::configured_repo(&scope, input.scope.as_deref())?;
        let title = tools::text(input.title.as_deref().unwrap_or_default(), "title", 1024)?;
        let body = input.body.as_deref().unwrap_or_default();
        if body.encode_utf16().count() > 65_536
            || input
                .labels
                .as_ref()
                .is_some_and(|labels| labels.len() > 50)
            || input
                .assignees
                .as_ref()
                .is_some_and(|assignees| assignees.len() > 25)
        {
            return Err(Error::invalid(
                "Issue body or label and assignee lists are too large.",
            ));
        }
        let client = forge::client()?;
        let (issue, _) = forge::request(
            &client,
            "POST",
            &format!("/repos/{repo}/issues"),
            Some(
                json!({"title":title,"body":body,"labels":input.labels.unwrap_or_default(),
                "assignees":input.assignees.unwrap_or_default()}),
            ),
        )
        .await?;
        let number = issue["number"]
            .as_u64()
            .ok_or_else(|| Error::invalid("The tracker returned no issue number"))?;
        return Ok(forge::object_with(
            identity(&scope.project_id, &repo, number),
            json!({"displayKey":format!("#{number}")}),
        ));
    }
    let (repo, number) = if let Some(url) = &input.url {
        forge::from_url(url, "issues")?
    } else {
        let key = input
            .key
            .as_deref()
            .ok_or_else(|| Error::invalid("Pass either the issue url or its key."))?;
        let number = key
            .trim()
            .trim_start_matches('#')
            .parse()
            .ok()
            .filter(|number| *number > 0)
            .ok_or_else(|| Error::invalid("The issue key must be a positive number."))?;
        (forge::configured_repo(&scope, None)?, number)
    };
    let id = identity(&scope.project_id, &repo, number);
    if name == "unlink_issue" {
        let (changed, _) = context.service.edit(|workspace| {
            context.write_thread(workspace, thread)?;
            let issues = &mut workspace.thread_mut(thread)?.metadata.issues;
            let count = issues.len();
            issues.retain(|issue| issue["scope"] != id["scope"] || issue["key"] != id["key"]);
            Ok(count != issues.len())
        })?;
        return Ok(forge::object_with(id, json!({"wasLinked":changed})));
    }
    let route = format!("/repos/{repo}/issues/{number}");
    let writable = scope.repos.contains(&repo);
    let client = forge::client()?;
    if name == "comment_on_issue" || name == "set_issue_state" {
        if !writable {
            return Err(Error::denied(
                "This issue is outside the project's tracker.",
            ));
        }
        if name == "comment_on_issue" {
            let body = tools::text(input.body.as_deref().unwrap_or_default(), "body", 65_536)?;
            forge::request(
                &client,
                "POST",
                &format!("{route}/comments"),
                Some(json!({"body":body})),
            )
            .await?;
        } else {
            let state = input.state.as_deref().unwrap_or_default();
            let data = match state.trim().to_lowercase().as_str() {
                "open" | "reopened" => json!({"state":"open"}),
                "completed" => json!({"state":"closed","state_reason":"completed"}),
                "not planned" | "not_planned" => {
                    json!({"state":"closed","state_reason":"not_planned"})
                }
                _ => return Err(Error::invalid("Use a state listed by read_issue.")),
            };
            forge::request(&client, "PATCH", &route, Some(data)).await?;
        }
        return Ok(id);
    }
    let (issue, _) = forge::request(&client, "GET", &route, None).await?;
    if !issue["pull_request"].is_null() {
        return Err(Error::invalid("The target is a pull request."));
    }
    if name == "link_issue" {
        let (already,_)=context.service.edit(|workspace| {
            context.write_thread(workspace,thread)?;
            let links=&mut workspace.thread_mut(thread)?.metadata.issues;
            let already=links.iter().any(|entry|entry["scope"]==id["scope"] && entry["key"]==id["key"]);
            if !already {links.push(forge::object_with(id.clone(),
                json!({"source":"agent","displayKey":format!("#{number}"),"title":issue["title"]}))); }
            Ok(already)
        })?;
        return Ok(forge::object_with(id, json!({"alreadyLinked":already})));
    }
    let comments_route = forge::query(
        &format!("{route}/comments"),
        &[("per_page", "50"), ("direction", "desc")],
    );
    let (comments, more) = forge::request(&client, "GET", &comments_route, None).await?;
    let comments=comments.as_array().into_iter().flatten().map(|comment|json!({
        "id":comment["id"].to_string(),"author":comment["user"]["login"],"body":comment["body"],"createdAt":comment["created_at"],
    })).collect::<Vec<_>>();
    Ok(forge::object_with(
        entry(id, &issue, number),
        json!({
            "writable":writable,"capabilities":{"create":true,"edit":true,"comment":true,"labels":true,"assignees":true,
                "reactions":true,"templates":true,"linkedPullRequests":false,"events":true,"search":true},
            "states":[{"category":"open","name":"Open"},{"category":"closed","name":"Completed","closeReason":"completed"},
                {"category":"closed","name":"Not planned","closeReason":"not_planned"}],
            "createdAt":issue["created_at"],"closedAt":issue["closed_at"],"body":issue["body"].as_str().unwrap_or_default(),
            "comments":comments,"commentsTruncated":more,"linkedPullRequests":[],
        }),
    ))
}

async fn list(scope: &forge::ProjectScope, input: Input) -> Result<Value> {
    let state = input.state.as_deref().unwrap_or("open");
    if !matches!(state, "open" | "closed" | "all") {
        return Err(Error::invalid("state must be open, closed, or all"));
    }
    let limit = input.limit.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(Error::invalid("limit must be between 1 and 100"));
    }
    let query = input
        .query
        .as_deref()
        .map(|query| tools::text(query, "query", 200))
        .transpose()?;
    let client = forge::client()?;
    let mut entries = Vec::new();
    let mut cursors = serde_json::Map::new();
    let mut errors = Vec::new();
    if scope.repos.is_empty() {
        errors.push(json!({"projectId":scope.project_id,"message":"The project has no configured issue tracker."}));
    }
    for repo in &scope.repos {
        let key = repo.to_string();
        if input
            .cursors
            .as_ref()
            .is_some_and(|cursors| !cursors.contains_key(&key))
        {
            continue;
        }
        let page = forge::page(
            input
                .cursors
                .as_ref()
                .and_then(|cursors| cursors.get(&key).map(String::as_str)),
        )?;
        let page_text = page.to_string();
        let limit = limit.to_string();
        let route = if let Some(query) = query {
            let query = format!(
                "{query} repo:{repo} is:issue{}",
                if state == "all" {
                    String::new()
                } else {
                    format!(" is:{state}")
                }
            );
            forge::query(
                "/search/issues",
                &[
                    ("q", &query),
                    ("sort", "updated"),
                    ("page", &page_text),
                    ("per_page", &limit),
                ],
            )
        } else {
            forge::query(
                &format!("/repos/{repo}/issues"),
                &[
                    ("state", state),
                    ("sort", "updated"),
                    ("page", &page_text),
                    ("per_page", &limit),
                ],
            )
        };
        match forge::request(&client, "GET", &route, None).await {
            Ok((result, more)) => {
                let items = if query.is_some() {
                    &result["items"]
                } else {
                    &result
                };
                entries.extend(items.as_array().into_iter().flatten().filter_map(|issue| {
                    let number = issue["number"]
                        .as_u64()
                        .filter(|_| issue["pull_request"].is_null())?;
                    Some(entry(
                        identity(&scope.project_id, repo, number),
                        issue,
                        number,
                    ))
                }));
                if more {
                    cursors.insert(key, json!(page.saturating_add(1).to_string()));
                }
            }
            Err(error) => {
                errors.push(json!({"projectId":scope.project_id,"message":error.json()["message"]}))
            }
        }
    }
    entries.sort_by(|a, b| b["updatedAt"].as_str().cmp(&a["updatedAt"].as_str()));
    Ok(json!({"issues":entries,"nextCursors":cursors,"errors":errors}))
}

fn identity(project: &str, repo: &Repository, number: u64) -> Value {
    json!({"projectId":project,"tracker":"github","host":"github.com","scope":repo.to_string(),"key":number.to_string(),
        "url":format!("https://github.com/{repo}/issues/{number}")})
}

fn entry(id: Value, issue: &Value, number: u64) -> Value {
    let state = if issue["state"] == "open" {
        json!({"category":"open","name":"Open"})
    } else if issue["state_reason"] == "not_planned" {
        json!({"category":"closed","name":"Not planned","closeReason":"not_planned"})
    } else {
        json!({"category":"closed","name":"Completed","closeReason":"completed"})
    };
    forge::object_with(
        id,
        json!({"displayKey":format!("#{number}"),"title":issue["title"],"state":state,
        "author":issue["user"]["login"],"assignees":forge::strings(&issue["assignees"],"login"),
        "labels":forge::strings(&issue["labels"],"name"),"updatedAt":issue["updated_at"],
        "commentCount":issue["comments"].as_u64().unwrap_or_default()}),
    )
}
