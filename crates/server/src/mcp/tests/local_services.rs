use super::*;

#[actix_web::test]
async fn standalone_workflow_clients_and_thread_grants_have_separate_access() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let (service, grant) = fixture(root.path())?;
    let address = grant.endpoint.address;
    let auth = crate::auth::BrowserAuth::open(root.path(), address.port(), None)?;
    let token = Uuid::new_v4();
    auth.issue(token, "Reader", &["orchestration:read".into()])?;
    let state = crate::launch::state_for(
        address.into(),
        service.clone(),
        auth,
        root.path(),
        root.path().into(),
        false,
    )?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(state))
            .configure(crate::launch::routes),
    )
    .await;
    let request = |auth: String, method: &str, params: Value| {
        test::TestRequest::post()
            .uri("/mcp")
            .insert_header((header::HOST, address.to_string()))
            .insert_header(("MCP-Protocol-Version", "2025-11-25"))
            .insert_header((header::ACCEPT, "application/json, text/event-stream"))
            .insert_header((header::AUTHORIZATION, auth))
            .set_json(json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .to_request()
    };
    let exchange = test::TestRequest::post()
        .uri("/api/auth/browser-session")
        .set_json(json!({"credential":token}))
        .to_request();
    let session = test::call_service(&app, exchange).await;
    assert_eq!(session.status(), StatusCode::OK);
    let cookie = session
        .response()
        .cookies()
        .next()
        .ok_or_else(|| io::Error::other("Missing session cookie"))?;
    let reader = format!("Bearer {}", cookie.value());
    let list = test::call_service(&app, request(reader.clone(), "tools/list", json!({}))).await;
    let status = list.status();
    let body = test::read_body(list).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let result: Value = serde_json::from_slice(&body)?;
    let tools = result["result"]["tools"]
        .as_array()
        .ok_or_else(|| io::Error::other(result.to_string()))?;
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "ice_workflow");
    let invoke = |args| json!({"name":"ice_workflow","arguments":args});
    let result: Value = test::call_and_read_body_json(
        &app,
        request(
            reader.clone(),
            "tools/call",
            invoke(json!({"action":"list"})),
        ),
    )
    .await;
    assert_eq!(result["result"]["structuredContent"]["runs"], json!([]));
    check_reference_result("ice_workflow", &result["result"]["structuredContent"]);
    let denied: Value = test::call_and_read_body_json(
        &app,
        request(reader, "tools/call", invoke(json!({"action":"hooks"}))),
    )
    .await;
    assert_eq!(denied["result"]["isError"], true, "{denied}");
    let unavailable: Value = test::call_and_read_body_json(
        &app,
        request(
            grant.authorization(),
            "tools/call",
            invoke(json!({"action":"list"})),
        ),
    )
    .await;
    assert_eq!(unavailable["error"]["code"], -32602, "{unavailable}");
    service.shutdown().await;
    Ok(())
}

#[actix_web::test]
async fn configuration_overrides_and_published_html_round_trip() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let (service, grant) = fixture(dir.path())?;
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(grant.endpoint.clone()))
            .configure(routes),
    )
    .await;
    let http = json!({"url":"https://example.invalid/mcp","headers":{"Accept":"application/json"}});
    let reply = call!(
        &app,
        &grant,
        "ice_mcp_server_update",
        json!({"name":"docs","server":http})
    );
    assert_eq!(reply["servers"]["docs"]["enabled"], true);
    let read = call!(
        &app,
        &grant,
        "ice_mcp_servers_read",
        json!({"projectId":"project"})
    );
    assert_eq!(read["servers"], json!({}));
    let _ = call!(
        &app,
        &grant,
        "ice_mcp_server_update",
        json!({"projectId":"project","name":"docs","server":{"enabled":false}})
    );
    assert!(super::super::configuration::effective(&service, "project")?.is_empty());
    let _ = call!(
        &app,
        &grant,
        "ice_mcp_server_update",
        json!({"projectId":"project","name":"docs","server":null})
    );
    let effective = super::super::configuration::effective(&service, "project")?;
    assert_eq!(
        super::super::configuration::codex_servers(&effective)["mcp_servers.docs"]["http_headers"]
            ["Accept"],
        "application/json"
    );
    assert_eq!(
        super::super::configuration::sdk_servers(&effective)["docs"]["type"],
        "http"
    );
    let mut changes = service.subscribe();
    let secret_request = async {
        call!(
            &app,
            &grant,
            "request_secret",
            json!({"label":"Fixture header","reason":"Set an MCP header","timeoutMs":3000})
        )
    };
    let answer = async {
        changes.changed().await.map_err(io::Error::other)?;
        let id = service.read(|ws| ws.threads["caller"].runs[0].secret_requests[0].id)?;
        service.answer_secret(
            "caller",
            id,
            crate::orchestration::SecretAnswer::Save(
                [(String::new(), "private-fixture".to_owned())].into(),
            ),
        )
    };
    let (secret, saved) = tokio::join!(secret_request, answer);
    saved?;
    let args = json!({"name":"docs","server":{"url":"https://example.invalid/mcp","headers":{
        "Authorization":{"prefix":"Bearer ","secretRef":secret["secretRef"]}
    }}});
    let written = call!(&app, &grant, "ice_mcp_server_update", args.clone());
    assert_eq!(
        written["servers"]["docs"]["headers"]["Authorization"],
        json!({"stored":true})
    );
    let cfg = super::super::configuration::effective(&service, "project")?;
    assert_eq!(
        cfg["docs"]["headers"]["Authorization"],
        "Bearer private-fixture"
    );
    let duplicate: Value = test::call_and_read_body_json(
        &app,
        request(
            &grant,
            "tools/call",
            json!({"name":"ice_mcp_server_update","arguments":args}),
        )
        .to_request(),
    )
    .await;
    assert_eq!(duplicate["result"]["isError"], true);
    let output = call!(
        &app,
        &grant,
        "html_render",
        json!({"html":"<h1>Persisted</h1>","title":"Output","height":180})
    );
    let reply = service.read(|ws| ws.threads["caller"].runs[0].replies[0].text.clone())?;
    let name = crate::local::visualization::references(&reply)
        .next()
        .map(|(_, p)| p)
        .ok_or_else(|| io::Error::other("Missing render marker"))?;
    assert_eq!(
        name,
        format!(
            "ice-render-{}.html",
            output["htmlRender"]["attachmentId"]
                .as_str()
                .expect("attachment")
        )
    );
    let root = crate::local::visualization::published_directory(service.userdata(), "caller");
    assert!(
        crate::local::visualization::read(&root, Path::new(&name))?.contains("<h1>Persisted</h1>")
    );
    let foreign = crate::local::visualization::published_directory(service.userdata(), "other");
    assert!(crate::local::visualization::read(&foreign, Path::new(&name)).is_err());
    let status = call!(&app, &grant, "preview_status", json!({}));
    assert_eq!(status["tabId"], Value::Null);
    let tabs = call!(&app, &grant, "ice_preview_list", json!({}));
    assert_eq!(tabs["sessions"], json!([]));
    service.shutdown().await;
    Ok(())
}
