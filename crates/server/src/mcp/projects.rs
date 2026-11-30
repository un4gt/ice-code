use std::{
    cmp::Reverse,
    fs, io,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::{
    orchestration::{Project, ThreadMutation, Workspace, timestamp},
    workspace,
};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    threads,
    tools::{self, Context, Error, Result},
};
use crate::local::{Session, repository};

pub(super) fn definitions() -> Vec<Value> {
    let field = json!({"type":"string"});
    let flag = json!({"type":"boolean"});
    let integer = json!({"type":"integer"});
    let scripts = json!({"type":"array","items":{"type":"object"}});
    let model = json!({"type":["object","null"],"properties":{"instanceId":field,"model":field,
        "options":{"type":"array","items":{"type":"object","properties":{"id":field,"value":{}},"required":["id","value"]}}},
        "required":["instanceId","model"]});
    let folders = json!({"type":"array","maxItems":128,"items":{"type":"object","properties":{"path":field,"name":field},"required":["path","name"]}});
    let def = tools::definition;
    vec![
        def(
            "ice_project_list",
            "List registered projects. Pages can shift.",
            json!({"cursor":integer,"limit":integer}),
            &[],
            true,
        ),
        def(
            "ice_project_read",
            "Read one project's workspace and saved scripts.",
            json!({"projectId":field}),
            &["projectId"],
            true,
        ),
        def(
            "ice_project_create",
            "Register a folder, or create a new local Git project from a title.",
            json!({"title":field,"workspaceRoot":field,"createWorkspaceRootIfMissing":flag,
                   "defaultModelSelection":{"type":"null"},"scripts":scripts,"trackedFolders":folders}),
            &["title"],
            false,
        ),
        def(
            "ice_project_update",
            "Update a project's title, workspace, default model or scripts.",
            json!({"projectId":field,"title":field,"workspaceRoot":field,
                   "defaultModelSelection":model,"scripts":scripts,"trackedFolders":folders,
                   "defaultThreadEnvMode":{"enum":["local","worktree",null]},"projectIcon":{"type":["object","null"]},
                   "faviconPath":{"type":["string","null"]},"pinned":flag,"archived":flag,"autoPull":flag}),
            &["projectId"],
            false,
        ),
        def(
            "ice_project_delete",
            "Delete the project record. Nonempty projects need force. Files stay on disk.",
            json!({"projectId":field,"force":flag}),
            &["projectId"],
            false,
        ),
        def(
            "ice_project_clone",
            "Clone a Git URL into a new or empty destination. Register it with ice_project_create.",
            json!({"remoteUrl":field,"destinationPath":field,"provider":field,"repository":field,"protocol":{"enum":["auto","ssh","https"]}}),
            &["destinationPath"],
            false,
        ),
    ]
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    cursor: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    project_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Create {
    title: String,
    workspace_root: Option<PathBuf>,
    create_workspace_root_if_missing: Option<bool>,
    default_model_selection: Option<Value>,
    scripts: Option<Vec<Script>>,
    tracked_folders: Option<Vec<TrackedFolder>>,
}

#[derive(Deserialize)]
struct TrackedFolder {
    path: PathBuf,
    name: String,
    #[serde(default)]
    discovered: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Script {
    id: String,
    name: String,
    command: String,
    icon: ScriptIcon,
    run_on_worktree_create: bool,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum ScriptIcon {
    Play,
    Test,
    Lint,
    Configure,
    Build,
    Debug,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Update {
    project_id: String,
    title: Option<String>,
    workspace_root: Option<PathBuf>,
    scripts: Option<Vec<Script>>,
    tracked_folders: Option<Vec<TrackedFolder>>,
    pinned: Option<bool>,
    archived: Option<bool>,
    auto_pull: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delete {
    project_id: String,
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Clone {
    destination_path: PathBuf,
    remote_url: Option<String>,
    provider: Option<String>,
    repository: Option<String>,
    protocol: Option<String>,
}

pub(super) async fn call(context: &Context<'_>, name: &str, arguments: Value) -> Result<Value> {
    match name {
        "ice_project_list" => list(context, tools::decode(arguments)?).await,
        "ice_project_read" => {
            let input: Target = tools::decode(arguments)?;
            let mut selected = context
                .service
                .read(|workspace| project(workspace, &input.project_id).cloned())??;
            Ok(tokio::task::spawn_blocking(move || {
                selected.discovered_folders =
                    crate::local::project_folders::discover(&selected.root);
                projection(&selected)
            })
            .await
            .map_err(io::Error::other)?)
        }
        "ice_project_create" => create(context, tools::decode(arguments)?).await,
        "ice_project_update" => {
            let input = tools::decode(arguments.clone())?;
            update(context, input, arguments).await
        }
        "ice_project_delete" => delete(context, tools::decode(arguments)?).await,
        "ice_project_clone" => clone_repository(context, tools::decode(arguments)?).await,
        _ => Err(Error::invalid("Unknown Ice Code project tool")),
    }
}

fn project<'a>(workspace: &'a Workspace, id: &str) -> io::Result<&'a Project> {
    workspace
        .projects
        .get(id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The project was not found."))
}

pub(crate) fn projection(project: &Project) -> Value {
    let model = project.default_model.as_ref().map(|model| {
        threads::model_config(
            model,
            &project.default_model_options.clone().unwrap_or_default(),
        )
    });
    let added = project
        .tracked_folders
        .iter()
        .filter(|folder| !project.discovered_folders.contains_key(*folder))
        .take(128)
        .map(|folder| {
            let name = project
                .tracked_folder_names
                .get(folder)
                .map(String::as_str)
                .or_else(|| Path::new(folder).file_name().and_then(|name| name.to_str()))
                .unwrap_or(folder);
            json!({"path":folder,"name":name})
        })
        .collect::<Vec<_>>();
    let folders = project
        .discovered_folders
        .iter()
        .take(128 - added.len())
        .map(|(path, name)| json!({"path":path,"name":name,"discovered":true}))
        .chain(added)
        .collect::<Vec<_>>();
    let mut value = json!({"id":project.id,"title":project.title,"workspaceRoot":project.root,
        "defaultModelSelection":model,"scripts":project.scripts,"trackedFolders":folders,
        "projectIcon":project.project_icon,"faviconPath":project.favicon_path,"defaultThreadEnvMode":project.default_thread_env_mode,
        "pinnedAt":project.pinned_at,"archivedAt":project.archived_at,"createdAt":project.created_at,
        "updatedAt":project.updated_at,"deletedAt":null});
    if let Some(auto_pull) = project.auto_pull {
        value["autoPull"] = json!(auto_pull);
    }
    value
}

async fn list(context: &Context<'_>, input: List) -> Result<Value> {
    let cursor = input.cursor.unwrap_or_default();
    let limit = tools::page_limit(input.limit, 20, 100)?;
    let (page, next) = context.service.read(|workspace| {
        let mut projects: Vec<_> = workspace.projects.values().collect();
        projects.sort_by_key(|project| Reverse((&project.updated_at, &project.id)));
        let page: Vec<_> = projects
            .iter()
            .copied()
            .skip(cursor)
            .take(limit)
            .cloned()
            .collect();
        let next = cursor.saturating_add(page.len());
        (page, (next < projects.len()).then_some(next))
    })?;
    Ok(tokio::task::spawn_blocking(move || {
        let projects = page
            .into_iter()
            .map(|mut project| {
                project.discovered_folders = crate::local::project_folders::discover(&project.root);
                projection(&project)
            })
            .collect::<Vec<_>>();
        json!({"projects":projects,"nextCursor":next})
    })
    .await
    .map_err(io::Error::other)?)
}

fn scripts(input: Vec<Script>) -> Result<Vec<Value>> {
    let mut ids = std::collections::HashSet::new();
    input
        .into_iter()
        .map(|script| {
            let id = tools::text(&script.id, "script id", 256)?;
            if !ids.insert(id.to_owned()) {
                return Err(Error::invalid("Duplicate project script id"));
            }
            let mut value = Value::Object(script.extra);
            value["id"] = json!(id);
            value["name"] = json!(tools::text(&script.name, "script name", 200)?);
            value["command"] = json!(tools::text(&script.command, "script command", 120_000)?);
            value["icon"] = json!(script.icon);
            value["runOnWorktreeCreate"] = json!(script.run_on_worktree_create);
            Ok(value)
        })
        .collect()
}

fn caller_directory(context: &Context<'_>) -> Result<PathBuf> {
    Ok(context.service.read(|workspace| -> io::Result<_> {
        let caller = context.active_caller(workspace)?;
        Ok(project(workspace, &caller.project_id)?.root.clone())
    })??)
}

async fn create(context: &Context<'_>, input: Create) -> Result<Value> {
    context.can_write_environment()?;
    let title = tools::text(&input.title, "title", 200)?.to_owned();
    if input.default_model_selection.is_some() {
        return Err(Error::invalid(
            "Use ice_project_update to set a default model after creation.",
        ));
    }
    let Some(root) = input.workspace_root else {
        if input.scripts.is_some()
            || input.create_workspace_root_if_missing.is_some()
            || input.tracked_folders.is_some()
        {
            return Err(Error::invalid(
                "A new Git project from a title accepts only title.",
            ));
        }
        let session = Session(context.service.clone());
        let parent = context.service.userdata().join("projects");
        return Ok(tokio::task::spawn_blocking(move || -> io::Result<_> {
            fs::create_dir_all(&parent)?;
            let project = session.create_git_project(&parent, &parent, &title, None)?;
            fs::write(project.root.join("README.md"), format!("# {title}\n"))?;
            let assets=project.root.join("assets");
            fs::create_dir(&assets)?;
            let initials=title.chars().filter(|ch|ch.is_alphanumeric()).take(2).collect::<String>().to_uppercase();
            fs::write(assets.join("icon.svg"),format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128"><rect width="128" height="128" rx="24" fill="#3a5477"/><text x="64" y="83" text-anchor="middle" font-family="sans-serif" font-size="54" fill="#fff">{initials}</text></svg>"##
            ))?;
            let commit =
                repository::checked(&project.root, &["-c","core.safecrlf=false","add","--force","--","README.md","assets/icon.svg"]).and_then(|_| {
                    repository::checked(&project.root, &["commit", "-m", "Initial commit"])
                });
            let (mut output,_)=session.0.edit(|workspace| {
                let project=workspace.projects.get_mut(&project.id).ok_or_else(||io::Error::other("Project was removed"))?;
                project.favicon_path=Some("assets/icon.svg".into());
                Ok(projection(project))
            })?;
            if let Err(error) = commit {
                output["commitError"] = json!(error.to_string());
            }
            Ok(output)
        })
        .await
        .map_err(io::Error::other)??);
    };
    let cwd = caller_directory(context)?;
    let scripts = input.scripts.map(scripts).transpose()?.unwrap_or_default();
    let folders = input
        .tracked_folders
        .map(tracked_folders)
        .transpose()?
        .unwrap_or_default();
    let create = input.create_workspace_root_if_missing.unwrap_or_default();
    let (root, discovered) = tokio::task::spawn_blocking(move || -> io::Result<_> {
        let root = workspace::open_directory(&root, &cwd, create)?;
        let discovered = crate::local::project_folders::discover(&root);
        Ok((root, discovered))
    })
    .await
    .map_err(io::Error::other)??;
    let (result, _) = context.service.edit(|workspace| {
        context.active_caller(workspace)?;
        let id = Uuid::new_v4().to_string();
        check_tracked_folders(&root, &folders)?;
        workspace.add_project(id.clone(), root, title, None)?;
        let project = workspace
            .projects
            .get_mut(&id)
            .expect("project was registered");
        project.scripts = scripts;
        project.tracked_folders = folders.keys().cloned().collect();
        project.tracked_folder_names = folders;
        project.discovered_folders = discovered;
        Ok(projection(project))
    })?;
    Ok(result)
}

async fn update(context: &Context<'_>, input: Update, arguments: Value) -> Result<Value> {
    context.can_write_environment()?;
    let title = input
        .title
        .as_deref()
        .map(|value| tools::text(value, "title", 512))
        .transpose()?
        .map(str::to_owned);
    let scripts = input.scripts.map(scripts).transpose()?;
    let model = arguments
        .get("defaultModelSelection")
        .cloned()
        .map(tools::decode::<Option<threads::ModelConfig>>)
        .transpose()?;
    let model = match model {
        Some(Some(model)) => {
            context
                .service
                .validate_model(&model.selection, Some(&input.project_id))?;
            let options = model.turn_options(None)?;
            context
                .service
                .validate_options(&model.selection, &options)?;
            Some(Some((model.selection, options)))
        }
        Some(None) => Some(None),
        None => None,
    };
    let environment = arguments
        .get("defaultThreadEnvMode")
        .cloned()
        .map(tools::decode)
        .transpose()?;
    let favicon = arguments
        .get("faviconPath")
        .cloned()
        .map(tools::decode::<Option<String>>)
        .transpose()?;
    if let Some(Some(path)) = &favicon {
        let path = tools::text(path, "faviconPath", 1024)?;
        if !Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "avif" | "gif" | "icns" | "ico" | "jpg" | "jpeg" | "png" | "svg" | "webp"
                )
            })
        {
            return Err(Error::invalid("Choose an image file for faviconPath."));
        }
    }
    let icon = arguments.get("projectIcon").cloned();
    if let Some(icon) = icon.as_ref().filter(|icon| !icon.is_null()) {
        match icon["kind"].as_str() {
            Some("lucide") if icon["name"].is_string() && icon["color"].is_string() => {}
            Some("emoji") if icon["emoji"].is_string() => {}
            Some("monogram") if icon["text"].is_string() && icon["color"].is_string() => {}
            _ => return Err(Error::invalid("Invalid project icon.")),
        }
    }
    let folders = input.tracked_folders.map(tracked_folders).transpose()?;
    let root = if let Some(root) = input.workspace_root {
        let cwd = caller_directory(context)?;
        Some(
            tokio::task::spawn_blocking(move || -> io::Result<_> {
                let root = workspace::open_directory(&root, &cwd, false)?;
                let discovered = crate::local::project_folders::discover(&root);
                Ok((root, discovered))
            })
            .await
            .map_err(io::Error::other)??,
        )
    } else {
        None
    };
    let (updated, _) = context.service.edit(|workspace| {
        context.active_caller(workspace)?;
        if let Some((root, _)) = &root
            && workspace
                .projects
                .values()
                .any(|project| project.id != input.project_id && project.root == *root)
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "The workspace is already registered to a project.",
            ));
        }
        let project = workspace
            .projects
            .get_mut(&input.project_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The project was not found."))?;
        if let Some((root, discovered)) = root {
            project.root = root;
            project.discovered_folders = discovered;
        }
        check_tracked_folders(
            &project.root,
            folders.as_ref().unwrap_or(&project.tracked_folder_names),
        )?;
        if let Some(title) = title {
            project.title = title;
        }
        if let Some(model) = model {
            let (model, options) = model.unzip();
            project.default_model = model;
            project.default_model_options = options;
        }
        if let Some(scripts) = scripts {
            project.scripts = scripts;
        }
        if let Some(mode) = environment {
            project.default_thread_env_mode = mode;
        }
        if let Some(icon) = icon {
            project.project_icon = (!icon.is_null()).then_some(icon);
        }
        if let Some(favicon) = favicon {
            project.favicon_path = favicon;
        }
        if let Some(pinned) = input.pinned {
            project.pinned_at = pinned.then(timestamp);
        }
        if let Some(archived) = input.archived {
            project.archived_at = archived.then(timestamp);
        }
        if let Some(auto_pull) = input.auto_pull {
            project.auto_pull = Some(auto_pull);
        }
        if let Some(folders) = folders {
            project.tracked_folders = folders.keys().cloned().collect();
            project.tracked_folder_names = folders;
        }
        project.updated_at = timestamp();
        Ok(projection(project))
    })?;
    Ok(updated)
}

async fn delete(context: &Context<'_>, input: Delete) -> Result<Value> {
    context.can_write_environment()?;
    if input.project_id == threads::scratch_project_id(context) {
        return Err(Error::invalid(
            "The built-in Scratch project must be removed in Settings.",
        ));
    }
    let threads = context.service.read(|workspace| {
        let project_id = &input.project_id;
        workspace
            .threads
            .values()
            .filter(|thread| thread.project_id == *project_id && !thread.is_side_chat())
            .map(|thread| thread.id.clone())
            .collect::<Vec<_>>()
    })?;
    if input.force
        && threads
            .iter()
            .any(|thread| thread == &context.caller.thread_id)
    {
        return Err(Error::invalid(
            "Delete the project from a thread outside it.",
        ));
    }
    if input.force {
        let session = Session(context.service.clone());
        for id in threads {
            session.delete_thread(&id).await?;
        }
    }
    let (deleted, _) = context.service.edit(|workspace| {
        context.active_caller(workspace)?;
        let mut deleted = projection(project(workspace, &input.project_id)?);
        let threads: Vec<_> = workspace
            .threads
            .values()
            .filter(|thread| thread.project_id == input.project_id)
            .map(|thread| thread.id.clone())
            .collect();
        if !input.force && !threads.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The project is not empty; force=true is required to delete it.",
            ));
        }
        for thread in &threads {
            if workspace.threads.contains_key(thread) {
                workspace.mutate_thread(
                    thread,
                    ThreadMutation::Delete,
                    OffsetDateTime::now_utc(),
                )?;
            }
        }
        workspace.projects.remove(&input.project_id);
        workspace
            .scheduled_tasks
            .retain(|_, task| task.project_id != input.project_id);
        let at = timestamp();
        deleted["updatedAt"] = json!(at);
        deleted["deletedAt"] = json!(at);
        Ok(deleted)
    })?;
    Ok(deleted)
}

async fn clone_repository(context: &Context<'_>, input: Clone) -> Result<Value> {
    context.can_write_environment()?;
    let (remote, source) = match (input.remote_url, input.repository) {
        (Some(url), None) => (
            tools::text(&url, "remoteUrl", 4000)?.to_owned(),
            Value::Null,
        ),
        (None, Some(repository)) => {
            let provider = input.provider.as_deref().unwrap_or("github");
            let host = match provider {
                "github" => "github.com",
                "gitlab" => "gitlab.com",
                _ => {
                    return Err(Error::invalid(
                        "Use a supported repository provider or a remoteUrl.",
                    ));
                }
            };
            let repository = crate::local::pull_request::Repository::parse(&repository)
                .ok_or_else(|| Error::invalid("Pass a repository as owner/name."))?;
            let url = format!("https://{host}/{repository}");
            let ssh = format!("git@{host}:{repository}.git");
            let remote = match input.protocol.as_deref().unwrap_or("auto") {
                "ssh" => ssh.clone(),
                "auto" | "https" => url.clone(),
                _ => return Err(Error::invalid("Invalid clone protocol.")),
            };
            (
                remote,
                json!({"provider":provider,"nameWithOwner":repository.to_string(),"url":url,"sshUrl":ssh}),
            )
        }
        _ => return Err(Error::invalid("Pass remoteUrl or repository.")),
    };
    let cwd = caller_directory(context)?;
    let destination = input.destination_path;
    Ok(tokio::task::spawn_blocking(move || -> io::Result<_> {
        let destination = if destination.is_absolute() {
            destination
        } else {
            cwd.join(destination)
        };
        let name = destination
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "Choose a clone destination")
            })?;
        let parent = destination.parent().unwrap_or(Path::new("."));
        let parent = workspace::open_directory(parent, &cwd, false)?;
        repository::checked(&parent, &["clone", "--", &remote, &format!("./{name}")])?;
        let root = workspace::open_directory(&parent.join(name), &cwd, false)?;
        Ok(json!({"cwd":root,"remoteUrl":remote,"repository":source}))
    })
    .await
    .map_err(io::Error::other)??)
}

fn tracked_folders(
    input: Vec<TrackedFolder>,
) -> Result<std::collections::BTreeMap<String, String>> {
    if input.len() > 128 {
        return Err(Error::invalid("At most 128 tracked folders are allowed."));
    }
    let mut folders = std::collections::BTreeMap::new();
    for folder in input.into_iter().filter(|folder| !folder.discovered) {
        if !folder.path.is_absolute() {
            return Err(Error::invalid("A tracked folder needs an absolute path."));
        }
        let path = workspace::open_directory(&folder.path, &folder.path, false)
            .or_else(|_| std::path::absolute(&folder.path))
            .map_err(|_| Error::invalid("Invalid folder path."))?
            .into_os_string()
            .into_string()
            .map_err(|_| Error::invalid("Invalid folder path."))?;
        let name = tools::text(&folder.name, "name", 128)?.to_owned();
        if folders.insert(path, name).is_some() {
            return Err(Error::invalid("The same folder was selected twice."));
        }
    }
    Ok(folders)
}

fn check_tracked_folders(
    root: &Path,
    folders: &std::collections::BTreeMap<String, String>,
) -> io::Result<()> {
    if folders.keys().any(|folder| root.starts_with(folder)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "A project cannot track its own folder or one of its parents.",
        ));
    }
    Ok(())
}
