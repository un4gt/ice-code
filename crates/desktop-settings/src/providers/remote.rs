pub use ice_desktop_client::remote::{Remote, Snapshot};
use serde_json::{Value, json};
use std::io;
pub(super) fn patch(snapshot: &Snapshot, change: super::Change) -> io::Result<Value> {
    use super::Change;
    match change {
        Change::InstallClaudeRuntime(id) => Ok(
            json!({"patch": {}, "providerInstanceMutation": {"operation": "installClaudeRuntime", "instanceId": id}}),
        ),
        Change::RemoveInstance(id) => Ok(
            json!({"patch": {}, "providerInstanceMutation": {"operation": "remove", "instanceId": id}}),
        ),
        Change::Preferences(patch) => Ok(json!({"patch":patch})),
        Change::Project(..) => Err(io::Error::other(
            "Project edits require the latest settings",
        )),
        other => {
            let id = match &other {
                Change::UpdateCustom(id, ..) | Change::Toggle(id, _) | Change::Custom(id, ..) => id,
                Change::Configure(d) => &d.id,
                _ => unreachable!(),
            };
            let create = matches!(&other,Change::Configure(d) if d.create);
            let mut instance = if let Change::Configure(draft) = &other
                && draft.create
            {
                json!({"driver":draft.driver.driver_kind(),"config":{}})
            } else {
                snapshot.instances[id].clone()
            };
            if !instance.is_object() {
                return Err(io::Error::other("Unknown remote provider"));
            }
            match &other {
                Change::Toggle(_, enabled) => {
                    instance["enabled"] = json!(enabled);
                    instance["config"]["enabled"] = json!(enabled);
                }
                Change::Configure(d) => {
                    if let Some(settings) = &d.instance_settings {
                        settings.write_instance(&mut instance);
                    }
                    instance["displayName"] = json!(d.display_name);
                    instance["config"]["binaryPath"] = json!(d.command);
                    instance["enabled"] = json!(d.enabled);
                }
                Change::UpdateCustom(_, slug, name, capabilities) => {
                    let mut models = snapshot
                        .providers
                        .get(id)
                        .ok_or_else(|| io::Error::other("Unknown provider"))?
                        .custom_models
                        .clone();
                    let model = models
                        .iter_mut()
                        .find(|m| m.slug() == slug)
                        .ok_or_else(|| io::Error::other("Custom model was removed"))?;
                    model.update(name, capabilities.clone());
                    instance["config"]["customModels"] = json!(models);
                }
                Change::Custom(_, slug, add) => {
                    let mut models = snapshot
                        .providers
                        .get(id)
                        .ok_or_else(|| io::Error::other("Unknown provider"))?
                        .custom_models
                        .clone();
                    if *add && !models.iter().any(|entry| entry.slug() == slug) {
                        models.push(ice::provider::CustomModel::Slug(slug.trim().into()));
                    }
                    if !add {
                        models.retain(|entry| entry.slug() != slug);
                    }
                    instance["config"]["customModels"] = json!(models);
                }
                _ => unreachable!(),
            }
            let mut mutation = json!({"operation":"upsert","instanceId":id,"instance":instance});
            if create {
                mutation["create"] = json!(true);
            }
            Ok(json!({"patch":{},"providerInstanceMutation":mutation}))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{Change, Editor, ProviderState, connections::Source};
    use iced::futures::StreamExt;
    use std::{env, fs, path::Path, process::Stdio};
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::time::{Duration, timeout};

    #[tokio::test]
    #[ignore = "set ICE_TEST_SERVER_BINARY to a built ice CLI"]
    async fn paired_server_publishes_saved_preferences_and_model_catalogs() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let settings = root.path().join(".config/ice");
        fs::create_dir_all(&settings)?;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../providers/claude/src/fixtures/sidecar.mjs");
        let fixture = serde_json::to_string(&fixture)?;
        fs::write(
            settings.join("config.toml"),
            format!(
                "[providers.codex]\ndriver='codex'\nenabled=false\n[providers.claude]\ndriver='claude'\nsidecar_path={fixture}\nclaude_path={fixture}\n"
            ),
        )?;
        let binary = env::var_os("ICE_TEST_SERVER_BINARY")
            .ok_or_else(|| io::Error::other("Set ICE_TEST_SERVER_BINARY"))?;
        let mut child = tokio::process::Command::new(binary)
            .args([
                "--port",
                "0",
                "--no-browser",
                "--dev-url",
                "http://localhost:5737",
                "--base-dir",
            ])
            .arg(root.path().join("data"))
            .arg(root.path())
            .current_dir(root.path())
            .env("USERPROFILE", root.path())
            .env("HOME", root.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let outcome = timeout(Duration::from_secs(60), async {
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("Missing server output"))?;
            let mut lines = BufReader::new(stdout).lines();
            let mut origin = None;
            let url = loop {
                let line = lines
                    .next_line()
                    .await?
                    .ok_or_else(|| io::Error::other("Server stopped during startup"))?;
                if let Some(address) = line
                    .strip_prefix("ICE Code listening on ")
                    .or_else(|| line.strip_prefix("ice code listening on "))
                {
                    origin = Some(address.to_owned());
                }
                if let Some((_, token)) = line
                    .strip_prefix("pairingUrl: ")
                    .and_then(|line| line.split_once("#token="))
                {
                    break format!(
                        "{}/pair#token={token}",
                        origin
                            .as_deref()
                            .ok_or_else(|| io::Error::other("Missing server address"))?
                    );
                }
            };
            let remote = Remote::pair(url).await?;
            let opened = remote.open_project(".").await?;
            assert_eq!(opened.root.canonicalize()?, root.path().canonicalize()?);
            let mut events = Box::pin(remote.clone().watch());
            let first = events
                .next()
                .await
                .ok_or_else(|| io::Error::other("Missing snapshot"))?
                .map_err(io::Error::other)?;
            let mut connections = Editor::default();
            let _watch = connections.attach(remote.clone(), Source::Managed);
            let generation = *connections
                .connections
                .entries
                .keys()
                .next()
                .ok_or_else(|| io::Error::other("Missing managed connection"))?;
            connections
                .receive(generation, Ok(Box::new(first.clone())))
                .map_err(io::Error::other)?;
            assert!(connections.connections.active.is_none());
            let _open = connections.attach(remote.clone(), Source::Manual);
            assert_eq!(connections.connections.active, Some(generation));
            assert_eq!(connections.connections.entries.len(), 1);
            let _retry = connections
                .receive(generation, Err(io::Error::other("offline").into()))
                .map_err(io::Error::other)?;
            assert!(connections.connections.remote().is_none());
            assert!(connections.connections.snapshot().is_some());
            connections
                .receive(generation, Ok(Box::new(first.clone())))
                .map_err(io::Error::other)?;
            assert!(connections.connections.remote().is_some());
            connections.remove_connection(generation);
            connections
                .receive(generation, Ok(Box::new(first.clone())))
                .map_err(io::Error::other)?;
            assert!(connections.connections.entries.is_empty());
            let isolated = remote.workspace_handle();
            let stale = isolated.clone();
            isolated.offline();
            let error = stale
                .request("server.getConfig", serde_json::json!({}))
                .await
                .expect_err("A stale workspace must not issue requests");
            assert_eq!(error.kind(), io::ErrorKind::NotConnected);
            let patch = patch(
                &first,
                Change::Custom("claude".into(), "remote-model".into(), true),
            )?;
            remote.call("server.updateSettings", patch).await?;
            let editor = Editor::default();
            let project_id = loop {
                let snapshot = events
                    .next()
                    .await
                    .ok_or_else(|| io::Error::other("Lost subscription"))?
                    .map_err(io::Error::other)?;
                if let Some(claude) = snapshot.providers.get("claude")
                    && claude
                        .custom_models
                        .iter()
                        .any(|item| item.slug() == "remote-model")
                    && claude.models.iter().any(|item| item.slug == "remote-model")
                {
                    // Custom models can arrive before the CLI check completes.
                    let state = editor.provider_state(claude);
                    if state == ProviderState::Checking {
                        continue;
                    }
                    assert_eq!(state, ProviderState::Available);
                    assert_eq!(claude.runtime.version.as_deref(), Some("2.1.321"));
                    if let Some(project) = snapshot.workspace.projects.keys().next() {
                        break project.clone();
                    }
                }
            };
            let model = ice::orchestration::ModelSelection {
                instance_id: "claude".into(),
                model: "remote-model".into(),
            };
            let target = ice::client::MessageTarget {
                project_id: project_id.clone(),
                thread_id: None,
                draft_id: Some(uuid::Uuid::new_v4().to_string()),
                workspace_strategy: None,
            };
            let options = ice::orchestration::TurnOptions {
                permissions: Some(ice::orchestration::PermissionMode::Supervised),
                ..Default::default()
            };
            let selection = ice::provider::catalog_model_config(&first.providers, &model, &options);
            use ice::client::OutgoingMessage;
            let first_message = OutgoingMessage::new("remote first turn".into(), options.clone());
            let mut expected_id = first_message.id.to_string();
            let thread_id = remote
                .send(
                    target,
                    selection.clone(),
                    first_message,
                    ice::provider::DispatchMode::StartImmediately,
                    false,
                    &[],
                )
                .await?;
            let mut thread_events = Box::pin(remote.clone().thread(thread_id.clone()));
            for (count, expected) in [
                (1, "remote first turn"),
                (2, "remote first turn / remote follow-up"),
            ] {
                loop {
                    let snapshot = thread_events
                        .next()
                        .await
                        .ok_or_else(|| io::Error::other("Remote conversation closed"))?
                        .map_err(io::Error::other)?;
                    if snapshot.runs.len() == count
                        && let Some(run) = snapshot.runs.last()
                        && !run.status.is_active()
                    {
                        assert_eq!(run.options.permissions, options.permissions);
                        assert_eq!(run.message_id, expected_id);
                        assert_eq!(run.model, model);
                        assert!(
                            run.replies.iter().any(|reply| reply.text == expected),
                            "{:?}",
                            run.error
                        );
                        break;
                    }
                }
                if count == 1 {
                    let message = OutgoingMessage::new("remote follow-up".into(), options.clone());
                    expected_id = message.id.to_string();
                    let target = ice::client::MessageTarget {
                        project_id: project_id.clone(),
                        thread_id: Some(thread_id.clone()),
                        draft_id: None,
                        workspace_strategy: None,
                    };
                    remote
                        .send(
                            target,
                            selection.clone(),
                            message,
                            ice::provider::DispatchMode::StartImmediately,
                            false,
                            &[],
                        )
                        .await?;
                }
            }
            Ok::<_, io::Error>(())
        })
        .await;
        child.kill().await?;
        outcome.map_err(io::Error::other)?
    }
}
