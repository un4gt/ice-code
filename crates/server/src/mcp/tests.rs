use std::path::Path;

use actix_web::{http::StatusCode, test};
use t3coder_core::orchestration::{ModelSelection, PermissionMode};

use super::*;

fn fixture(home: &Path) -> io::Result<(Arc<Orchestration>, Grant)> {
    let service = Orchestration::open(home)?;
    service.catalog.send_modify(|catalogs| {
        catalogs
            .get_mut("codex")
            .expect("default Codex provider")
            .available = true;
    });
    let options = TurnOptions {
        permissions: Some(PermissionMode::FullAccess),
        ..Default::default()
    };
    let (run, _) = service.edit(|workspace| {
        let root = home.join("project");
        std::fs::create_dir_all(&root)?;
        workspace.add_project("project".into(), root, "Fixture".into(), None)?;
        workspace.open_thread(
            "caller".into(),
            "project".into(),
            "Caller".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "fixture".into(),
            },
        )?;
        let thread = workspace.thread_mut("caller")?;
        let run = thread
            .begin_with_options("first".into(), "Fixture".into(), None, options.clone())?
            .expect("fixture run");
        thread.start_run()?;
        Ok(run)
    })?;
    let grant = service.mcp_credential("caller", run, &options)?;
    Ok((service, grant))
}

fn request(grant: &Grant, method: &str, params: Value) -> test::TestRequest {
    test::TestRequest::post()
        .uri("/mcp")
        .insert_header((header::HOST, grant.endpoint.address.to_string()))
        .insert_header((header::AUTHORIZATION, grant.authorization()))
        .set_json(json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
}

macro_rules! call {
    ($app:expr,$grant:expr,$name:literal,$arguments:expr) => {{
        let request=request($grant,"tools/call",json!({"name":$name,"arguments":$arguments})).to_request();
        let response:Value=test::call_and_read_body_json($app,request).await;
        assert_eq!(response["result"]["isError"],false,"{}: {response}",$name);
        response["result"]["structuredContent"].clone()
    }};
}

#[actix_web::test]
async fn secret_answers_stay_private_and_references_are_spent_by_schedule_save() -> io::Result<()> {
    use crate::orchestration::SecretAnswer;
    use t3coder_core::orchestration::SecretStatus;

    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;
    let mut changes = service.subscribe();
    let requested_card = async {
        call!(
            &app,
            &grant,
            "request_secret",
            json!({
                "label":"Fixture secret", "reason":"Test a signed schedule", "timeoutMs":3000,
                "clientRequestId":"fixture-ref"
            })
        )
    };
    let open_card = async {
        changes.changed().await.map_err(io::Error::other)?;
        let id =
            service.read(|workspace| workspace.threads["caller"].runs[0].secret_requests[0].id)?;
        service.answer_secret(
            "caller",
            id,
            SecretAnswer::Save([(String::new(), "fixture-signing-value".to_owned())].into()),
        )
    };
    let (saved, answer) = tokio::join!(requested_card, open_card);
    answer?;
    assert_eq!(saved["status"], "saved");
    let reference = saved["secretRef"].as_str().expect("secret reference");
    let args = |key: &str| {
        json!({"title":"Fixture webhook","prompt":"test","enabled":false,
        "clientRequestId":key,"schedule":{"type":"webhook","signature":{
            "header":"X-Hub-Signature-256","prefix":"sha256=","encoding":"hex","secretRef":reference
        } }})
    };
    let task = call!(&app, &grant, "schedule_task", args("signed-fixture"));
    assert_eq!(task["webhookSignature"], "set");
    assert_eq!(
        task["schedule"]["signature"]["header"],
        "x-hub-signature-256"
    );
    assert!(task["schedule"]["signature"].get("secretRef").is_none());
    assert_eq!(
        task,
        call!(&app, &grant, "schedule_task", args("signed-fixture"))
    );
    let rejected: Value = test::call_and_read_body_json(
        &app,
        request(
            &grant,
            "tools/call",
            json!({
                "name":"schedule_task","arguments":args("second-task")
            }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(rejected["result"]["isError"], true);

    let pasted = call!(
        &app,
        &grant,
        "request_secret",
        json!({
            "label":"Pasted fixture","reason":"File delivery","value":"pasted-value "
        })
    );
    assert_eq!(
        std::fs::read_to_string(pasted["file"].as_str().unwrap())?,
        "pasted-value "
    );

    let mut changes = service.subscribe();
    let files_card = async {
        call!(
            &app,
            &grant,
            "request_secret",
            json!({
                "label":"Multi-field fixture","reason":"Independent files","timeoutMs":3000,
                "fields":[{"name":"email","label":"Email","secret":false},{"name":"password","label":"Password"}]
            })
        )
    };
    let answer_files = async {
        changes.changed().await.map_err(io::Error::other)?;
        let id =
            service.read(|workspace| workspace.threads["caller"].runs[0].secret_requests[1].id)?;
        let values = [
            ("email".into(), "user@example.invalid".into()),
            ("password".into(), "fixture-password".into()),
        ]
        .into();
        service.answer_secret("caller", id, SecretAnswer::Save(values))
    };
    let (files, answer) = tokio::join!(files_card, answer_files);
    answer?;
    assert_eq!(
        std::fs::read_to_string(files["files"]["email"].as_str().unwrap())?,
        "user@example.invalid"
    );
    assert_eq!(
        std::fs::read_to_string(files["files"]["password"].as_str().unwrap())?,
        "fixture-password"
    );

    let timed_out = call!(
        &app,
        &grant,
        "request_secret",
        json!({
            "label":"Timeout fixture","reason":"No reply","timeoutMs":1000
        })
    );
    assert_eq!(timed_out["status"], "timed_out");
    let status =
        service.read(|workspace| workspace.threads["caller"].runs[0].secret_requests[2].status)?;
    assert_eq!(status, SecretStatus::Cancelled);

    let persisted = std::fs::read_to_string(home.path().join("workspace.json"))?;
    for sensitive in [
        reference,
        "fixture-signing-value",
        "pasted-value",
        "fixture-password",
        "user@example.invalid",
    ] {
        assert!(!persisted.contains(sensitive));
    }
    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn review_guide_batch_reports_invalid_targets_and_disabled_setting() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;
    let result = call!(
        &app,
        &grant,
        "write_pull_request_guides",
        json!({
            "pullRequests":[{"url":"https://github.com/fixture/project/pull/12"},{"url":"bogus"}]
        })
    );
    let guides = result["guides"].as_array().unwrap();
    assert_eq!(guides[0]["outcome"], "failed");
    assert!(
        guides[0]["detail"]
            .as_str()
            .unwrap()
            .contains("Review guides are off")
    );
    assert_eq!(guides[1]["outcome"], "failed");
    assert!(
        guides[1]["detail"]
            .as_str()
            .unwrap()
            .contains("GitHub web URL")
    );
    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn only_registered_tools_can_be_discovered_and_loaded() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;
    let res = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/mcp")
            .insert_header((header::HOST, grant.endpoint.address.to_string()))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let normal: Value =
        test::call_and_read_body_json(&app, request(&grant, "tools/list", json!({})).to_request())
            .await;
    let normal = normal["result"]["tools"].as_array().expect("MCP tool list");
    assert!(normal.iter().all(|tool| {
        let name = tool["name"].as_str().expect("tool name");
        !name.starts_with("t3_")
            && !name.starts_with("preview_")
            && !name.starts_with("ice_preview_")
            && !name.starts_with("device_")
            && !name.starts_with("html_")
            && !name.starts_with("ci_")
    }));
    assert!(!normal.iter().any(|tool| tool["name"] == "tool_search"));
    let response: Value = test::call_and_read_body_json(
        &app,
        request(&grant, "tools/list", json!({}))
            .insert_header((DEFERRED_HEADER, "deferred"))
            .to_request(),
    )
    .await;
    let initial = response["result"]["tools"]
        .as_array()
        .expect("initial tool list");
    assert_eq!(initial.len(), 4);
    let search = request(
        &grant,
        "tools/call",
        json!({"name":"tool_search","arguments":{"query":"ice_project_list"}}),
    )
    .insert_header((DEFERRED_HEADER, "deferred"))
    .insert_header((header::ACCEPT, "application/json, text/event-stream"))
    .to_request();
    let body = test::call_and_read_body(&app, search).await;
    let body = std::str::from_utf8(&body).map_err(io::Error::other)?;
    assert!(body.contains("notifications/tools/list_changed"));
    let response: Value = test::call_and_read_body_json(
        &app,
        request(&grant, "tools/list", json!({}))
            .insert_header((DEFERRED_HEADER, "deferred"))
            .to_request(),
    )
    .await;
    assert!(
        response["result"]["tools"]
            .as_array()
            .expect("loaded tool list")
            .iter()
            .any(|tool| tool["name"] == "ice_project_list")
    );
    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn uploaded_attachment_stays_with_queued_message_until_cancelled() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;
    let upload = call!(
        &app,
        &grant,
        "ice_attachment_prepare_upload",
        json!({
            "upload":{"type":"file","name":"fixture.txt","mimeType":"text/plain","sizeBytes":3}
        })
    );
    let uri = upload["relativeUrl"].as_str().expect("upload URL");
    let put = |bytes: &'static str| {
        test::TestRequest::post()
            .uri(uri)
            .insert_header((header::HOST, grant.endpoint.address.to_string()))
            .set_payload(bytes)
            .to_request()
    };
    assert_eq!(
        test::call_service(&app, put("ab")).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        test::call_service(&app, put("abc")).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        test::call_service(&app, put("abc")).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        test::call_service(&app, put("xyz")).await.status(),
        StatusCode::CONFLICT
    );
    let send = call!(
        &app,
        &grant,
        "ice_thread_send_attachments",
        json!({
            "attachments":[{"id":upload["attachmentId"],"type":"file","name":"fixture.txt","mimeType":"text/plain","sizeBytes":3}]
        })
    );
    assert_eq!(send["status"], "queued");
    let edited = call!(
        &app,
        &grant,
        "ice_queue",
        json!({"action":"edit","queuedRunId":send["runId"],"text":"Updated"})
    );
    assert!(edited["sequence"].is_u64());
    let read = call!(
        &app,
        &grant,
        "ice_queue",
        json!({"action":"read","queuedRunId":send["runId"]})
    );
    assert_eq!(read["text"], "Updated");
    let file = service
        .read(|workspace| workspace.threads["caller"].queued[0].run.attachments[0].clone())?;
    let path = crate::local::attachments::original(&service.attachment_root(), &file)
        .expect("staged data path");
    assert_eq!(std::fs::read(path)?, b"abc");
    let cancelled = call!(
        &app,
        &grant,
        "ice_queue",
        json!({"action":"cancel","queuedRunId":send["runId"]})
    );
    assert!(cancelled["sequence"].is_u64());
    assert!(service.read(|workspace| workspace.threads["caller"].queued.is_empty())?);
    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn local_project_theme_and_pr_changes_survive_the_workspace_commit() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;
    let root = home.path().join("other");
    let project = call!(
        &app,
        &grant,
        "ice_project_create",
        json!({"title":"Other","workspaceRoot":root,"createWorkspaceRootIfMissing":true})
    );
    let changed = call!(
        &app,
        &grant,
        "ice_project_update",
        json!({"projectId":project["id"],"title":"Updated","pinned":true})
    );
    assert_eq!(changed["title"], "Updated");
    assert!(changed["pinnedAt"].is_string());
    let deleted = call!(
        &app,
        &grant,
        "ice_project_delete",
        json!({"projectId":project["id"]})
    );
    assert!(deleted["deletedAt"].is_string());
    assert!(root.is_dir());
    let prefs = call!(
        &app,
        &grant,
        "ice_environment_preferences_update",
        json!({"newWorktreesStartFromOrigin":false})
    );
    assert_eq!(prefs["newWorktreesStartFromOrigin"], false);
    let published = call!(
        &app,
        &grant,
        "ice_theme_set",
        json!({"themeId":"fixture-theme","theme":{"name":"Fixture theme","appearance":"dark",
        "canvas":"#111111","accent":"#88aabb"}})
    );
    assert_eq!(published["published"], true);
    let theme = call!(
        &app,
        &grant,
        "ice_theme_read",
        json!({"themeId":"fixture-theme"})
    );
    assert_eq!(theme["current"], "fixture-theme");
    assert!(home.path().join("themes/fixture-theme.json").is_file());
    let pr = "https://github.com/example/fixture/pull/123";
    let links = call!(
        &app,
        &grant,
        "link_pull_requests",
        json!({"urls":[pr,"garbage"]})
    );
    assert_eq!(links["linkedCount"], 1);
    assert_eq!(links["invalidUrls"], json!(["garbage"]));
    let list = call!(&app, &grant, "list_thread_pull_requests", json!({}));
    assert_eq!(list["pullRequests"][0]["number"], 123);
    let unlink = call!(&app, &grant, "unlink_pull_request", json!({"url":pr}));
    assert_eq!(unlink["wasLinked"], true);
    service.shutdown().await;
    Ok(())
}

/// Set MCP_INSPECTOR_CLI to the official Inspector CLI JavaScript entry point.
#[actix_web::test]
#[ignore = "requires Node and the MCP Inspector CLI"]
async fn inspector_sharing_transport() -> io::Result<()> {
    let inspector = std::env::var_os("MCP_INSPECTOR_CLI")
        .ok_or_else(|| io::Error::other("Set MCP_INSPECTOR_CLI"))?;
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    let sharing = crate::sharing::Sharing::start(&crate::local::Session(service), home.path())?;
    let url = format!("http://{}/mcp", sharing.address());
    let token = grant.authorization();
    let invoke = |mode: &str, args: &[&str]| {
        let mut cmd = tokio::process::Command::new("node");
        cmd.arg(&inspector)
            .arg(&url)
            .arg("--header")
            .arg(format!("Authorization: {token}"))
            .arg(format!("T3-Tool-Exposure: {mode}"))
            .args(args)
            .env("MCP_CATALOG_PATH", home.path().join("catalog.json"))
            .kill_on_drop(true);
        async move {
            let output =
                tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output()).await??;
            if !output.status.success() {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&output.stderr).to_string(),
                ));
            }
            serde_json::from_slice::<Value>(&output.stdout).map_err(io::Error::other)
        }
    };
    let list = ["--method", "tools/list"];
    let catalog: Value = serde_json::from_str(include_str!("advertised.json"))?;
    let direct = invoke("direct", &list).await?;
    let tools = direct["tools"]
        .as_array()
        .ok_or_else(|| io::Error::other("Inspector tools/list returned no tools"))?;
    assert!(tools.len() > 30);
    for tool in tools {
        assert_eq!(*tool, catalog[tool["name"].as_str().expect("tool name")]);
    }
    let deferred = invoke("deferred", &list).await?;
    assert_eq!(deferred["tools"].as_array().map(Vec::len), Some(4));
    let search = [
        "--method",
        "tools/call",
        "--tool-name",
        "tool_search",
        "--tool-arg",
        "query=t3_project_list",
    ];
    let results = invoke("deferred", &search).await?;
    assert_eq!(
        results["structuredContent"]["tools"][0]["name"],
        "t3_project_list"
    );
    let promoted = invoke("deferred", &list).await?;
    assert!(
        promoted["tools"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|t| t["name"] == "t3_project_list"))
    );
    let proxy = invoke("deferred-proxy", &list).await?;
    assert_eq!(proxy["tools"].as_array().map(Vec::len), Some(5));
    let search = invoke("deferred-proxy", &search).await?;
    assert_eq!(
        search["structuredContent"]["tools"][0]["inputSchema"],
        catalog["t3_project_list"]["inputSchema"]
    );
    let call = invoke(
        "deferred-proxy",
        &[
            "--method",
            "tools/call",
            "--tool-name",
            "tool_call",
            "--tool-arg",
            "name=t3_project_list",
        ],
    )
    .await?;
    assert_ne!(call["isError"], true, "{call}");
    assert!(call["structuredContent"].to_string().contains("Fixture"));
    Ok(())
}
