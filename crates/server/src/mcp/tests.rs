use std::path::Path;

use actix_web::{http::StatusCode, test};
use ice::orchestration::{ModelSelection, PermissionMode};

use super::*;

pub(super) fn fixture(home: &Path) -> io::Result<(Arc<Orchestration>, Grant)> {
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

// The reference contracts are optional so ordinary Cargo tests work without the TS checkout.
fn check_reference_result(name: &str, result: &Value) {
    static SCHEMAS: std::sync::LazyLock<Option<Value>> = std::sync::LazyLock::new(|| {
        let path = std::env::var_os("ICE_MCP_RESULT_SCHEMAS")?;
        let data = std::fs::read(path).expect("read reference MCP result schemas");
        Some(serde_json::from_slice(&data).expect("parse reference MCP result schemas"))
    });
    if let Some(schemas) = SCHEMAS.as_ref() {
        let name = ice_code_mcp::reference_name(name);
        let schema = &schemas[name.as_ref()];
        let validator = jsonschema::validator_for(schema).expect("reference MCP result validator");
        if let Err(error) = validator.validate(result) {
            panic!(
                "{name} response differs at {}: {error}",
                error.instance_path
            );
        }
    }
}

macro_rules! call {
    ($app:expr,$grant:expr,$name:literal,$arguments:expr) => {{
        let request=request($grant,"tools/call",json!({"name":$name,"arguments":$arguments})).to_request();
        let response:Value=test::call_and_read_body_json($app,request).await;
        assert_eq!(response["result"]["isError"],false,"{}: {response}",$name);
        check_reference_result($name, &response["result"]["structuredContent"]);
        response["result"]["structuredContent"].clone()
    }};
}

mod local_services;

#[actix_web::test]
async fn orchestration_guidance_distinguishes_native_agents_and_tool_exposure() {
    use ice::provider::ProviderDriver::{Acp, Antigravity, Claude, Codex, OpenCode, Pi};

    for driver in [Codex, Claude, Pi, OpenCode, Antigravity, Acp] {
        let prompt = instructions(driver);
        assert!(prompt.contains("ice_thread_wait") && prompt.contains("task_status"));
        assert_eq!(prompt.contains("ice_background_wait"), driver == Claude);
        assert_eq!(prompt.contains("spawn_agent"), driver == Codex);
        assert_eq!(prompt.contains("mcp__ice-code__"), driver == Pi);
        assert_eq!(
            prompt.contains("tool_call("),
            matches!(driver, Acp | Antigravity)
        );
        assert_eq!(
            prompt.contains("for all delegation"),
            matches!(driver, Pi | OpenCode | Acp)
        );
        assert!(prompt.split("\n\n").all(|section| section.len() <= 3600));
    }
}

#[actix_web::test]
async fn thread_list_pages_keep_the_original_order_when_an_unseen_thread_moves() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;
    service.edit(|workspace| {
        let model = workspace.threads["caller"].model.clone();
        for (id, day) in [("a", 3), ("b", 2), ("c", 1)] {
            workspace.open_thread(
                id.into(),
                "project".into(),
                format!("page {id}"),
                model.clone(),
            )?;
            workspace.thread_mut(id)?.updated_at = format!("2027-01-0{day}T00:00:00Z");
        }
        Ok(())
    })?;
    let mut args = json!({"limit":2,"titleContains":"page"});
    let first = call!(&app, &grant, "ice_thread_list", args.clone());
    assert_eq!(first["threads"][0]["threadId"], "a");
    assert_eq!(first["threads"][1]["threadId"], "b");
    assert!(
        first["nextCursor"]
            .as_u64()
            .is_some_and(|value| value < (1_u64 << 53))
    );
    args["cursor"] = first["nextCursor"].clone();
    service.edit(|workspace| {
        workspace.thread_mut("c")?.updated_at = "2027-01-04T00:00:00Z".into();
        Ok(())
    })?;
    let last = call!(&app, &grant, "ice_thread_list", args.clone());
    assert_eq!(last["threads"][0]["threadId"], "c");
    assert!(last["nextCursor"].is_null());
    let retry = call!(&app, &grant, "ice_thread_list", args.clone());
    assert_eq!(retry, last);
    service.edit(|workspace| {
        workspace.thread_mut("c")?.metadata.archived_at = Some("2027-01-05T00:00:00Z".into());
        Ok(())
    })?;
    let hidden = call!(&app, &grant, "ice_thread_list", args.clone());
    assert_eq!(hidden["threads"], json!([]));
    tokio::time::pause();
    for filter in ["other", "page"] {
        if filter == "page" {
            tokio::time::advance(std::time::Duration::from_secs(301)).await;
        }
        args["titleContains"] = json!(filter);
        let invalid = request(
            &grant,
            "tools/call",
            json!({"name":"ice_thread_list","arguments":args}),
        );
        let result: Value = test::call_and_read_body_json(&app, invalid.to_request()).await;
        assert_eq!(result["result"]["isError"], true);
        assert!(result.to_string().contains("invalid_cursor"));
    }
    tokio::time::resume();
    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn secret_answers_stay_private_and_references_are_spent_by_schedule_save() -> io::Result<()> {
    use crate::orchestration::SecretAnswer;
    use ice::orchestration::SecretStatus;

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

    // The live connection can still have committed pages in the WAL.
    for file in ["workspace.sqlite3", "workspace.sqlite3-wal"] {
        let persisted = std::fs::read(home.path().join(file))?;
        for sensitive in [
            reference,
            "fixture-signing-value",
            "pasted-value",
            "fixture-password",
            "user@example.invalid",
        ] {
            assert!(memchr::memmem::find(&persisted, sensitive.as_bytes()).is_none());
        }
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
            && !name.starts_with("preview_recording_")
            && !name.starts_with("device_")
            && !name.starts_with("ci_")
    }));
    assert!(!normal.iter().any(|tool| tool["name"] == "tool_search"));
    assert!(!normal.iter().any(|tool| tool["name"] == "ice_workflow"));
    assert!(
        !normal
            .iter()
            .any(|tool| tool["name"] == "ice_background_wait")
    );
    let proxy_call = |args: Value| {
        request(
            &grant,
            "tools/call",
            json!({"name":"tool_call","arguments":args}),
        )
        .insert_header((DEFERRED_HEADER, "deferred-proxy"))
        .to_request()
    };
    let unavailable: Value = test::call_and_read_body_json(
        &app,
        proxy_call(json!({"name":"ice_background_wait","arguments":{"taskIds":["mock"]}})),
    )
    .await;
    assert_eq!(unavailable["result"]["isError"], true);
    assert!(
        unavailable["result"]["structuredContent"]["message"]
            .as_str()
            .is_some_and(|s| s.contains("Claude Code"))
    );
    let reply: Value = test::call_and_read_body_json(
        &app,
        proxy_call(json!({
            "name":"t3_thread_list","arguments":{"allProjects":null,"includeSubagents":null}
        })),
    )
    .await;
    assert_eq!(
        reply["result"]["structuredContent"]["currentThreadId"], "caller",
        "{reply}"
    );
    let invalid: Value = test::call_and_read_body_json(
        &app,
        proxy_call(json!({
            "name":"ice_thread_list","unexpected":true
        })),
    )
    .await;
    assert_eq!(invalid["result"]["isError"], true);
    let private_note: Value = test::call_and_read_body_json(&app, request(
        &grant, "tools/call", json!({"name":"comment_on_issue","arguments":{
            "url":"https://github.com/example/repo/issues/1","body":"internal note","audience":"internal"
        }})).to_request()).await;
    assert_eq!(private_note["result"]["isError"], true);
    assert!(
        private_note["result"]["structuredContent"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("internal notes"))
    );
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
    service.edit(|workspace| {
        workspace.thread_mut("caller")?.model.instance_id = "claude".into();
        Ok(())
    })?;
    let claude: Value =
        test::call_and_read_body_json(&app, request(&grant, "tools/list", json!({})).to_request())
            .await;
    assert!(
        claude["result"]["tools"]
            .as_array()
            .expect("Claude tools")
            .iter()
            .any(|tool| tool["name"] == "ice_background_wait")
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
            .arg(format!("Ice-Tool-Exposure: {mode}"))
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
    let direct = invoke("direct", &list).await?;
    let tools = direct["tools"]
        .as_array()
        .ok_or_else(|| io::Error::other("Inspector tools/list returned no tools"))?;
    assert!(tools.len() > 30);
    for tool in tools {
        let name = tool["name"].as_str().expect("tool name");
        let reference = ice_code_mcp::reference_name(name);
        let expected = ice_code_mcp::ice_definition(&DEFINITIONS[reference.as_ref()]);
        assert_eq!(*tool, expected);
    }
    let deferred = invoke("deferred", &list).await?;
    assert_eq!(deferred["tools"].as_array().map(Vec::len), Some(4));
    let search = [
        "--method",
        "tools/call",
        "--tool-name",
        "tool_search",
        "--tool-arg",
        "query=ice_project_list",
    ];
    let results = invoke("deferred", &search).await?;
    assert_eq!(
        results["structuredContent"]["tools"][0]["name"],
        "ice_project_list"
    );
    let promoted = invoke("deferred", &list).await?;
    assert!(
        promoted["tools"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|t| t["name"] == "ice_project_list"))
    );
    let proxy = invoke("deferred-proxy", &list).await?;
    assert_eq!(proxy["tools"].as_array().map(Vec::len), Some(5));
    let search = invoke("deferred-proxy", &search).await?;
    let expected_project_list = ice_code_mcp::ice_definition(&DEFINITIONS["t3_project_list"]);
    assert_eq!(
        search["structuredContent"]["tools"][0]["inputSchema"],
        expected_project_list["inputSchema"]
    );
    let call = invoke(
        "deferred-proxy",
        &[
            "--method",
            "tools/call",
            "--tool-name",
            "tool_call",
            "--tool-arg",
            "name=ice_project_list",
        ],
    )
    .await?;
    assert_ne!(call["isError"], true, "{call}");
    assert!(call["structuredContent"].to_string().contains("Fixture"));
    Ok(())
}
#[actix_web::test]
async fn local_tool_results_follow_the_reference_through_both_name_prefixes() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;
    for (name, args) in [
        ("t3_environment_read", json!({})),
        ("t3_project_list", json!({})),
        ("ice_project_read", json!({"projectId":"project"})),
        ("t3_worktree_list", json!({})),
        ("ice_worktree_status", json!({})),
        ("t3_thread_list", json!({"includeSubagents":null})),
        ("ice_thread_read", json!({"threadId":"caller"})),
        ("t3_thread_search", json!({"query":"Caller"})),
        ("t3_pending_request", json!({"action":"list"})),
        ("ice_queue", json!({"action":"list"})),
        ("t3_thread_transfer", json!({"action":"status"})),
        ("list_thread_issues", json!({})),
        ("list_scheduled_tasks", json!({})),
        (
            "t3_thread_launch",
            json!({"title":"An idle thread","scratch":null,"attachments":null}),
        ),
    ] {
        let reply: Value = test::call_and_read_body_json(
            &app,
            request(&grant, "tools/call", json!({"name":name,"arguments":args})).to_request(),
        )
        .await;
        assert_eq!(reply["result"]["isError"], false, "{name}: {reply}");
        check_reference_result(name, &reply["result"]["structuredContent"]);
    }
    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn cross_provider_targets_use_the_pi_catalog_and_respect_parent_permissions() -> io::Result<()>
{
    use ice::{orchestration::ProviderModel, provider::ProviderDriver};
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    service.catalog.send_modify(|catalogs| {
        let pi = catalogs.get_mut("pi").expect("built-in Pi");
        pi.driver = ProviderDriver::Pi;
        pi.enabled = true;
        pi.available = true;
        pi.models = vec![ProviderModel {
            slug: "deepseek/deepseek-flash".into(),
            name: "DeepSeek V4.1 Flash".into(),
            is_default: true,
            reasoning_efforts: vec!["max".into()],
            default_reasoning_effort: None,
            supports_fast: false,
            fast_service_tier: None,
        }];
    });
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;
    let caps = call!(
        &app,
        &grant,
        "orchestrator_capabilities",
        json!({"search":"Pi V4.1 flash"})
    );
    let pi = caps["providers"]
        .as_array()
        .and_then(|v| v.iter().find(|p| p["providerInstanceId"] == "pi"))
        .expect("Pi capabilities");
    assert_eq!(pi["canRunCrossProviderChildTask"], true);
    assert_eq!(
        pi["runtimeModes"],
        json!(["approval-required", "auto-accept-edits", "full-access"])
    );
    assert_eq!(
        pi["models"][0]["options"][0],
        json!({"id":"thinking","values":["max"]})
    );
    let run_id = service.read(|workspace| workspace.threads["caller"].runs[0].id)?;
    let restricted = service.mcp_credential(
        "caller",
        run_id,
        &TurnOptions {
            permissions: Some(PermissionMode::AutoAcceptEdits),
            ..Default::default()
        },
    )?;
    let caps = call!(
        &app,
        &restricted,
        "orchestrator_capabilities",
        json!({"search":"pi"})
    );
    let pi = caps["providers"]
        .as_array()
        .expect("providers")
        .iter()
        .find(|provider| provider["providerInstanceId"] == "pi")
        .expect("Pi");
    assert_eq!(pi["canRunChildTask"], true);
    let rejected: Value = test::call_and_read_body_json(&app, request(&restricted, "tools/call",
        json!({"name":"delegate_task","arguments":{"task":"Must not start","runtimeMode":"full-access","target":{"driverKind":"pi"}}})).to_request()).await;
    assert_eq!(
        rejected["result"]["structuredContent"]["code"],
        "runtime_mode_escalation_denied"
    );
    let result = call!(
        &app,
        &grant,
        "create_threads",
        json!({"threads":[{"title":"Pi idle","target":{"driverKind":"pi","options":{"thinking":"max"}}}]})
    );
    let id = result["threads"][0]["threadId"]
        .as_str()
        .expect("Pi thread ID");
    service.read(|workspace| {
        let child = &workspace.threads[id];
        assert_eq!(child.model.instance_id, "pi");
        assert_eq!(child.model.model, "deepseek/deepseek-flash");
        assert_eq!(
            child
                .metadata
                .model_options
                .as_ref()
                .and_then(|o| o.reasoning_effort.as_deref()),
            Some("max")
        );
    })?;
    let denied = |target: Value| {
        request(
            &grant,
            "tools/call",
            json!({"name":"delegate_task","arguments":{"task":"must not start","target":target}}),
        )
        .to_request()
    };
    for (target, code) in [
        (
            json!({"providerInstanceId":"pi","driverKind":"codex"}),
            "invalid_request",
        ),
        (
            json!({"providerInstanceId":"pi","model":"missing"}),
            "model_unavailable",
        ),
        (
            json!({"providerInstanceId":"pi","options":{"thinking":"invalid"}}),
            "invalid_request",
        ),
        (
            json!({"providerInstanceId":"pi","options":[{"id":"reasoningEffort","value":"max"},{"id":"thinking","value":"max"}]}),
            "invalid_request",
        ),
    ] {
        let result: Value = test::call_and_read_body_json(&app, denied(target)).await;
        assert_eq!(
            result["result"]["structuredContent"]["code"], code,
            "{result}"
        );
    }
    service.catalog.send_modify(|catalogs| {
        catalogs
            .get_mut("pi")
            .expect("Pi")
            .project_enabled
            .insert("project".into(), false);
    });
    let result: Value =
        test::call_and_read_body_json(&app, denied(json!({"providerInstanceId":"pi"}))).await;
    assert_eq!(
        result["result"]["structuredContent"]["code"],
        "provider_unavailable"
    );
    assert!(service.read(|workspace| workspace.delegated_tasks.is_empty())?);
    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn peer_environment_links_and_thread_handoff_follow_reference_contracts() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;

    let empty = call!(&app, &grant, "ice_environment_links", json!({}));
    assert_eq!(empty["environmentId"], service.environment().id.to_string());
    assert_eq!(empty["links"], json!([]));

    let pending = call!(
        &app,
        &grant,
        "ice_environment_link",
        json!({
            "hint": "workstation",
            "reason": "Run Linux build tests",
            "requestedAccess": "auto-accept-edits",
            "clientRequestId": "link-workstation-1"
        })
    );
    assert_eq!(pending["status"], "pending");
    let turn_item_id = pending["turnItemId"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing turnItemId"))?
        .to_owned();

    let replay = call!(
        &app,
        &grant,
        "ice_environment_link",
        json!({
            "hint": "workstation",
            "reason": "Run Linux build tests",
            "requestedAccess": "auto-accept-edits",
            "clientRequestId": "link-workstation-1"
        })
    );
    assert_eq!(replay["status"], "pending");
    assert_eq!(replay["turnItemId"], turn_item_id);

    let self_link: Value = test::call_and_read_body_json(
        &app,
        request(
            &grant,
            "tools/call",
            json!({
                "name": "ice_environment_link",
                "arguments": {
                    "environmentId": service.environment().id.to_string(),
                    "reason": "Self link"
                }
            }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(self_link["result"]["isError"], true);

    let peer_id = Uuid::new_v4().to_string();
    super::peer::save_link(
        service.userdata(),
        &super::peer::PeerLinkRecord {
            environment_id: peer_id.clone(),
            label: "Linux box".into(),
            urls: vec!["http://127.0.0.1:1".into()],
            access: "auto-accept-edits".into(),
            token: "test-token".into(),
            linked_at: "2026-01-01T00:00:00Z".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            last_reached_at: None,
            last_error: None,
        },
    )?;

    let already = call!(
        &app,
        &grant,
        "ice_environment_link",
        json!({
            "environmentId": peer_id,
            "reason": "Already linked"
        })
    );
    assert_eq!(already["status"], "linked");
    assert_eq!(already["label"], "Linux box");

    let listed = call!(&app, &grant, "ice_environment_links", json!({}));
    assert_eq!(listed["links"][0]["environmentId"], peer_id);
    assert_eq!(listed["links"][0]["status"], "unreachable");

    let handoff = call!(
        &app,
        &grant,
        "ice_thread_handoff",
        json!({
            "environmentId": peer_id,
            "projectId": "remote-proj",
            "continuationPrompt": "Continue running tests on Linux"
        })
    );
    assert_eq!(handoff["state"], "proposed");
    assert_eq!(handoff["label"], "Linux box");
    service.read(|workspace| {
        let saved = workspace.threads["caller"]
            .metadata
            .handoff
            .as_ref()
            .expect("saved handoff");
        assert_eq!(saved.state, "proposed");
        assert_eq!(saved.environment_id.as_deref(), Some(peer_id.as_str()));
    })?;

    let unlinked = call!(
        &app,
        &grant,
        "ice_environment_unlink",
        json!({"environmentId": peer_id})
    );
    assert_eq!(unlinked["removed"], true);
    let unlinked_again = call!(
        &app,
        &grant,
        "ice_environment_unlink",
        json!({"environmentId": peer_id})
    );
    assert_eq!(unlinked_again["removed"], false);

    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn thread_import_is_idempotent_and_preserves_history() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    service.edit(|workspace| {
        let other = home.path().join("other-project");
        std::fs::create_dir_all(&other)?;
        workspace.add_project("other".into(), other, "Other".into(), None)
    })?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;

    let payload = json!({
        "source": {
            "environmentId": "env-remote-1",
            "threadId": "thread-remote-1",
            "handoffId": "handoff-1"
        },
        "projectId": "project",
        "title": "Imported debugging thread",
        "modelSelection": {
            "instanceId": "codex",
            "model": "fixture"
        },
        "messages": [
            {
                "role": "user",
                "text": "Investigate build failure",
                "createdAt": "2026-06-01T10:00:00Z"
            },
            {
                "role": "assistant",
                "text": "Found missing dependency",
                "createdAt": "2026-06-01T10:01:00Z"
            }
        ]
    });
    let created = call!(&app, &grant, "ice_thread_import", payload.clone());
    assert_eq!(created["created"], true);
    assert_eq!(created["projectId"], "project");
    let imported_id = created["threadId"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing threadId"))?
        .to_owned();
    assert!(imported_id.starts_with("thread:import:"));

    service.read(|workspace| {
        let thread = &workspace.threads[&imported_id];
        assert_eq!(thread.metadata.inherited_runs, 1);
        assert_eq!(thread.runs.len(), 1);
        assert_eq!(thread.runs[0].prompt, "Investigate build failure");
        assert_eq!(thread.runs[0].replies[0].text, "Found missing dependency");
        assert_eq!(
            thread
                .metadata
                .imported_from
                .as_ref()
                .map(|src| src.handoff_id.as_str()),
            Some("handoff-1")
        );
    })?;

    let replay = call!(&app, &grant, "ice_thread_import", payload);
    assert_eq!(replay["created"], false);
    assert_eq!(replay["threadId"], imported_id);

    let conflict: Value = test::call_and_read_body_json(
        &app,
        request(
            &grant,
            "tools/call",
            json!({
                "name": "ice_thread_import",
                "arguments": {
                    "source": {
                        "environmentId": "env-remote-1",
                        "threadId": "thread-remote-1",
                        "handoffId": "handoff-1"
                    },
                    "projectId": "other",
                    "title": "Wrong project",
                    "modelSelection": {
                        "instanceId": "codex",
                        "model": "fixture"
                    },
                    "messages": []
                }
            }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(conflict["result"]["isError"], true);

    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn peer_link_forwarding_handoff_and_logout_work_end_to_end() -> io::Result<()> {
    use crate::local::repository;

    // Spin up Peer B as a real Actix HTTP server with launch::routes and a Git project.
    let home_b = tempfile::tempdir()?;
    let (service_b, _grant_b) = fixture(home_b.path())?;
    let repo_b = home_b.path().join("project");
    repository::checked(&repo_b, &["init", "-b", "main"])?;
    repository::checked(&repo_b, &["config", "user.email", "test@example.com"])?;
    repository::checked(&repo_b, &["config", "user.name", "Test"])?;
    std::fs::write(repo_b.join("README.md"), "base\n")?;
    repository::checked(&repo_b, &["add", "."])?;
    repository::checked(&repo_b, &["commit", "-m", "init"])?;

    // Set up Peer A cloning Peer B's repo so both share the base commit, plus uncommitted changes.
    let home_a = tempfile::tempdir()?;
    let (service_a, grant_a) = fixture(home_a.path())?;
    let repo_a = home_a.path().join("project");
    std::fs::remove_dir_all(&repo_a)?;
    repository::checked(
        home_a.path(),
        &[
            "clone",
            repo_b.to_str().expect("utf8 repo_b"),
            repo_a.to_str().expect("utf8 repo_a"),
        ],
    )?;
    std::fs::write(repo_a.join("wip.txt"), "uncommitted handoff work\n")?;

    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let addr_b = listener.local_addr()?;
    let auth_b = crate::auth::BrowserAuth::open(home_b.path(), addr_b.port(), None)?;
    let pairing_code = Uuid::new_v4();
    let scopes = crate::auth::standard_scopes();
    let issued_client = auth_b.issue(pairing_code, "Peer A", &scopes)?;
    let state_b = web::Data::new(crate::launch::state_for(
        addr_b,
        service_b.clone(),
        auth_b.clone(),
        home_b.path(),
        repo_b.clone(),
        false,
    )?);
    let server_b = actix_web::HttpServer::new(move || {
        actix_web::App::new()
            .app_data(state_b.clone())
            .configure(crate::launch::routes)
    })
    .workers(1)
    .disable_signals()
    .listen(listener)?
    .run();
    let handle_b = server_b.handle();
    let server_task = tokio::spawn(server_b);

    let app_a = test::init_service(
        App::new()
            .app_data(web::Data::from(grant_a.endpoint.clone()))
            .configure(routes),
    )
    .await;
    let env_b_id = service_b.environment().id.to_string();

    // 1. Pair Peer A -> Peer B via ice_environment_link + resolve_link_request.
    let requested = call!(
        &app_a,
        &grant_a,
        "ice_environment_link",
        json!({
            "hint": "Peer B",
            "reason": "Run work on Peer B",
            "requestedAccess": "full-access",
            "clientRequestId": "pair-b"
        })
    );
    assert_eq!(requested["status"], "pending");
    let turn_item_id = requested["turnItemId"]
        .as_str()
        .expect("turnItemId")
        .to_owned();
    let pairing_url = format!("http://{addr_b}/pair#token={pairing_code}");
    super::peer::resolve_link_request(
        &service_a,
        "caller",
        &turn_item_id,
        super::peer::LinkDecision::Link {
            address: pairing_url,
            credential: String::new(),
            access: Some("full-access".into()),
        },
    )
    .await?;

    // 2. Forward read tools over real paired MCP session (initialize + notifications/initialized + tools/call).
    let remote_projects = call!(
        &app_a,
        &grant_a,
        "ice_project_list",
        json!({"environmentId": env_b_id})
    );
    assert_eq!(remote_projects["projects"][0]["id"], "project");

    let remote_threads = call!(
        &app_a,
        &grant_a,
        "ice_thread_list",
        json!({"environmentId": env_b_id, "allProjects": true})
    );
    assert_eq!(remote_threads["threads"][0]["threadId"], "caller");

    // 3. Enforce caller permission ceiling on forwarded writes.
    let supervised_options = TurnOptions {
        permissions: Some(PermissionMode::Supervised),
        ..Default::default()
    };
    let (sup_run, _) = service_a.edit(|workspace| {
        workspace.open_thread(
            "supervised".into(),
            "project".into(),
            "Supervised".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "fixture".into(),
            },
        )?;
        let thread = workspace.thread_mut("supervised")?;
        let run = thread
            .begin_with_options(
                "sup-1".into(),
                "Hi".into(),
                None,
                supervised_options.clone(),
            )?
            .expect("supervised run");
        thread.start_run()?;
        Ok(run)
    })?;
    let grant_sup = service_a.mcp_credential("supervised", sup_run, &supervised_options)?;
    let escalated: Value = test::call_and_read_body_json(
        &app_a,
        request(
            &grant_sup,
            "tools/call",
            json!({
                "name": "ice_thread_launch",
                "arguments": {
                    "environmentId": env_b_id,
                    "projectId": "project",
                    "title": "Blocked",
                    "runtimeMode": "full-access"
                }
            }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(escalated["result"]["isError"], true, "{escalated}");
    assert_eq!(
        escalated["result"]["structuredContent"]["code"],
        "runtime_mode_escalation_denied"
    );

    // 4. Forward delegate_task via target.environmentId (not just top-level environmentId).
    let remote_delegate: Value = test::call_and_read_body_json(
        &app_a,
        request(
            &grant_sup,
            "tools/call",
            json!({
                "name": "delegate_task",
                "arguments": {
                    "task": "ping",
                    "runtimeMode": "full-access",
                    "target": { "environmentId": env_b_id, "projectId": "project" }
                }
            }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(
        remote_delegate["result"]["structuredContent"]["code"], "runtime_mode_escalation_denied",
        "delegate_task target.environmentId must enter peer forwarding, got: {remote_delegate}"
    );

    // 5. Execute thread handoff end-to-end: propose -> finish active run -> accept -> bundle + import + portable context.
    let proposed = call!(
        &app_a,
        &grant_a,
        "ice_thread_handoff",
        json!({
            "environmentId": env_b_id,
            "projectId": "project",
            "continuationPrompt": "Continue on Peer B"
        })
    );
    assert_eq!(proposed["state"], "proposed");
    // Finish active run on Peer A so handoff can move the thread cleanly.
    service_a.edit(|workspace| {
        let thread = workspace.thread_mut("caller")?;
        if let Some(run) = thread.runs.last_mut() {
            run.update_reply("r1".into(), "Work done on Peer A", true);
            run.finish(ice::orchestration::RunStatus::Completed, None);
        }
        Ok(())
    })?;
    super::peer::resolve_thread_handoff(
        &service_a,
        "caller",
        super::peer::HandoffDecision::Accept {
            environment_id: None,
            project_id: None,
        },
    )
    .await?;

    let (departed_state, imported_id) = service_a.read(|ws| {
        let h = ws.threads["caller"]
            .metadata
            .handoff
            .as_ref()
            .expect("handoff state");
        (h.state.clone(), h.destination_thread_id.clone())
    })?;
    assert_eq!(departed_state, "departed");
    let imported_id = imported_id.expect("destination thread id");

    // Verify Peer B imported history, restored uncommitted wip.txt in worktree, and added resolved_portable context.
    let (worktree_path, has_portable) = service_b.read(|ws| {
        let t = ws
            .threads
            .get(&imported_id)
            .expect("imported thread on Peer B");
        let portable = ws.context_transfers.iter().any(|ct| {
            ct.target_thread == imported_id
                && ct.status == "resolved_portable"
                && ct
                    .context
                    .as_deref()
                    .is_some_and(|c| c.contains("Work done on Peer A"))
        });
        (t.metadata.worktree_path.clone(), portable)
    })?;
    let worktree_path = worktree_path.expect("bundle worktree on Peer B");
    assert_eq!(
        std::fs::read_to_string(worktree_path.join("wip.txt"))?.trim(),
        "uncommitted handoff work"
    );
    assert!(
        has_portable,
        "expected resolved_portable context transfer on Peer B"
    );

    // 6. Unlink must verify Peer B identity, call /api/auth/logout, and revoke Peer B's credential.
    assert!(auth_b.active(&issued_client.id));
    // Re-open an active run on Peer A for calling ice_environment_unlink.
    let (unlink_run, _) = service_a.edit(|workspace| {
        let thread = workspace.thread_mut("caller")?;
        let run = thread
            .begin_with_options(
                "unlink-run".into(),
                "Unlink".into(),
                None,
                TurnOptions {
                    permissions: Some(PermissionMode::FullAccess),
                    ..Default::default()
                },
            )?
            .expect("unlink run");
        thread.start_run()?;
        Ok(run)
    })?;
    let grant_unlink = service_a.mcp_credential(
        "caller",
        unlink_run,
        &TurnOptions {
            permissions: Some(PermissionMode::FullAccess),
            ..Default::default()
        },
    )?;
    let unlinked = call!(
        &app_a,
        &grant_unlink,
        "ice_environment_unlink",
        json!({"environmentId": env_b_id})
    );
    assert_eq!(unlinked["removed"], true);
    assert_eq!(unlinked["endedThere"], true);
    assert!(
        !auth_b.active(&issued_client.id),
        "Peer B credential must be revoked by /api/auth/logout"
    );

    handle_b.stop(true).await;
    let _ = server_task.await;
    service_a.shutdown().await;
    service_b.shutdown().await;
    Ok(())
}

#[actix_web::test]
#[ignore = "Runs a real Pi DeepSeek V4.1 Flash inference through the local MCP endpoint"]
async fn real_delegate_pi_flash_max_returns_child_output() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (service, grant) = fixture(home.path())?;
    service.set_provider_enabled("pi", true).await?;
    let client = ice::http::Client::new(ice::http::Options::default())?;
    let invoke = |name: &'static str, arguments: Value| {
        let req = client
            .request(ice::http::Method::POST, grant.url())
            .header("Authorization", grant.authorization())
            .json(&json!({"id":1,"jsonrpc":"2.0","method":"tools/call","params":{"name":name,"arguments":arguments}}));
        async move {
            let mut response = req.send().await?.error_for_status()?;
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                body.extend_from_slice(&chunk);
            }
            let reply: Value = serde_json::from_slice(&body).map_err(io::Error::other)?;
            assert_eq!(reply["result"]["isError"], false, "{reply}");
            let result = reply["result"]["structuredContent"].clone();
            check_reference_result(name, &result);
            Ok::<_, io::Error>(result)
        }
    };
    let result = invoke("delegate_task", json!({
            "task":"Calculate 137 times 29. Reply with just the integer. Do not use tools.",
            "target":{"providerInstanceId":"pi","model":"deepseek/deepseek-flash","options":{"reasoningEffort":"max"}},
            "mode":"wait","timeoutMs":45000
    })).await?;
    let task = result["taskId"].clone();
    if result["waitTimedOut"] == true {
        invoke(
            "ice_thread_wait",
            json!({"threadId":result["childThreadId"],"timeoutMs":45000}),
        )
        .await?;
    }
    let status = invoke("task_status", json!({"taskId":task})).await?;
    service.shutdown().await;
    assert_eq!(status["status"], "completed", "{status}");
    assert_eq!(status["providerInstanceId"], "pi");
    assert_eq!(status["model"], "deepseek/deepseek-flash");
    assert_eq!(status["options"], json!([{"id":"thinking","value":"max"}]));
    assert!(
        status["summary"]
            .as_str()
            .is_some_and(|s| s.contains("3973")),
        "{status}"
    );
    Ok(())
}
