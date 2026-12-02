use std::{collections::BTreeMap, io};

use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::{Thread, timestamp};

use super::{
    forge,
    tools::{self, Context, Error, Result},
};
use crate::local::pull_request::{Repository, github::Github};

mod github;
mod guides;
pub(crate) use guides::guide_for_client;

pub(super) fn definitions() -> Vec<Value> {
    let string = json!({"type":"string"});
    let flag = json!({"type":"boolean"});
    let number = json!({"type":"integer","minimum":1});
    let target =
        json!({"threadId":string,"url":string,"repository":string,"number":number,"host":string});
    let own = json!({"repository":string,"number":number});
    let words = json!({"type":"array","items":string});
    let states = json!({"type":"array","items":{"enum":["open","closed","merged"]}});
    let def = tools::definition;
    let mut definitions = vec![
        def(
            "link_pull_request",
            "Link a pull request to a thread.",
            target.clone(),
            &[],
            false,
        ),
        def(
            "link_pull_requests",
            "Link several pull request URLs to a thread.",
            json!({"threadId":string,"urls":words}),
            &["urls"],
            false,
        ),
        def(
            "unlink_pull_request",
            "Remove a pull request link from a thread.",
            target.clone(),
            &[],
            false,
        ),
        def(
            "unlink_pull_requests",
            "Remove links whose last known state matches.",
            json!({"threadId":string,"states":states}),
            &["states"],
            false,
        ),
        def(
            "list_thread_pull_requests",
            "List a thread's linked pull requests and stack order.",
            json!({"threadId":string,"states":states,"cursor":string}),
            &[],
            true,
        ),
        def(
            "watch_pull_request",
            "Watch a pull request for changes and wake the calling thread.",
            forge::object_with(
                target.clone(),
                json!({"until":{"enum":["checks","merged"]}}),
            ),
            &[],
            false,
        ),
        def(
            "unwatch_pull_request",
            "Stop watching a pull request and keep it linked.",
            target,
            &[],
            false,
        ),
        def(
            "pull_request_read",
            "Read a pull request's state, checks and requested detail.",
            forge::object_with(
                own.clone(),
                json!({"include":{"type":"array","items":{"enum":["body","checks","threads","comments","diff"]}},
                "includeResolved":flag,"cursor":string}),
            ),
            &[],
            true,
        ),
        def(
            "pull_request_list",
            "List pull requests in this thread's repository.",
            json!({"state":{"enum":["open","closed","merged","all"]},"involvement":{"enum":["all","reviewing","authored"]},
                "query":string,"limit":{"type":"integer","minimum":1,"maximum":100},"cursor":string}),
            &[],
            true,
        ),
        def(
            "pull_request_create",
            "Publish this thread's branch, open its pull request, and link it.",
            json!({"title":string,"body":string,"base":string,"draft":flag,"private":flag}),
            &["title", "body"],
            false,
        ),
        def(
            "pull_request_update",
            "Update a pull request's metadata, labels or reviewers.",
            forge::object_with(
                own.clone(),
                json!({"title":string,"body":string,"ready":flag,
                "state":{"enum":["open","closed"]},"addLabels":words,"removeLabels":words,"requestReviewers":words}),
            ),
            &[],
            false,
        ),
        def(
            "pull_request_respond",
            "Reply to a review thread, resolve it, or comment on a pull request.",
            forge::object_with(
                own.clone(),
                json!({"reviewThreadId":string,"body":string,"resolved":flag}),
            ),
            &[],
            false,
        ),
        def(
            "pull_request_review",
            "Submit a review with optional line comments.",
            forge::object_with(
                own.clone(),
                json!({"verdict":{"enum":["approve","request-changes","comment"]},"body":string,
                "comments":{"type":"array","maxItems":50,"items":{"type":"object","properties":{
                    "path":string,"line":number,"startLine":number,"side":{"enum":["old","new"]},"body":string},
                    "required":["path","line","body"]}}}),
            ),
            &["verdict"],
            false,
        ),
        def(
            "pull_request_merge",
            "Merge a pull request with the specified head SHA as a precondition.",
            forge::object_with(
                own,
                json!({"expectedHeadSha":string,"method":{"enum":["merge","squash","rebase","fast-forward"]},"auto":flag,"stack":flag}),
            ),
            &["expectedHeadSha"],
            false,
        ),
    ];
    definitions.extend(guides::definitions());
    definitions
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    thread_id: Option<String>,
    url: Option<String>,
    repository: Option<String>,
    number: Option<u64>,
    host: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Links {
    #[serde(flatten)]
    target: Target,
    urls: Option<Vec<String>>,
    states: Option<Vec<String>>,
    cursor: Option<String>,
    until: Option<String>,
}

pub(super) fn forge_only(name: &str) -> bool {
    name.starts_with("pull_request_")
}

pub(super) async fn call(context: &Context<'_>, name: &str, args: Value) -> Result<Value> {
    match name {
        "write_pull_request_guides" => return guides::write(context, args).await,
        "read_pull_request_guide" => return guides::read(context, args).await,
        _ => {}
    }
    if forge_only(name) {
        return github::call(context, name, args).await;
    }
    let input: Links = tools::decode(args)?;
    let id = context.thread_id(input.target.thread_id.as_deref());
    match name {
        "list_thread_pull_requests" => list(context, id, input.states, input.cursor),
        "unlink_pull_requests" => unlink_by_state(context, id, input.states),
        "link_pull_requests" => link_batch(context, id, input.urls),
        "link_pull_request"
        | "unlink_pull_request"
        | "watch_pull_request"
        | "unwatch_pull_request" => {
            context
                .service
                .read(|workspace| context.write_thread(workspace, id).map(|_| ()))??;
            let (repo, number) = parse_target(&input.target)?;
            let target = identity(&repo, number);
            if name == "watch_pull_request" {
                watch(context, id, repo, number, target, input.until.as_deref()).await
            } else {
                let (changed, _) = context.service.edit(|workspace| {
                    context.write_thread(workspace, id)?;
                    let thread = workspace.thread_mut(id)?;
                    let links = &mut thread.metadata.pull_requests;
                    if name == "link_pull_request" {
                        return Ok(insert(links, &target, "agent"));
                    }
                    let index = links.iter().position(|link| same(link, &target));
                    Ok(match (name, index) {
                        ("unlink_pull_request", Some(index)) => {
                            links.remove(index);
                            true
                        }
                        ("unwatch_pull_request", Some(index)) => {
                            let watch = links[index]["watching"].as_bool().unwrap_or(false);
                            links[index]["watching"] = json!(false);
                            links[index]["watchStartedAt"] = Value::Null;
                            watch
                        }
                        _ => false,
                    })
                })?;
                let mut result = match name {
                    "link_pull_request" => {
                        forge::object_with(target, json!({"alreadyLinked":!changed}))
                    }
                    "unlink_pull_request" => {
                        json!({"host":"github.com","repository":repo.to_string(),"number":number,"wasLinked":changed})
                    }
                    _ => {
                        forge::object_with(target, json!({"watching":false,"wasWatching":changed}))
                    }
                };
                if name == "link_pull_request" {
                    child_report(context, id, &mut result)?;
                }
                Ok(result)
            }
        }
        _ => Err(Error::invalid("Unknown pull request tool.")),
    }
}

fn parse_target(target: &Target) -> Result<(Repository, u64)> {
    if target
        .host
        .as_deref()
        .is_some_and(|host| host != "github.com")
    {
        return Err(Error::invalid("The target is not on GitHub."));
    }
    if let Some(url) = &target.url {
        return forge::from_url(url, "pull");
    }
    let repo = target
        .repository
        .as_deref()
        .and_then(Repository::parse)
        .ok_or_else(|| Error::invalid("Provide a pull request URL, or a repository and number."))?;
    let number = target
        .number
        .filter(|number| *number > 0)
        .ok_or_else(|| Error::invalid("Pass a pull request number."))?;
    Ok((repo, number))
}

fn same(left: &Value, right: &Value) -> bool {
    left["host"] == right["host"]
        && left["repository"] == right["repository"]
        && left["number"] == right["number"]
}

pub(super) fn identity(repo: &Repository, number: u64) -> Value {
    json!({"host":"github.com","repository":repo.to_string(),"number":number,"url":format!("https://github.com/{repo}/pull/{number}")})
}

fn insert(links: &mut Vec<Value>, target: &Value, source: &str) -> bool {
    if links.iter().any(|link| same(link, target)) {
        return false;
    }
    links.push(forge::object_with(target.clone(),json!({"source":source,"watching":false,
        "watchStartedAt":null,"state":null,"title":null,"headBranch":null,"baseBranch":null,"isDraft":null,"stack":null})));
    true
}

fn child_report(context: &Context<'_>, id: &str, result: &mut Value) -> Result<()> {
    if id == context.caller.thread_id
        && context.service.read(|workspace| {
            workspace
                .threads
                .get(id)
                .is_some_and(|thread| thread.metadata.delegated_task.is_some())
        })?
    {
        result["next"] =
            json!("End your reply with: PR <full URL>, head <SHA>, checks and reviews <state>.");
    }
    Ok(())
}

fn link_batch(context: &Context<'_>, thread: &str, urls: Option<Vec<String>>) -> Result<Value> {
    let urls = urls
        .filter(|urls| !urls.is_empty())
        .ok_or_else(|| Error::invalid("Pass at least one URL."))?;
    let (mut result,_)=context.service.edit(|workspace|{
        context.write_thread(workspace,thread)?;
        let links=&mut workspace.thread_mut(thread)?.metadata.pull_requests;
        let mut added:BTreeMap<Repository,Vec<u64>>=BTreeMap::new();
        let mut existing:BTreeMap<Repository,Vec<u64>>=BTreeMap::new();
        let mut invalid=Vec::new();
        let mut total=0;
        for url in urls {
            match forge::from_url(&url,"pull") {
                Ok((repo,number)) => {
                    if insert(links,&identity(&repo,number),"agent") {
                        added.entry(repo).or_default().push(number);total+=1;
                    } else {
                        let group=existing.entry(repo).or_default();
                        if !group.contains(&number){group.push(number);}
                    }
                }
                Err(_)=>invalid.push(url),
            }
        }
        let groups=|values:BTreeMap<Repository,Vec<u64>>| values.into_iter().map(|(repo,numbers)|
            json!({"host":"github.com","repository":repo.to_string(),"numbers":numbers})).collect::<Vec<_>>();
        let mut result=json!({"linked":groups(added),"alreadyLinked":groups(existing),"linkedCount":total});
        if !invalid.is_empty(){result["invalidUrls"]=json!(invalid);}
        Ok(result)
    })?;
    child_report(context, thread, &mut result)?;
    Ok(result)
}

fn filter(states: Option<Vec<String>>, required: bool) -> Result<Vec<String>> {
    let states = states.unwrap_or_default();
    if (required && states.is_empty())
        || states
            .iter()
            .any(|state| !matches!(state.as_str(), "open" | "closed" | "merged"))
    {
        return Err(Error::invalid(
            "states may contain open, closed, or merged.",
        ));
    }
    Ok(states)
}

fn unlink_by_state(context: &Context<'_>, id: &str, states: Option<Vec<String>>) -> Result<Value> {
    let states = filter(states, true)?;
    let (result,_)=context.service.edit(|workspace|{
        context.write_thread(workspace,id)?;
        let links=&mut workspace.thread_mut(id)?.metadata.pull_requests;
        let mut removed:BTreeMap<(String,String),Vec<u64>>=BTreeMap::new();
        let size=links.len();
        links.retain(|link|{
            if let Some(state)=link["state"].as_str().filter(|state|states.iter().any(|candidate|candidate==state))
                && let (Some(repo),Some(number))=(link["repository"].as_str(),link["number"].as_u64())
            {
                removed.entry((repo.to_owned(),state.to_owned())).or_default().push(number);
                false
            }else{true}
        });
        let groups=removed.into_iter().map(|((repo,state),numbers)|json!({"host":"github.com","repository":repo,"state":state,"numbers":numbers})).collect::<Vec<_>>();
        Ok(json!({"unlinked":groups,"unlinkedCount":size-links.len(),"remaining":links.len()}))
    })?;
    Ok(result)
}

fn list(
    context: &Context<'_>,
    id: &str,
    states: Option<Vec<String>>,
    cursor: Option<String>,
) -> Result<Value> {
    let states = filter(states, false)?;
    let page = forge::page(cursor.as_deref())?;
    let cursor = page.saturating_sub(1).saturating_mul(20) as usize;
    Ok(context.service.read(|workspace|->io::Result<_>{
        let thread=tools::thread(workspace,id)?;
        let links=thread.metadata.pull_requests.iter().filter(|link|states.is_empty()
            || link["state"].as_str().is_some_and(|state|states.iter().any(|candidate|candidate==state))).collect::<Vec<_>>();
        let mut page_items=Vec::new();
        let mut chains=Vec::new();
        for link in links.iter().skip(cursor).take(20) {
            let mut current=*link;
            let mut chain=vec![link["number"].clone()];
            while let Some(base)=current["baseBranch"].as_str() {
                let Some(previous)=links.iter().find(|candidate|candidate["repository"]==link["repository"]
                    && candidate["headBranch"]==base && !chain.contains(&candidate["number"])) else {break;};
                current=previous;
                chain.push(previous["number"].clone());
            }
            let mut value=public_link(link);
            if chain.len()>1 {
                chain.reverse();
                value["stack"]=json!({"kind":"derived","position":chain.len(),"size":chain.len()});
                chains.push(json!({"kind":"derived","numbers":chain}));
            }
            page_items.push(value);
        }
        let next=cursor.saturating_add(page_items.len());
        Ok(json!({"pullRequests":page_items,"chains":chains,"nextCursor":(next<links.len()).then(||(page+1).to_string())}))
    })??)
}

fn public_link(link: &Value) -> Value {
    let mut value = link.clone();
    if let Some(object) = value.as_object_mut() {
        for internal in ["watchStartedAt", "watchUntil", "observed", "lastPolled"] {
            object.remove(internal);
        }
    }
    value
}

pub(super) fn summary(thread: &Thread) -> Value {
    let links=thread.metadata.pull_requests.iter().filter(|link| link["state"]!= "closed" && link["state"]!="merged")
        .take(5).map(|link|json!({"host":link["host"],"repository":link["repository"],"number":link["number"],"url":link["url"],
            "source":link["source"],"state":link["state"],"watching":link["watching"],"watchStartedAt":link["watchStartedAt"]})).collect::<Vec<_>>();
    json!({"pullRequests":links,"pullRequestCount":thread.metadata.pull_requests.len(),
        "openPullRequestCount":thread.metadata.pull_requests.iter().filter(|link| link["state"]=="open").count()})
}

async fn watch(
    context: &Context<'_>,
    thread: &str,
    repo: Repository,
    number: u64,
    target: Value,
    until: Option<&str>,
) -> Result<Value> {
    let client = forge::client()?;
    if until.is_some_and(|until| !matches!(until, "checks" | "merged")) {
        return Err(Error::invalid("until must be checks or merged."));
    }
    let (pull, observed) = github::observation(&client, &repo, number).await?;
    let state = github::state(&pull);
    let checks = observed["checks"].as_str().unwrap_or("pending");
    let (was_watching, _) = context.service.edit(|workspace| {
        context.write_thread(workspace, thread)?;
        let thread = workspace.thread_mut(thread)?;
        if thread.metadata.delegated_task.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Watch pull requests from a top-level thread.",
            ));
        }
        insert(&mut thread.metadata.pull_requests, &target, "agent");
        let link = thread
            .metadata
            .pull_requests
            .iter_mut()
            .find(|link| same(link, &target))
            .expect("linked PR");
        let watching = link["watching"].as_bool().unwrap_or(false);
        update_link(link, &pull);
        link["watching"] = json!(state == "open");
        if !watching {
            link["watchStartedAt"] = json!(timestamp());
        }
        let mode = until
            .or(link["watchUntil"].as_str())
            .unwrap_or("checks")
            .to_owned();
        link["watchUntil"] = json!(mode);
        if !watching {
            link["observed"] = observed.clone();
        }
        Ok(watching)
    })?;
    let mut result = forge::object_with(
        target,
        json!({"watching":state=="open","wasWatching":was_watching,"checksState":checks}),
    );
    if state != "open" {
        result["state"] = json!(state);
        result["next"] = json!(format!(
            "This PR is already {state}. Report that and end your turn."
        ));
    } else if checks == "passing" {
        result["next"] =
            json!("Checks already pass on this head. The watch stays on for later changes.");
    } else {
        result["next"] = json!("End your turn. Changes to this pull request wake the thread.");
    }
    Ok(result)
}

pub(crate) fn update_link(link: &mut Value, pull: &Value) {
    link["state"] = json!(github::state(pull));
    link["title"] = pull["title"].clone();
    link["headBranch"] = pull["head"]["ref"].clone();
    link["baseBranch"] = pull["base"]["ref"].clone();
    link["isDraft"] = pull["draft"].clone();
}

pub(crate) async fn observe(repo: &Repository, number: u64) -> Option<(Value, Value)> {
    github::observation(&forge::client().ok()?, repo, number)
        .await
        .ok()
}

pub(crate) fn waiting(thread: &Thread) -> bool {
    thread.metadata.pull_requests.iter().any(|link| {
        link["watching"] == true
            && (link["watchUntil"] == "merged" || link["observed"]["checks"] == "pending")
    })
}
