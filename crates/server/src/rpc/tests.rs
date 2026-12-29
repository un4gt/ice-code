use super::*;
use crate::{launch, orchestration::Orchestration};
use actix_web::{App, test};
use ice::orchestration::{ModelSelection, Run, RunStatus};
use time::Duration;
use uuid::Uuid;

fn test_client(id: &str) -> auth::Client {
    auth::Client {
        id: id.to_owned(),
        label: "Test".to_owned(),
        scopes: auth::standard_scopes(),
        peer: "127.0.0.1".to_owned(),
        pending: false,
        expires: OffsetDateTime::now_utc().unix_timestamp() + 3600,
    }
}

#[actix_web::test]
async fn external_session_discovery_requires_explicit_provider_and_file_permissions()
-> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let state = launch::state_for(
        ([127, 0, 0, 1], 3823).into(),
        Orchestration::open(root)?,
        auth::BrowserAuth::open(root, 3823, None)?,
        root,
        root.into(),
        false,
    )?;
    for scope in [
        "orchestration:operate",
        "orchestration:read",
        "providers:manage",
        "filesystem:read",
    ] {
        let mut client = test_client("limited");
        client.scopes.retain(|s| s != scope);
        for method in [
            "agentSessions.releaseNative",
            "agentSessions.reclaimNative",
            "agentSessions.scan",
            "agentSessions.import",
            "agentSessions.prepareMigration",
            "agentSessions.preflightMigration",
            "agentSessions.migrationReady",
        ] {
            if !scope.starts_with("orchestration:")
                && !matches!(
                    method,
                    "agentSessions.scan"
                        | "agentSessions.import"
                        | "agentSessions.releaseNative"
                        | "agentSessions.reclaimNative"
                )
            {
                continue;
            }
            let request = ClientMessage::Request {
                id: RequestId::Number(1),
                tag: method.into(),
                payload: json!({"projectId":"missing","candidateId":"missing"}),
                is_notification: false,
            };
            let response = reply(
                request,
                &client,
                &state,
                &mut HashMap::new(),
                &mut HashMap::new(),
            )
            .await
            .ok_or_else(|| io::Error::other("missing rejection"))?;
            assert_eq!(
                response["exit"]["cause"][0]["defect"],
                format!("Permission required: {scope}")
            );
        }
    }
    Ok(())
}

#[actix_web::test]
async fn migration_rpc_keeps_legacy_payloads_readable_and_exposes_origin_in_shell() -> io::Result<()>
{
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let state = launch::state_for(
        ([127, 0, 0, 1], 3823).into(),
        Orchestration::open(root)?,
        auth::BrowserAuth::open(root, 3823, None)?,
        root,
        root.into(),
        false,
    )?;
    let origin = json!({"environmentId":uuid::Uuid::new_v4(),"threadId":"previous","handoffId":"migration:sample"});
    let (last, _) = state.orchestration.edit(|ws| {
        ws.add_project("p".into(), root.to_owned(), "Project".into(), None)?;
        let model = ice::orchestration::ModelSelection {
            instance_id: "codex".into(),
            model: "fixture".into(),
        };
        ws.open_thread("copy".into(), "p".into(), "Sample".into(), model)?;
        let thread = ws.thread_mut("copy")?;
        thread.begin("first".into(), "hello".into(), None)?;
        thread.runs[0].finish(ice::orchestration::RunStatus::Completed, None);
        thread.metadata.pinned_at = Some("2026-01-01T00:00:00Z".into());
        thread.metadata.imported_from = Some(serde_json::from_value(origin.clone())?);
        Ok(thread.runs[0].id)
    })?;
    let header = state
        .orchestration
        .read(|ws| projection::thread_shell(&ws.threads["copy"], &Default::default()))?;
    assert_eq!(header["importedFrom"], origin);
    let mut request = json!({"threadId":"copy","expectedLastRunId":last});
    let legacy = session_request(&state, "agentSessions.prepareMigration", request.clone()).await?;
    assert!(legacy.get("metadata").is_none());
    request["includeMetadata"] = json!(true);
    let payload = session_request(&state, "agentSessions.prepareMigration", request).await?;
    assert_eq!(
        payload["metadata"],
        json!({"pinnedAt":"2026-01-01T00:00:00Z"})
    );
    let probe = serde_json::from_value::<ice::client::SessionMigration>(payload)?.probe();
    let ready = session_request(
        &state,
        "agentSessions.migrationReady",
        json!({"probe":probe}),
    )
    .await?;
    assert_eq!(ready, json!({"ready":true}));
    state.orchestration.catalog.send_modify(|catalogs| {
        if let Some(catalog) = catalogs.get_mut("codex") {
            catalog.enabled = true;
            catalog.available = false;
            catalog.error = None;
        }
    });
    let mut incoming = probe;
    incoming.environment_id = Uuid::new_v4();
    let response = reply(
        ClientMessage::Request {
            id: RequestId::Number(2),
            tag: "agentSessions.preflightMigration".into(),
            payload: json!({"projectId":"p","probe":incoming}),
            is_notification: false,
        },
        &test_client("migration"),
        &state,
        &mut HashMap::new(),
        &mut HashMap::new(),
    )
    .await
    .ok_or_else(|| io::Error::other("missing preflight response"))?;
    let cause = &response["exit"]["cause"][0];
    assert_eq!(cause["_tag"], "Fail");
    assert_eq!(cause["error"]["retryable"], true);
    assert!(cause["error"]["message"].is_string());
    Ok(())
}

#[actix_web::test]
async fn discovered_model_accepts_the_reasoning_options_shown_by_the_picker() -> io::Result<()> {
    use ice::orchestration::ProviderModel;
    use ice::provider::{CustomModel, ModelConfig};

    let temp = tempfile::tempdir()?;
    let service = Orchestration::open(temp.path())?;
    let slug = "sample-model";
    service.catalog.send_modify(|catalogs| {
        catalogs.retain(|id, _| id == "codex");
        let catalog = catalogs.get_mut("codex").expect("built-in Codex");
        catalog.models.push(ProviderModel {
            slug: slug.into(),
            name: "Discovered".into(),
            is_default: true,
            reasoning_efforts: vec!["low".into()],
            default_reasoning_effort: Some("low".into()),
            supports_fast: true,
            fast_service_tier: None,
        });
        catalog.custom_models.push(CustomModel::Named {
            slug: slug.into(),
            name: None,
            capabilities: Some(json!({"optionDescriptors": [{
                "id": "reasoningEffort", "type": "select", "label": "Reasoning",
                "options": [{"id": "high", "label": "High", "isDefault": true}]
            }]})),
        });
        crate::provider::registry::include_custom_models(catalog);
    });

    let providers = projection::providers(&service.catalog.borrow());
    let models = providers[0]["models"].as_array().expect("model list");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["isDefault"], true);
    let descriptors = models[0]["capabilities"]["optionDescriptors"]
        .as_array()
        .expect("model options");
    assert_eq!(descriptors.len(), 2);
    assert_eq!(descriptors[1]["id"], "serviceTier");
    let descriptor = &descriptors[0];
    assert_eq!(descriptor["options"][0]["id"], "high");
    let validate = |effort: &str| -> io::Result<()> {
        let config: ModelConfig = serde_json::from_value(json!({
            "instanceId": "codex", "model": slug,
            "options": [{"id": descriptor["id"], "value": effort}]
        }))?;
        service.validate_options(&config.selection, &config.turn_options(None)?)
    };
    validate("high")?;
    assert_eq!(
        validate("low").expect_err("overridden effort").kind(),
        io::ErrorKind::InvalidInput
    );
    let catalogs = service.catalog.borrow();
    let model = &catalogs["codex"].models[0];
    assert_eq!(model.default_reasoning_effort.as_deref(), Some("high"));
    assert!(model.supports_fast);
    Ok(())
}

#[actix_web::test]
async fn markdown_download_requires_access_and_only_accepts_builtin_drivers() -> io::Result<()> {
    use ice::provider::ProviderDriver;

    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let token = Uuid::new_v4();
    let service = Orchestration::open(root)?;
    let state = web::Data::new(launch::state_for(
        ([127, 0, 0, 1], 3823).into(),
        service.clone(),
        auth::BrowserAuth::open(root, 3823, Some(token))?,
        root,
        root.into(),
        false,
    )?);
    let app = test::init_service(App::new().app_data(state).configure(launch::routes)).await;
    let uri = "/api/orchestration/threads/fixture/export.md";
    let request = || {
        test::TestRequest::get()
            .uri(uri)
            .insert_header(("x-t3-orchestration-protocol", "2"))
    };
    assert_eq!(
        test::call_service(&app, request().to_request())
            .await
            .status(),
        401
    );
    let login = test::TestRequest::post()
        .uri("/api/auth/browser-session")
        .set_json(json!({"credential":token}))
        .to_request();
    let response = test::call_service(&app, login).await;
    let cookie = response
        .response()
        .cookies()
        .next()
        .ok_or_else(|| io::Error::other("missing session cookie"))?
        .into_owned();
    let download = || request().cookie(cookie.clone()).to_request();
    assert_eq!(test::call_service(&app, download()).await.status(), 404);
    service.edit(|workspace| {
        workspace.add_project("p".into(), root.into(), "Export".into(), None)?;
        workspace.open_thread(
            "fixture".into(),
            "p".into(),
            "Conversation".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
        Ok(())
    })?;
    assert_eq!(test::call_service(&app, download()).await.status(), 409);
    let body = format!("首行\n\n{}\n最后一行", "长对话".repeat(32_768));
    service.edit(|workspace| {
        let thread = workspace.thread_mut("fixture")?;
        thread.begin("first".into(), "保存全文".into(), None)?;
        thread.runs[0].update_reply("a".into(), &body, true);
        thread.runs[0].finish(RunStatus::Completed, None);
        Ok(())
    })?;
    // Keep the instance ID fixed to catch accidental routing by name instead of driver.
    for driver in [
        ProviderDriver::Codex,
        ProviderDriver::Claude,
        ProviderDriver::OpenCode,
        ProviderDriver::Pi,
        ProviderDriver::Antigravity,
        ProviderDriver::Acp,
    ] {
        service.catalog.send_modify(|providers| {
            if let Some(provider) = providers.get_mut("codex") {
                provider.driver = driver;
            }
        });
        let response = test::call_service(&app, download()).await;
        if driver == ProviderDriver::Acp {
            assert_eq!(response.status(), 422);
            continue;
        }
        assert_eq!(response.status(), 200);
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store")
        );
        let data = test::read_body(response).await;
        assert!(std::str::from_utf8(&data).is_ok_and(|text| text.contains(&body)));
    }
    Ok(())
}

#[actix_web::test]
async fn published_html_requires_session_and_reply_reference() -> io::Result<()> {
    use crate::local::visualization;

    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let token = Uuid::new_v4();
    let service = Orchestration::open(root)?;
    let state = web::Data::new(launch::state_for(
        ([127, 0, 0, 1], 3823).into(),
        service.clone(),
        auth::BrowserAuth::open(root, 3823, Some(token))?,
        root,
        root.into(),
        false,
    )?);
    let app = test::init_service(App::new().app_data(state).configure(launch::routes)).await;
    let name = format!("ice-render-{}.html", Uuid::new_v4());
    let other = format!("ice-render-{}.html", Uuid::new_v4());
    let directory = visualization::published_directory(service.userdata(), "thread");
    std::fs::create_dir_all(&directory)?;
    std::fs::write(directory.join(&name), "<p>Published</p>")?;
    std::fs::write(directory.join(&other), "<p>Unrelated</p>")?;
    let marker = format!(
        "{}{}{}",
        visualization::PREFIX,
        json!({"path":name}),
        visualization::END
    );
    let (reply, _) = service.edit(|ws| {
        ws.add_project("project".into(), root.into(), "Project".into(), None)?;
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        };
        ws.open_thread(
            "thread".into(),
            "project".into(),
            "Test".into(),
            model.clone(),
        )?;
        let mut run = Run::new(
            model,
            Default::default(),
            "m".into(),
            "Publish".into(),
            vec![],
        );
        run.start();
        run.update_reply("render".into(), &marker, true);
        run.finish(RunStatus::Completed, None);
        let reply = run.replies[0].id;
        ws.thread_mut("thread")?.runs.push(run);
        Ok(reply)
    })?;
    let uri = |path: &str| {
        format!("/api/orchestration/threads/thread/visualizations/{reply}?path={path}")
    };
    let request = test::TestRequest::get().uri(&uri(&name)).to_request();
    assert_eq!(test::call_service(&app, request).await.status(), 401);
    let exchange = test::TestRequest::post()
        .uri("/api/auth/browser-session")
        .set_json(json!({"credential":token}))
        .to_request();
    let login = test::call_service(&app, exchange).await;
    let cookie = login
        .response()
        .cookies()
        .next()
        .ok_or_else(|| io::Error::other("missing session cookie"))?
        .into_owned();
    let request = |path: &str| {
        test::TestRequest::get()
            .uri(&uri(path))
            .cookie(cookie.clone())
            .to_request()
    };
    assert_eq!(
        test::call_service(&app, request(&other)).await.status(),
        404
    );
    let response = test::call_service(&app, request(&name)).await;
    assert_eq!(response.status(), 200);
    let html: String = test::read_body_json(response).await;
    assert!(html.contains("<p>Published</p>"));
    assert!(html.contains("Content-Security-Policy"));
    Ok(())
}

#[actix_web::test]
async fn thread_images_stay_bound_to_the_native_conversation() -> io::Result<()> {
    use crate::provider::antigravity::profile;
    use std::fs;

    let temp = tempfile::tempdir()?;
    let root = ice::workspace::open_directory(temp.path(), temp.path(), false)?;
    let project = root.join("checkout");
    fs::create_dir(&project)?;
    let service = Orchestration::open(&root)?;
    let state = web::Data::new(launch::state_for(
        ([127, 0, 0, 1], 3823).into(),
        service.clone(),
        auth::BrowserAuth::open(&root, 3823, Some(Uuid::new_v4()))?,
        &root,
        root.clone(),
        false,
    )?);
    let native = Uuid::new_v4().to_string();
    service.edit(|ws| {
        ws.add_project("p".into(), project, "Project".into(), None)?;
        for (id, instance, session) in [
            ("t", "antigravity", native.clone()),
            ("other", "antigravity", Uuid::new_v4().to_string()),
            ("different-provider", "codex", native.clone()),
        ] {
            let model = ModelSelection {
                instance_id: instance.into(),
                model: "test".into(),
            };
            ws.open_thread(id.into(), "p".into(), id.into(), model)?;
            ws.thread_mut(id)?.native_id = Some(session);
        }
        Ok(())
    })?;
    let directory = profile::active_root(service.userdata(), "antigravity", false)
        .join(profile::app_data_name(false))
        .join("brain")
        .join(&native);
    fs::create_dir_all(directory.join(".system_generated"))?;
    let image = directory.join("concept.png");
    image::RgbaImage::new(2, 3)
        .save(&image)
        .map_err(io::Error::other)?;
    let client = test_client("viewer");
    let request = |id: &str, path: &std::path::Path, kind: &str| {
        assets::create_url(
            &state,
            &client,
            json!({"resource": {
                "_tag": kind, "threadId": id, "path": path
            }}),
        )
    };
    for id in ["other", "different-provider"] {
        assert!(request(id, &image, "workspace-file").await.is_err());
    }
    assert!(request("t", &image, "workspace-download").await.is_err());
    for relative in [
        "hidden.json",
        ".hidden.png",
        ".system_generated/test.png",
        "../sibling.png",
    ] {
        let outside = directory.join(relative);
        fs::copy(&image, &outside)?;
        assert!(request("t", &outside, "media-file").await.is_err());
    }
    let grant = request("t", &image, "workspace-file").await?;
    assert_eq!(grant["imageDimensions"], json!({"width":2,"height":3}));
    let url = grant["relativeUrl"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing image grant"))?;
    let app =
        test::init_service(App::new().app_data(state.clone()).configure(launch::routes)).await;
    let get = || test::TestRequest::get().uri(url).to_request();
    assert_eq!(
        test::call_and_read_body(&app, get()).await,
        fs::read(&image)?
    );

    // Replacing the directory after the grant must not redirect it to another session.
    let moved = directory.with_file_name("other");
    fs::rename(&directory, &moved)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&moved, &directory)?;
    #[cfg(windows)]
    {
        let result = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&directory)
            .arg(&moved)
            .output()?;
        assert!(result.status.success());
    }
    assert_eq!(test::call_service(&app, get()).await.status(), 404);
    assert!(request("t", &image, "media-file").await.is_err());
    Ok(())
}

#[actix_web::test]
async fn thread_and_project_mutations_and_queries_round_trip() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let project_dir = root.join("workspace-a");
    std::fs::create_dir_all(&project_dir)?;
    let favicon = project_dir.join("favicon.png");
    image::RgbaImage::new(2, 2)
        .save(&favicon)
        .map_err(io::Error::other)?;

    let token = Uuid::new_v4();
    let service = Orchestration::open(root)?;
    let address = ([127, 0, 0, 1], 3821).into();
    let state = web::Data::new(launch::state_for(
        address,
        service.clone(),
        auth::BrowserAuth::open(root, 3821, Some(token))?,
        root,
        root.into(),
        false,
    )?);
    let client = test_client("client-1");
    let mut subs = HashMap::new();

    // Create project + update faviconPath
    let created = commands::project(
        &state,
        json!({
            "type": "project.create",
            "projectId": "p1",
            "title": "Workspace A",
            "workspaceRoot": project_dir,
        }),
    )
    .await?;
    assert_eq!(created["id"], "p1");
    let updated = commands::project(
        &state,
        json!({
            "type": "project.update",
            "projectId": "p1",
            "faviconPath": "favicon.png",
        }),
    )
    .await?;
    assert_eq!(updated["faviconPath"], "favicon.png");

    // Seed two threads (one parent with runs + diff, one delegated subagent child, one older settled thread)
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
    };
    service.edit(|ws| {
        ws.open_thread(
            "t1".into(),
            "p1".into(),
            "Alpha thread".into(),
            model.clone(),
        )?;
        let mut r1 = Run::new(
            model.clone(),
            Default::default(),
            "m1".into(),
            "Inspect authentication flow".into(),
            vec![],
        );
        r1.start();
        r1.update_reply("n1".into(), "Authentication flow looks healthy.", false);
        // RFC 3339 omits trailing fractional zeros, so lexical order reverses these hits.
        r1.requested_at = "2026-01-01T00:00:00.123Z".into();
        r1.replies[0].created_at = "2026-01-01T00:00:00.1234Z".into();
        r1.diff = Some("diff --git a/a.rs b/a.rs\n+hello\n".into());
        r1.finish(RunStatus::Completed, None);
        let thread = ws.thread_mut("t1")?;
        thread.branch = Some("main".into());
        thread.runs.push(r1);

        ws.open_thread(
            "t1-child".into(),
            "p1".into(),
            "Subtask".into(),
            model.clone(),
        )?;
        let child = ws.thread_mut("t1-child")?;
        child.metadata.parent_thread = Some("t1".into());
        child.metadata.delegated_task = Some(Uuid::new_v4());

        ws.open_thread(
            "t2".into(),
            "p1".into(),
            "Old settled thread".into(),
            model.clone(),
        )?;
        ws.thread_mut("t2")?.metadata.settled_at = Some("2025-01-01T00:00:00Z".into());
        Ok(())
    })?;

    // Before sending again, Web records a checkout changed by the preceding turn.
    let branch_update = json!({
        "type": "thread.metadata.update",
        "commandId": "sync-checkout",
        "threadId": "t1",
        "branch": "feat/batch",
        "worktreePath": null,
    });
    let updated = commands::dispatch(&state, branch_update.clone(), &client.id).await?;
    let shell = service.read(|ws| {
        assert_eq!(updated["sequence"], ws.sequence);
        projection::thread_shell(&ws.threads["t1"], &service.catalog.borrow())
    })?;
    assert_eq!(shell["branch"], "feat/batch");
    assert_eq!(shell["title"], "Alpha thread");
    assert!(shell["worktreePath"].is_null());

    let mut stale = branch_update.clone();
    stale["commandId"] = json!("stale");
    stale["expectedEmpty"] = json!(true);
    stale["branch"] = json!("main");
    assert!(
        commands::dispatch(&state, stale.clone(), &client.id)
            .await
            .is_err()
    );
    stale["expectedEmpty"] = json!(false);
    stale["expectedBranch"] = json!("main");
    assert!(commands::dispatch(&state, stale, &client.id).await.is_err());
    let mut redirected = branch_update.clone();
    redirected["commandId"] = json!("redirect");
    redirected["worktreePath"] = json!(root);
    assert!(
        commands::dispatch(&state, redirected, &client.id)
            .await
            .is_err()
    );

    let mut detached = branch_update;
    detached["commandId"] = json!("detached");
    detached["expectedBranch"] = json!("feat/batch");
    detached["branch"] = Value::Null;
    commands::dispatch(&state, detached, &client.id).await?;
    assert!(service.read(|ws| ws.threads["t1"].branch.is_none())?);

    // Thread mutations: pin + reorder + active reorder + interaction/runtime mode + settle/unsettle + snooze/unsnooze + visit + mark-unread + archive/unarchive
    commands::dispatch(
        &state,
        json!({"type": "thread.pin", "threadId": "t1", "orderKey": "a0"}),
        &client.id,
    )
    .await?;
    commands::dispatch(
        &state,
        json!({"type": "thread.pin.reorder", "threadId": "t1", "orderKey": "a1"}),
        &client.id,
    )
    .await?;
    commands::dispatch(
        &state,
        json!({"type": "thread.active.reorder", "threadId": "t1", "orderKey": "b0"}),
        &client.id,
    )
    .await?;
    commands::dispatch(
        &state,
        json!({"type": "thread.interaction-mode.set", "threadId": "t1", "interactionMode": "plan"}),
        &client.id,
    )
    .await?;
    commands::dispatch(
        &state,
        json!({"type": "thread.runtime-mode.set", "threadId": "t1", "runtimeMode": "full-access"}),
        &client.id,
    )
    .await?;
    let shell_pinned = service
        .read(|ws| projection::thread_shell(&ws.threads["t1"], &service.catalog.borrow()))?;
    assert!(shell_pinned["pinnedAt"].is_string());
    assert_eq!(shell_pinned["pinOrderKey"], "a1");
    assert_eq!(shell_pinned["activeOrderKey"], "b0");
    assert_eq!(shell_pinned["interactionMode"], "plan");
    assert_eq!(shell_pinned["runtimeMode"], "full-access");

    commands::dispatch(
        &state,
        json!({"type": "thread.unpin", "threadId": "t1"}),
        &client.id,
    )
    .await?;
    let future = (OffsetDateTime::now_utc() + Duration::hours(2))
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(io::Error::other)?;
    commands::dispatch(
        &state,
        json!({"type": "thread.snooze", "threadId": "t1", "snoozedUntil": future}),
        &client.id,
    )
    .await?;
    commands::dispatch(
        &state,
        json!({"type": "thread.unsnooze", "threadId": "t1"}),
        &client.id,
    )
    .await?;
    commands::dispatch(
        &state,
        json!({"type": "thread.settle", "threadId": "t1"}),
        &client.id,
    )
    .await?;
    let shell_settled = service
        .read(|ws| projection::thread_shell(&ws.threads["t1"], &service.catalog.borrow()))?;
    assert_eq!(shell_settled["settledOverride"], "settled");
    commands::dispatch(
        &state,
        json!({"type": "thread.unsettle", "threadId": "t1", "reason": "user"}),
        &client.id,
    )
    .await?;
    commands::dispatch(
        &state,
        json!({"type": "thread.visit", "threadId": "t1", "visitedAt": "2026-01-01T00:00:00Z"}),
        &client.id,
    )
    .await?;
    let shell_visited = service
        .read(|ws| projection::thread_shell(&ws.threads["t1"], &service.catalog.borrow()))?;
    assert_eq!(shell_visited["lastVisitedAt"], "2026-01-01T00:00:00Z");
    commands::dispatch(
        &state,
        json!({"type": "thread.mark-unread", "threadId": "t1"}),
        &client.id,
    )
    .await?;
    let shell_unread = service
        .read(|ws| projection::thread_shell(&ws.threads["t1"], &service.catalog.borrow()))?;
    assert!(shell_unread["lastVisitedAt"].is_null());

    // Archive + getArchivedShellSnapshot + unarchive
    commands::dispatch(
        &state,
        json!({"type": "thread.archive", "threadId": "t1"}),
        &client.id,
    )
    .await?;
    let archived = queries::archived_shell_snapshot(&state)?;
    assert_eq!(archived["threads"].as_array().map(Vec::len), Some(1));
    assert_eq!(archived["threads"][0]["id"], "t1");
    commands::dispatch(
        &state,
        json!({"type": "thread.unarchive", "threadId": "t1"}),
        &client.id,
    )
    .await?;

    // Queries: turn diff, full diff, turn item, thread family, older settled threads, search threads
    let turn_diff = queries::get_turn_diff(
        &state,
        json!({"threadId": "t1", "fromTurnCount": 0, "toTurnCount": 1}),
    )?;
    assert!(
        turn_diff["diff"]
            .as_str()
            .is_some_and(|d| d.contains("+hello"))
    );
    let full_diff =
        queries::get_full_thread_diff(&state, json!({"threadId": "t1", "toTurnCount": 1}))?;
    assert_eq!(full_diff["fromTurnCount"], 0);
    assert!(
        full_diff["diff"]
            .as_str()
            .is_some_and(|d| d.contains("+hello"))
    );

    let item = queries::get_turn_item(&state, json!({"threadId": "t1", "itemId": "message:m1"}))?;
    assert_eq!(item["item"]["type"], "user_message");
    assert_eq!(item["item"]["text"], "Inspect authentication flow");

    let family = queries::get_thread_family(&state, json!({"threadId": "t1-child"}))?;
    let family_ids: Vec<_> = family["threads"]
        .as_array()
        .ok_or_else(|| io::Error::other("missing family threads"))?
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    assert!(family_ids.contains(&"t1"));
    assert!(family_ids.contains(&"t1-child"));

    let older_counts = queries::get_older_settled_threads(
        &state,
        json!({"before": {"settledAt": "2026-01-01T00:00:00Z"}, "limit": 0}),
    )?;
    assert_eq!(older_counts["counts"][0]["projectId"], "p1");
    assert_eq!(older_counts["counts"][0]["count"], 1);
    let older_page = queries::get_older_settled_threads(
        &state,
        json!({"before": {"settledAt": "2026-01-01T00:00:00Z"}, "limit": 10}),
    )?;
    assert_eq!(older_page["threads"][0]["id"], "t2");

    let search = queries::search_threads(
        &state,
        json!({"query": "authentication", "olderSettledBefore": "2026-01-01T00:00:00Z"}),
    )?;
    assert_eq!(search["matches"][0]["threadId"], "t1");
    assert_eq!(search["matches"][0]["source"], "assistant");
    assert_eq!(search["matches"][0]["hits"], 2);

    // Asset minting + HTTP serve + traversal block
    let app =
        test::init_service(App::new().app_data(state.clone()).configure(launch::routes)).await;
    let minted = assets::create_url(
        &state,
        &client,
        json!({"resource": {"_tag": "project-favicon", "cwd": project_dir}}),
    )
    .await?;
    let relative_url = minted["relativeUrl"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing relativeUrl"))?;
    assert!(relative_url.starts_with("/api/assets/"));
    assert_eq!(minted["imageDimensions"]["width"], 2);
    let asset_res = test::call_service(
        &app,
        test::TestRequest::get().uri(relative_url).to_request(),
    )
    .await;
    assert_eq!(asset_res.status(), 200);
    assert_eq!(
        asset_res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    assert!(
        assets::create_url(
            &state,
            &client,
            json!({"resource": {"_tag": "workspace-file", "threadId": "t1", "path": "../escape.png"}}),
        )
        .await
        .is_err()
    );

    let download = json!({"resource": {
        "_tag": "workspace-download", "threadId": "t1", "path": "favicon.png"
    }});
    let mut restricted = client.clone();
    restricted.scopes.retain(|scope| scope != "filesystem:read");
    assert_eq!(
        assets::create_url(&state, &restricted, download.clone())
            .await
            .expect_err("missing file permission")
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    let grant = assets::create_url(&state, &client, download).await?;
    let url = grant["relativeUrl"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing download URL"))?;
    let response = test::call_service(&app, test::TestRequest::get().uri(url).to_request()).await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/octet-stream")
    );
    assert!(
        response
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("attachment;"))
    );
    for method in ["workspace.listDirectory", "workspace.previewFile"] {
        let request = ClientMessage::Request {
            id: RequestId::Number(3),
            tag: method.into(),
            payload: json!({"projectId": "p1", "threadId": "t1", "path": "favicon.png"}),
            is_notification: false,
        };
        let denied = reply(request, &restricted, &state, &mut subs, &mut HashMap::new()).await;
        assert_eq!(
            denied.as_ref().map(|r| &r["exit"]["_tag"]),
            Some(&json!("Failure"))
        );
        assert!(
            commands::workspace_files(
                &state,
                method,
                json!({"projectId":"p1", "threadId":"unknown", "path":"favicon.png"}),
                false,
            )
            .await
            .is_err()
        );
    }

    // Non-empty thread delete + project.delete (requires force when non-empty)
    assert!(
        commands::project(&state, json!({"type": "project.delete", "projectId": "p1"}))
            .await
            .is_err()
    );
    // onlyIfUnused leaves non-empty thread intact
    commands::dispatch(
        &state,
        json!({"type": "thread.delete", "threadId": "t1", "onlyIfUnused": true}),
        &client.id,
    )
    .await?;
    assert!(service.read(|ws| ws.threads.contains_key("t1"))?);
    // Non-empty delete removes t1
    commands::dispatch(
        &state,
        json!({"type": "thread.delete", "threadId": "t1"}),
        &client.id,
    )
    .await?;
    assert!(!service.read(|ws| ws.threads.contains_key("t1"))?);
    // project.delete with force removes remaining threads and project
    let deleted_project = commands::project(
        &state,
        json!({"type": "project.delete", "projectId": "p1", "force": true}),
    )
    .await?;
    assert!(deleted_project["deletedAt"].is_string());
    assert!(service.read(|ws| !ws.projects.contains_key("p1"))?);

    // Verify WS dispatch router accepts new operation names cleanly
    let mut last_threads = HashMap::new();
    let probe = reply(
        ClientMessage::Request {
            id: RequestId::Number(1),
            tag: "orchestration.getThreadFamily".into(),
            payload: json!({"threadId": "unknown"}),
            is_notification: false,
        },
        &client,
        &state,
        &mut subs,
        &mut last_threads,
    )
    .await
    .ok_or_else(|| io::Error::other("missing reply"))?;
    assert_eq!(probe["exit"]["_tag"], "Success");
    Ok(())
}

#[actix_web::test]
async fn worktree_launch_never_sends_to_the_root_and_cleans_up_failed_creations() -> io::Result<()>
{
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let project = root.join("repo");
    let repo = git2::Repository::init(&project).map_err(io::Error::other)?;
    let signature = git2::Signature::now("Test", "test@example.com").map_err(io::Error::other)?;
    let tree = repo
        .treebuilder(None)
        .and_then(|builder| builder.write())
        .and_then(|id| repo.find_tree(id))
        .map_err(io::Error::other)?;
    repo.commit(Some("HEAD"), &signature, &signature, "Initial", &tree, &[])
        .map_err(io::Error::other)?;
    let service = Orchestration::open(root)?;
    service.catalog.send_modify(|catalogs| {
        if let Some(catalog) = catalogs.get_mut("codex") {
            catalog.available = true;
        }
    });
    service.edit(|ws| ws.add_project("p".into(), project.clone(), "Project".into(), None))?;
    let state = launch::state_for(
        ([127, 0, 0, 1], 3822).into(),
        service.clone(),
        auth::BrowserAuth::open(root, 3822, None)?,
        root,
        root.into(),
        false,
    )?;
    let mut launch = json!({
        "threadId":"new", "projectId":"p", "title":"Draft",
        "modelSelection":{"instanceId":"codex","model":"test"},
        "workspaceStrategy":{"type":"worktree","baseRef":"missing","branch":"ice/launch"},
        "initialMessage":{"messageId":"m","text":"must not run"}
    });
    let mut restricted = test_client("chat");
    restricted
        .scopes
        .retain(|scope| scope != "source-control:write");
    let denied = reply(
        ClientMessage::Request {
            id: RequestId::Number(1),
            tag: "orchestration.launchThread".into(),
            payload: launch.clone(),
            is_notification: false,
        },
        &restricted,
        &state,
        &mut HashMap::new(),
        &mut HashMap::new(),
    )
    .await;
    assert!(denied.is_some_and(|error| error.to_string().contains("source-control:write")));
    assert!(
        commands::launch(&state, launch.clone(), "owner")
            .await
            .is_err()
    );
    assert!(service.read(|ws| ws.threads.is_empty())?);
    launch["workspaceStrategy"]["baseRef"] = json!("HEAD");
    launch["title"] = json!("");
    assert!(
        commands::launch(&state, launch.clone(), "owner")
            .await
            .is_err()
    );
    assert!(service.read(|ws| ws.threads.is_empty())?);
    assert!(repo.find_reference("refs/heads/ice/launch").is_err());
    assert!(repo.worktrees().map_err(io::Error::other)?.is_empty());

    launch["title"] = json!("New worktree");
    launch["initialMessage"] = Value::Null;
    let created = commands::launch(&state, launch.clone(), "owner").await?;
    assert_eq!(created["threadId"], "new");
    assert_eq!(created["projection"]["thread"]["branch"], "ice/launch");
    let path = service
        .read(|ws| ws.threads["new"].metadata.worktree_path.clone())?
        .ok_or_else(|| io::Error::other("missing checkout"))?;
    assert_ne!(path, project);
    assert!(path.join(".git").is_file());
    launch["initialMessage"] = json!({"text":"duplicate target"});
    assert!(commands::launch(&state, launch, "owner").await.is_err());
    assert!(service.read(|ws| ws.threads["new"].runs.is_empty())?);
    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn web_vcs_streams_branch_and_worktree_changes_only_for_known_projects() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let project = root.join("repo");
    let repo = git2::Repository::init(&project).map_err(io::Error::other)?;
    repo.set_head("refs/heads/main").map_err(io::Error::other)?;
    let service = Orchestration::open(root)?;
    let state = launch::state_for(
        ([127, 0, 0, 1], 3822).into(),
        service.clone(),
        auth::BrowserAuth::open(root, 3822, None)?,
        root,
        root.into(),
        false,
    )?;
    service.edit(|ws| ws.add_project("p".into(), project.clone(), "Project".into(), None))?;
    let client = test_client("web");
    let mut subscriptions = HashMap::new();
    let mut threads = HashMap::new();
    let request = |tag: &str, id| ClientMessage::Request {
        id: RequestId::Number(id),
        tag: tag.into(),
        payload: json!({"cwd":project}),
        is_notification: false,
    };
    let mut restricted = client.clone();
    restricted.scopes.retain(|scope| scope != "filesystem:read");
    let denied = reply(
        request("subscribeVcsStatus", 1),
        &restricted,
        &state,
        &mut subscriptions,
        &mut threads,
    )
    .await;
    assert_eq!(
        denied.as_ref().map(|r| &r["exit"]["_tag"]),
        Some(&json!("Failure"))
    );
    assert!(subscriptions.is_empty());
    assert!(
        vcs::query(&state, "vcs.refreshStatus", json!({"cwd":root}))
            .await
            .is_err()
    );
    let result = reply(
        request("subscribeVcsStatus", 2),
        &client,
        &state,
        &mut subscriptions,
        &mut threads,
    )
    .await;
    assert!(result.is_none());
    let timeout = std::time::Duration::from_secs(8);
    let snapshot = tokio::time::timeout(timeout, vcs::next(&mut subscriptions))
        .await
        .map_err(io::Error::other)?;
    let local = &snapshot["values"][0]["local"];
    assert_eq!(snapshot["values"][0]["_tag"], "snapshot");
    assert_eq!(local["refName"], "main");
    assert_eq!(local["hasWorkingTreeChanges"], false);
    std::fs::write(project.join("note.txt"), "one\ntwo\n")?;
    let changed = tokio::time::timeout(timeout, vcs::next(&mut subscriptions))
        .await
        .map_err(io::Error::other)?;
    let local = &changed["values"][0]["local"];
    assert_eq!(local["hasWorkingTreeChanges"], true);
    assert_eq!(local["workingTree"]["insertions"], 2);
    assert_eq!(local["workingTree"]["files"][0]["path"], "note.txt");
    let refs = vcs::query(&state, "vcs.listRefs", json!({"cwd":project})).await?;
    assert_eq!(refs["refs"][0]["name"], "main");
    assert_eq!(refs["refs"][0]["current"], true);
    let status = vcs::query(&state, "vcs.refreshStatus", json!({"cwd":project})).await?;
    assert_eq!(status["workingTree"], local["workingTree"]);
    assert_eq!(status["hasUpstream"], false);
    let mut review = json!({"cwd": project, "metadataOnly": true, "sourceKind": "branch-range"});
    let preview = vcs::query(&state, "review.getDiffPreview", review.clone()).await?;
    let source = &preview["sources"][0];
    assert_eq!(source["patchesDeferred"], true);
    assert_eq!(source["diff"], "");
    assert_eq!(source["files"][0]["path"], "note.txt");
    assert_eq!(source["files"][0]["additions"], 2);
    review["file"] =
        json!({"sourceKind": "branch-range", "path": "note.txt", "previousPath": null});
    let preview = vcs::query(&state, "review.getDiffPreview", review).await?;
    let source = &preview["sources"][0];
    assert_eq!(source["patchesDeferred"], false);
    assert!(
        source["diff"]
            .as_str()
            .is_some_and(|diff| diff.contains("+one"))
    );
    reply(
        ClientMessage::Interrupt {
            request_id: RequestId::Number(2),
        },
        &client,
        &state,
        &mut subscriptions,
        &mut threads,
    )
    .await;
    assert!(subscriptions.is_empty());
    Ok(())
}

#[actix_web::test]
async fn regressions_for_diff_assets_project_validation_and_forks() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let project_a = root.join("project-a");
    let project_b = root.join("project-b");
    let sub_repo = project_b.join("nested-repo");
    std::fs::create_dir_all(&project_a)?;
    std::fs::create_dir_all(&sub_repo)?;
    git2::Repository::init(&project_a).map_err(io::Error::other)?;
    git2::Repository::init(&sub_repo).map_err(io::Error::other)?;
    // Uncommitted change in project_a that must NEVER leak into thread history diffs.
    std::fs::write(project_a.join("live.txt"), "uncommitted workspace change\n")?;

    let token = Uuid::new_v4();
    let service = Orchestration::open(root)?;
    let address = ([127, 0, 0, 1], 3822).into();
    let state = web::Data::new(launch::state_for(
        address,
        service.clone(),
        auth::BrowserAuth::open(root, 3822, Some(token))?,
        root,
        root.into(),
        false,
    )?);
    let client = test_client("client-2");

    commands::project(
        &state,
        json!({
            "type": "project.create",
            "projectId": "pa",
            "title": "Project A",
            "workspaceRoot": project_a,
        }),
    )
    .await?;
    commands::project(
        &state,
        json!({
            "type": "project.create",
            "projectId": "pb",
            "title": "Project B",
            "workspaceRoot": project_b,
        }),
    )
    .await?;

    // #13: updating pa to pb's root must be rejected (duplicate root).
    assert!(
        commands::project(
            &state,
            json!({
                "type": "project.update",
                "projectId": "pa",
                "workspaceRoot": project_b,
            }),
        )
        .await
        .is_err()
    );
    // #13: moving pb to a fresh directory refreshes discovered_folders.
    let project_c = root.join("project-c");
    let sub_c = project_c.join("fresh-sub");
    std::fs::create_dir_all(&sub_c)?;
    git2::Repository::init(&sub_c).map_err(io::Error::other)?;
    let moved = commands::project(
        &state,
        json!({
            "type": "project.update",
            "projectId": "pb",
            "workspaceRoot": project_c,
        }),
    )
    .await?;
    let tracked = moved["trackedFolders"]
        .as_array()
        .ok_or_else(|| io::Error::other("missing trackedFolders"))?;
    assert!(tracked.iter().any(|f| f["name"] == "fresh-sub"));
    assert!(!tracked.iter().any(|f| f["name"] == "nested-repo"));

    // #14: invalid scripts must be rejected; valid scripts accepted.
    assert!(
        commands::project(
            &state,
            json!({
                "type": "project.update",
                "projectId": "pa",
                "scripts": [{"id": "s1"}],
            }),
        )
        .await
        .is_err()
    );
    commands::project(
        &state,
        json!({
            "type": "project.update",
            "projectId": "pa",
            "scripts": [{
                "id": "s1",
                "name": "Test",
                "command": "cargo test",
                "icon": "test",
                "runOnWorktreeCreate": false,
            }],
        }),
    )
    .await?;

    // #2: getFullThreadDiff with no stored run diffs must NOT read live workspace git diff.
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
    };
    service.edit(|ws| {
        ws.open_thread(
            "t-nodiff".into(),
            "pa".into(),
            "No diff".into(),
            model.clone(),
        )?;
        let mut r = Run::new(
            model.clone(),
            Default::default(),
            "m-nodiff".into(),
            "Just a question".into(),
            vec![],
        );
        r.finish(RunStatus::Completed, None);
        ws.thread_mut("t-nodiff")?.runs.push(r);

        // #15: normal fork thread (parent_thread set, not side-chat, not subagent).
        ws.open_thread(
            "t-fork".into(),
            "pa".into(),
            "Forked investigation".into(),
            model.clone(),
        )?;
        let fork = ws.thread_mut("t-fork")?;
        fork.metadata.parent_thread = Some("t-nodiff".into());
        fork.metadata.settled_at = Some("2025-01-01T00:00:00Z".into());
        let mut fr = Run::new(
            model.clone(),
            Default::default(),
            "m-fork".into(),
            "UniqueForkKeyword".into(),
            vec![],
        );
        fr.finish(RunStatus::Completed, None);
        fork.runs.push(fr);

        // #5: unused thread vs used thread with onlyIfUnused.
        ws.open_thread("t-empty".into(), "pa".into(), "Draft".into(), model.clone())?;
        Ok(())
    })?;

    let full_diff =
        queries::get_full_thread_diff(&state, json!({"threadId": "t-nodiff", "toTurnCount": 1}))?;
    assert_eq!(full_diff["diff"], "");

    // #15: fork thread must appear in searchThreads and getOlderSettledThreads.
    let search = queries::search_threads(&state, json!({"query": "UniqueForkKeyword"}))?;
    assert_eq!(search["matches"][0]["threadId"], "t-fork");
    let older = queries::get_older_settled_threads(
        &state,
        json!({"before": {"settledAt": "2026-01-01T00:00:00Z"}, "limit": 10}),
    )?;
    let older_ids: Vec<_> = older["threads"]
        .as_array()
        .ok_or_else(|| io::Error::other("missing older threads"))?
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    assert!(older_ids.contains(&"t-fork"));

    // #5: onlyIfUnused deletes empty thread atomically and leaves used thread intact.
    commands::dispatch(
        &state,
        json!({"type": "thread.delete", "threadId": "t-empty", "onlyIfUnused": true}),
        &client.id,
    )
    .await?;
    assert!(!service.read(|ws| ws.threads.contains_key("t-empty"))?);
    commands::dispatch(
        &state,
        json!({"type": "thread.delete", "threadId": "t-nodiff", "onlyIfUnused": true}),
        &client.id,
    )
    .await?;
    assert!(service.read(|ws| ws.threads.contains_key("t-nodiff"))?);

    // #3: parameterized SVG attachment must still receive CSP sandbox header.
    let app =
        test::init_service(App::new().app_data(state.clone()).configure(launch::routes)).await;
    let svg_id = Uuid::new_v4();
    let svg_bytes = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
    let svg_dir = service
        .attachment_root()
        .join(svg_id.to_string())
        .join("original");
    std::fs::create_dir_all(&svg_dir)?;
    std::fs::write(svg_dir.join("diagram.svg"), svg_bytes)?;
    service.edit(|ws| {
        let run = ws
            .thread_mut("t-nodiff")?
            .runs
            .first_mut()
            .ok_or_else(|| io::Error::other("missing run"))?;
        run.attachments.push(ice::orchestration::Attachment {
            id: svg_id,
            name: "diagram.svg".into(),
            kind: ice::orchestration::AttachmentKind::File,
            bytes: svg_bytes.len() as u64,
            mime_type: Some("image/svg+xml; charset=utf-8".into()),
        });
        Ok(())
    })?;
    let minted_svg = assets::create_url(
        &state,
        &client,
        json!({
            "resource": {
                "_tag": "attachment",
                "attachmentId": svg_id.to_string(),
                "disposition": "inline",
            }
        }),
    )
    .await?;
    let svg_url = minted_svg["relativeUrl"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing svg url"))?;
    let svg_res =
        test::call_service(&app, test::TestRequest::get().uri(svg_url).to_request()).await;
    assert_eq!(svg_res.status(), 200);
    assert_eq!(
        svg_res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/svg+xml")
    );
    assert_eq!(
        svg_res
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok()),
        Some("default-src 'none'; sandbox")
    );
    Ok(())
}

#[actix_web::test]
async fn subscriptions_coalesce_streaming_text_and_keep_directory_cursors_independent()
-> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let service = Orchestration::open(root)?;
    let state = launch::state_for(
        ([127, 0, 0, 1], 3823).into(),
        service.clone(),
        auth::BrowserAuth::open(root, 3823, None)?,
        root,
        root.into(),
        false,
    )?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "fixture".into(),
    };
    let (_, start) = service.edit(|ws| {
        ws.add_project("p".into(), root.into(), "Project".into(), None)?;
        for i in 0..27 {
            ws.open_thread(format!("t{i}"), "p".into(), "Thread".into(), model.clone())?;
        }
        let t = ws.thread_mut("t0")?;
        for i in 0..100 {
            let mut old = Run::new(
                model.clone(),
                Default::default(),
                format!("old-{i}"),
                "old prompt".into(),
                vec![],
            );
            old.start();
            old.finish(RunStatus::Completed, None);
            t.runs.push(old);
        }
        let mut run = Run::new(
            model,
            Default::default(),
            "m".into(),
            "prompt".into(),
            vec![],
        );
        run.start();
        run.record_activity(ice::orchestration::Activity {
            id: "reason".into(),
            kind: ice::orchestration::ActivityKind::Reasoning,
            status: ice::orchestration::ActivityStatus::Running,
            title: "reason".into(),
            detail: Some("begin".into()),
            read_paths: vec![],
        });
        run.update_reply("text".into(), &"🦀".repeat(200), false);
        t.runs.push(run);
        Ok(())
    })?;
    let epoch = config(&state)["workspaceEpoch"].clone();
    assert!(epoch.is_string());
    assert_eq!(config(&state)["capabilities"]["threadTextDeltaV1"], true);
    let mut cursors = HashMap::new();
    let mut subscriptions = HashMap::new();
    let client = test_client("mobile");
    for (id, tag, payload) in [
        (
            1,
            "orchestration.subscribeShell",
            json!({"acceptDeltaV1":true,"requestCompletionMarker":true}),
        ),
        (
            2,
            "orchestration.subscribeThread",
            json!({"threadId":"t0","acceptDeltaV1":true,"acceptTextDeltaV1":true,"requestCompletionMarker":true}),
        ),
        (
            3,
            "orchestration.subscribeShell",
            json!({"requestCompletionMarker":true}),
        ),
        (
            4,
            "orchestration.subscribeThread",
            json!({"threadId":"t0","requestCompletionMarker":true}),
        ),
        (
            5,
            "orchestration.subscribeShell",
            json!({"acceptDeltaV1":true,"epoch":epoch,"afterSequence":start,"requestCompletionMarker":true}),
        ),
        (
            6,
            "orchestration.subscribeShell",
            json!({"acceptDeltaV1":true,"epoch":"stale","afterSequence":start,"httpSnapshotFallback":true,"requestCompletionMarker":true}),
        ),
        (
            7,
            "orchestration.subscribeThread",
            json!({"threadId":"t0","acceptDeltaV1":true,"requestCompletionMarker":true}),
        ),
        (
            8,
            "orchestration.subscribeThread",
            json!({"threadId":"t0","acceptDeltaV1":true,"acceptTextDeltaV1":true,
                "requestCompletionMarker":true,"acceptBoundedSnapshot":true,"acceptCompactTurnItems":true}),
        ),
    ] {
        let result = reply(
            ClientMessage::Request {
                id: RequestId::Number(id),
                tag: tag.into(),
                payload,
                is_notification: false,
            },
            &client,
            &state,
            &mut subscriptions,
            &mut cursors,
        )
        .await
        .ok_or_else(|| io::Error::other("missing subscription reply"))?;
        let values = &result["values"];
        if id == 5 {
            assert_eq!(*values, json!([{"kind":"synchronized"}]));
            continue;
        }
        if id == 6 {
            assert_eq!(*values, json!([{"kind":"snapshot-required"}]));
            continue;
        }
        assert_eq!(values[0]["epoch"], epoch);
        assert_eq!(values[1]["kind"], "synchronized");
        if id == 8 {
            assert_eq!(values[0]["turnItemsOmitLocalVisible"], true);
            assert_eq!(values[0]["hasMoreHistory"], true);
            assert_eq!(values[0]["projection"]["turnItems"], json!([]));
        }
        if id == 1 {
            let threads = values[0]["snapshot"]["threads"]
                .as_array()
                .ok_or_else(|| io::Error::other("expected array"))?;
            assert_eq!(threads.len(), 27);
            let row = threads
                .iter()
                .find(|t| t["id"] == "t0")
                .ok_or_else(|| io::Error::other("missing t0"))?;
            assert_eq!(row["latestVisibleMessage"]["text"], "🦀".repeat(160));
        }
    }
    let mut advance = |id| {
        let key = RequestId::Number(id);
        cursors
            .get_mut(&key)
            .ok_or_else(|| io::Error::other("missing subscription cursor"))?
            .advance(&state, &subscriptions[&key])
    };
    let missing_update = || io::Error::other("missing subscription update");
    service.stream_test_fragments("t0").await?;
    assert!(advance(1)?.is_none());
    assert!(advance(3)?.is_none());
    assert_eq!(advance(4)?.ok_or_else(missing_update)?["kind"], "snapshot");
    let entity = advance(7)?.ok_or_else(missing_update)?;
    assert_eq!(entity["kind"], "delta");
    assert!(!entity.to_string().contains("text-appended"));
    let delta = advance(2)?.ok_or_else(missing_update)?;
    assert_eq!(advance(8)?.ok_or_else(missing_update)?, delta);
    assert_eq!(delta["kind"], "delta");
    assert_eq!(delta["threadId"], "t0");
    assert_eq!(delta["prevSequence"], start);
    assert_eq!(delta["sequence"], start + 3);
    assert_eq!(
        delta["changes"]
            .as_array()
            .ok_or_else(|| io::Error::other("expected array"))?
            .len(),
        2
    );
    let first = &delta["changes"][0];
    assert_eq!(first["type"], "message.text-appended");
    assert_eq!(first["textDelta"], "你好");
    assert_eq!(first["baseRevision"], 0);
    assert_eq!(delta["changes"][1]["type"], "turn-item.text-appended");
    assert_eq!(delta["changes"][1]["field"], "text");
    assert!(delta.to_string().len() < 1500);
    service.stream_test_fragments("t0").await?;
    let second = advance(2)?.ok_or_else(missing_update)?;
    assert_eq!(second["changes"][0]["baseRevision"], 1);
    assert_eq!(second["prevSequence"], delta["sequence"]);
    assert!(advance(1)?.is_none());
    let (_, end) = service.edit(|ws| {
        ws.thread_mut("t0")?.title = "changed".into();
        ws.thread_mut("t1")?.metadata.archived_at = Some("2026-01-01T00:00:00Z".into());
        Ok(())
    })?;
    let batch = advance(1)?.ok_or_else(missing_update)?;
    let meta = advance(2)?.ok_or_else(missing_update)?;
    assert_eq!(meta["changes"][0]["type"], "thread.metadata-updated");
    assert!(!meta.to_string().contains("old prompt"));
    assert_eq!(batch["prevSequence"], start);
    assert_eq!(batch["sequence"], end);
    assert_eq!(
        batch["changes"]
            .as_array()
            .ok_or_else(|| io::Error::other("expected array"))?
            .len(),
        2
    );
    assert!(
        batch["changes"]
            .as_array()
            .ok_or_else(|| io::Error::other("missing changes array"))?
            .iter()
            .any(|row| row["location"] == "archive")
    );
    assert_eq!(advance(3)?.ok_or_else(missing_update)?["kind"], "snapshot");
    assert!(advance(1)?.is_none());

    // Completed text can replace an earlier partial response, even with a shorter string.
    service.edit(|ws| {
        ws.thread_mut("t0")?
            .runs
            .last_mut()
            .ok_or_else(|| io::Error::other("missing test run"))?
            .update_reply("text".into(), "corrected", true);
        Ok(())
    })?;
    let correction = advance(2)?.ok_or_else(missing_update)?;
    assert_eq!(correction["kind"], "delta");
    assert!(
        correction["changes"]
            .as_array()
            .ok_or_else(|| io::Error::other("missing changes array"))?
            .iter()
            .any(|c| c["type"] == "message.updated" && c["payload"]["text"] == "corrected")
    );
    assert!(advance(1)?.is_none());
    service.stream_test_fragments("t0").await?;
    let next = advance(2)?.ok_or_else(missing_update)?;
    assert_eq!(next["changes"][0]["baseRevision"], 0);
    assert_eq!(next["changes"][0]["textDelta"], "你好");
    service.edit(|ws| {
        ws.thread_mut("t0")?
            .runs
            .last_mut()
            .ok_or_else(|| io::Error::other("missing test run"))?
            .finish(RunStatus::Completed, None);
        Ok(())
    })?;
    let completed = advance(1)?.ok_or_else(missing_update)?;
    assert_eq!(
        completed["changes"][0]["thread"]["latestVisibleMessage"]["text"],
        "corrected你好"
    );
    assert_eq!(completed["changes"][0]["thread"]["status"], "completed");
    Ok(())
}

#[actix_web::test]
async fn thread_directory_and_pages_do_not_read_unrelated_history() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let service = Orchestration::open(root.path())?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "fixture".into(),
    };
    service.edit(|ws| {
        ws.add_project("p".into(), root.path().into(), "Project".into(), None)?;
        ws.open_thread("t".into(), "p".into(), "Thread".into(), model.clone())?;
        let thread = ws.thread_mut("t")?;
        for i in 0..14 {
            let mut run = Run::new(
                model.clone(),
                Default::default(),
                format!("m{i}"),
                format!("private body {i}"),
                vec![],
            );
            run.finish(RunStatus::Completed, None);
            thread.runs.push(run);
        }
        Ok(())
    })?;
    drop(service);
    let service = Orchestration::open(root.path())?;
    let state = launch::state_for(
        ([127, 0, 0, 1], 3824).into(),
        service.clone(),
        auth::BrowserAuth::open(root.path(), 3824, None)?,
        root.path(),
        root.path().into(),
        false,
    )?;
    let mut ws = service.read(Clone::clone)?;
    let summary = ws
        .threads
        .summary("t")
        .ok_or_else(|| io::Error::other("missing thread"))?;
    assert_eq!(summary.runs.len(), 1);
    assert_eq!(ws.threads.known_timeline_items(summary), None);
    let mut other = summary.as_ref().clone();
    other.id = "unopened".into();
    ws.threads.defer(
        std::sync::Arc::new(other),
        14,
        std::sync::Arc::new(|_, _| panic!("directory listing must never load the unopened thread")),
    );
    let shell = projection::shell(&ws, &Default::default());
    assert_eq!(shell["threads"][0]["iceItemCountPartial"], true);
    assert!(shell["threads"][1]["iceItemCountPartial"] == true);
    let snap = history::snapshot(&state, &ws, "t", None)?;
    assert_eq!(
        projection::shell(&ws, &Default::default())["threads"][0]["itemCount"],
        14
    );
    assert_eq!(ws.threads.cached_history_stats(), (0, 0));
    assert_eq!(snap["projection"]["runs"][0]["ordinal"], 5);
    assert_eq!(snap["projection"]["visibleTurnItems"][0]["position"], 4);
    assert_eq!(
        snap["projection"]["runs"].as_array().map(Vec::len),
        Some(10)
    );
    let cursor = snap["historyCursor"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing cursor"))?;
    let page = history::read(&state, "t", Some(cursor), false)?;
    assert_eq!(page["items"].as_array().map(Vec::len), Some(4));
    assert_eq!(page["hasMoreHistory"], false);
    assert_eq!(
        history::item(&state, "t", "message:m3")?["item"]["text"],
        "private body 3"
    );
    service.edit(|ws| {
        ws.thread_mut("t")?.runs.truncate(2);
        Ok(())
    })?;
    assert!(history::read(&state, "t", Some(cursor), false).is_err());
    // A workspace snapshot taken before truncation must still see its original runs.
    assert_eq!(history::snapshot(&state, &ws, "t", None)?, snap);
    Ok(())
}

#[actix_web::test]
async fn bounded_thread_pages_cover_one_large_turn_and_fetch_original_output() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let service = Orchestration::open(root.path())?;
    let state = launch::state_for(
        ([127, 0, 0, 1], 3824).into(),
        service.clone(),
        auth::BrowserAuth::open(root.path(), 3824, None)?,
        root.path(),
        root.path().into(),
        false,
    )?;
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "fixture".into(),
    };
    let output = "中🦀\n".repeat(1300);
    service.edit(|ws| {
        ws.add_project("p".into(), root.path().into(), "Project".into(), None)?;
        ws.open_thread("t".into(), "p".into(), "Thread".into(), model.clone())?;
        let mut run = Run::new(
            model,
            Default::default(),
            "q".into(),
            "question".into(),
            vec![],
        );
        run.start();
        for i in 0..110 {
            run.record_activity(ice::orchestration::Activity {
                id: format!("command-{i}"),
                kind: ice::orchestration::ActivityKind::Command,
                status: ice::orchestration::ActivityStatus::Running,
                title: "command".into(),
                detail: Some(output.clone()),
                read_paths: vec![],
            });
        }
        ws.thread_mut("t")?.runs.push(run);
        Ok(())
    })?;
    let snapshot = history::read(&state, "t", None, true)?;
    assert!(history::fits(&snapshot));
    assert_eq!(snapshot["hasMoreHistory"], true);
    let first = &snapshot["projection"]["visibleTurnItems"][0];
    assert_eq!(first["item"]["iceTruncated"], true);
    assert_eq!(first["item"]["outputOmitted"], true);
    let original = queries::get_turn_item(
        &state,
        json!({"threadId":"t","itemId":first["sourceItemId"]}),
    )?;
    assert_eq!(original["item"]["output"], output);
    assert_eq!(original["item"]["ordinal"], first["item"]["ordinal"]);
    let mut all = snapshot["projection"]["visibleTurnItems"]
        .as_array()
        .ok_or_else(|| io::Error::other("expected timeline"))?
        .clone();
    let cursor = snapshot["historyCursor"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing cursor"))?;
    let mut next = Some(cursor.to_owned());
    while let Some(before) = next {
        let page = history::read(&state, "t", Some(&before), false)?;
        assert!(history::fits(&page));
        let rows = page["items"]
            .as_array()
            .ok_or_else(|| io::Error::other("missing history"))?;
        assert!(!rows.is_empty() && all.len() + rows.len() <= 111);
        all.splice(..0, rows.iter().cloned());
        next = page["nextCursor"].as_str().map(str::to_owned);
    }
    assert_eq!(all.len(), 111);
    for (ordinal, row) in all.iter().enumerate() {
        assert_eq!(row["position"], ordinal);
        assert_eq!(row["item"]["ordinal"], ordinal);
    }
    service.edit(|ws| {
        ws.thread_mut("t")?.runs.clear();
        Ok(())
    })?;
    assert!(
        history::read(&state, "t", Some(cursor), false)
            .is_err_and(|err| err.kind() == io::ErrorKind::InvalidInput)
    );
    Ok(())
}
