use futures_util::{StreamExt, stream};
use serde::Deserialize;
use t3coder_core::orchestration::Project;

use super::{Context, Error, Result, Target, Value, forge, identity, json, parse_target, tools};
use crate::{
    local::pull_request::repositories,
    orchestration::review_guides::{self, Request},
};

pub(super) fn definitions() -> [Value; 2] {
    let target = json!({"url":{"type":"string"},"repository":{"type":"string"},
        "host":{"type":"string"},"number":{"type":"integer","minimum":1}});
    [
        tools::definition(
            "write_pull_request_guides",
            "Start review guides for 1–20 pull requests in temporary checkouts. Reuses a running guide for the same head. Read it with read_pull_request_guide. Requires review guides to be enabled in Settings.",
            json!({"pullRequests":{"type":"array","minItems":1,"maxItems":20,
                "items":{"type":"object","properties":target}}}),
            &["pullRequests"],
            false,
        ),
        tools::definition(
            "read_pull_request_guide",
            "Read a pull request's stored guide, its current head, and the generation status.",
            target,
            &[],
            true,
        ),
    ]
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Batch {
    pull_requests: Vec<Target>,
}

pub(super) async fn write(context: &Context<'_>, args: Value) -> Result<Value> {
    let batch: Batch = tools::decode(args)?;
    if !(1..=20).contains(&batch.pull_requests.len()) {
        return Err(Error::invalid("Pass 1–20 pull requests."));
    }
    let (caller, mut projects, enabled) =
        context.service.read(|workspace| -> std::io::Result<_> {
            let caller = context.active_caller(workspace)?.clone();
            let mut projects = workspace
                .projects
                .values()
                .filter(|project| project.archived_at.is_none())
                .cloned()
                .collect::<Vec<_>>();
            projects.sort_by_key(|project| project.id != caller.project_id);
            Ok((caller, projects, workspace.review_guides_enabled))
        })??;
    let client = if enabled {
        Some(forge::client()?)
    } else {
        None
    };
    let projects = tokio::task::spawn_blocking(move || {
        projects
            .drain(..)
            .map(|project| (repositories(&project.root), project))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(std::io::Error::other)?;
    let results = stream::iter(batch.pull_requests.into_iter().map(|target| {
        let client = &client;
        let caller = &caller;
        let projects = &projects;
        async move {
            let outcome = |base, outcome, detail| forge::object_with(base, json!({"outcome":outcome,"detail":detail}));
            let (repo, number) = match parse_target(&target) {
                Ok(target) => target,
                Err(error) => {
                    let base = json!({"host":target.host.unwrap_or_default(),
                        "repository":target.repository.unwrap_or_default(),
                        "number":target.number.unwrap_or_default(),"url":target.url.unwrap_or_default()});
                    return outcome(base, "failed", Some(error.into_message()));
                }
            };
            let base = identity(&repo, number);
            let Some(client) = client else {
                return outcome(base, "failed", Some("Review guides are off. Turn them on in Settings → Source control & issues.".into()));
            };
            let project = projects.iter().find(|(repositories, _)| repositories.contains(&repo)).map(|(_, project)| project);
            let Some(project) = project else {
                return outcome(base, "failed", Some("Open a project with a checkout of this pull request's repository.".into()));
            };
            let result = async {
                let route = format!("/repos/{repo}/pulls/{number}");
                let (pull, _) = forge::request(client, "GET", &route, None).await?;
                let options = super::super::threads::defaults(caller);
                let model = project.default_model.clone().unwrap_or_else(|| caller.model.clone());
                let effort = if model == caller.model {
                    options.reasoning_effort
                } else {
                    project.default_model_options.as_ref().and_then(|options| options.reasoning_effort.clone())
                };
                let request = request(project, repo, number, &pull, model, effort)?;
                let _claim = context.service.guide_start.lock().await;
                let (latest, _) = forge::request(client, "GET", &route, None).await?;
                if latest["head"]["sha"].as_str() != Some(&request.head) {
                    return Err(Error::invalid("The pull request changed while the guide was starting. Try again."));
                }
                context.service.start_review_guide(request, |workspace| {
                    context.active_caller(workspace)?;
                    if !workspace.projects.contains_key(&project.id) {
                        return Err(std::io::Error::other("The project was removed."));
                    }
                    Ok(())
                }).map_err(Error::from)
            }.await;
            match result {
                Ok(true) => outcome(base, "started", None),
                Ok(false) => outcome(base, "running", None),
                Err(error) => outcome(base, "failed", Some(error.into_message())),
            }
        }
    })).buffered(4).collect::<Vec<_>>().await;
    Ok(json!({"guides":results}))
}

pub(super) async fn read(context: &Context<'_>, args: Value) -> Result<Value> {
    let target: Target = tools::decode(args)?;
    let (repo, number) = parse_target(&target)?;
    let client = forge::client()?;
    let (pull, _) = forge::request(
        &client,
        "GET",
        &format!("/repos/{repo}/pulls/{number}"),
        None,
    )
    .await?;
    let key = review_guides::key(&repo, number);
    let stored = context
        .service
        .read(|workspace| workspace.pull_request_guides.get(&key).cloned())?
        .unwrap_or_default();
    let head = pull["head"]["sha"].as_str();
    let stale = stored
        .guide
        .as_ref()
        .zip(head)
        .is_some_and(|(guide, head)| guide["headSha"] != head);
    Ok(forge::object_with(
        identity(&repo, number),
        json!({
            "guide":stored.guide,"run":stored.run,"currentHeadSha":head,"stale":stale
        }),
    ))
}

pub(crate) async fn guide_for_client(
    state: &crate::ServerState,
    payload: Value,
    generate: bool,
) -> std::io::Result<Value> {
    use crate::orchestration::CODEX_INSTANCE;
    use std::io;
    use t3coder_core::orchestration::ModelSelection;

    let service = &state.orchestration;
    let target: Target = serde_json::from_value(payload.clone())?;
    let as_io = |error: Error| io::Error::other(error.into_message());
    let (repo, number) = parse_target(&target).map_err(as_io)?;
    let key = review_guides::key(&repo, number);
    let mut head = None;
    if generate {
        let id = payload["projectId"]
            .as_str()
            .ok_or_else(|| io::Error::other("Missing project ID"))?;
        let project = service
            .read(|ws| {
                ws.projects
                    .get(id)
                    .filter(|p| p.archived_at.is_none())
                    .cloned()
            })?
            .ok_or_else(|| io::Error::other("Open the pull request's project first."))?;
        let root = project.root.clone();
        let repos = tokio::task::spawn_blocking(move || repositories(&root))
            .await
            .map_err(io::Error::other)?;
        if !repos.contains(&repo) {
            return Err(io::Error::other(
                "The project does not have a matching GitHub remote.",
            ));
        }
        let (model, effort) = {
            let catalogs = service.catalog.borrow();
            let catalog = catalogs
                .get(CODEX_INSTANCE)
                .filter(|c| c.enabled_for(Some(id)))
                .ok_or_else(|| {
                    io::Error::other("Enable Codex in this project to generate a review guide.")
                })?;
            if let Some(selection) = project
                .default_model
                .as_ref()
                .filter(|m| m.instance_id == CODEX_INSTANCE)
            {
                (
                    selection.clone(),
                    project
                        .default_model_options
                        .as_ref()
                        .and_then(|o| o.reasoning_effort.clone()),
                )
            } else {
                let model = catalog
                    .models
                    .iter()
                    .find(|m| m.is_default)
                    .or_else(|| catalog.models.first())
                    .ok_or_else(|| {
                        io::Error::other("Codex has no available model for review guides.")
                    })?;
                (
                    ModelSelection {
                        instance_id: catalog.instance_id.clone(),
                        model: model.slug.clone(),
                    },
                    model.default_reasoning_effort.clone(),
                )
            }
        };
        let client = forge::client().map_err(as_io)?;
        let _claim = service.guide_start.lock().await;
        let (pull, _) = forge::request(
            &client,
            "GET",
            &format!("/repos/{repo}/pulls/{number}"),
            None,
        )
        .await
        .map_err(as_io)?;
        let request = request(&project, repo, number, &pull, model, effort).map_err(as_io)?;
        head = Some(request.head.clone());
        service.start_review_guide(request, |ws| {
            if ws
                .projects
                .get(id)
                .is_some_and(|p| p.root == project.root && p.archived_at.is_none())
            {
                Ok(())
            } else {
                Err(io::Error::other(
                    "The project changed while starting the review guide.",
                ))
            }
        })?;
    }
    service.read(|ws| {
        let record = ws.pull_request_guides.get(&key);
        json!({"guide":record.and_then(|r|r.guide.as_ref()), "run":record.and_then(|r|r.run.as_ref()), "currentHeadSha":head})
    })
}

fn request(
    project: &Project,
    repo: crate::local::pull_request::Repository,
    number: u64,
    pull: &Value,
    model: t3coder_core::orchestration::ModelSelection,
    effort: Option<String>,
) -> Result<Request> {
    let head = pull["head"]["sha"]
        .as_str()
        .ok_or_else(|| Error::invalid("GitHub did not report the PR's head commit."))?;
    let base = pull["base"]["ref"]
        .as_str()
        .ok_or_else(|| Error::invalid("GitHub did not report the PR's base branch."))?;
    Ok(Request {
        root: project.root.clone(),
        repo,
        number,
        head: head.to_owned(),
        base_branch: base.to_owned(),
        title: pull["title"].as_str().unwrap_or_default().to_owned(),
        body: pull["body"].as_str().unwrap_or_default().to_owned(),
        model,
        effort,
    })
}
