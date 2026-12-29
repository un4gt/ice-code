use super::*;
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};
use ice_workspace::pull_request::{Repository, github::Github};
use std::{io, net::TcpListener, sync::Mutex};

#[actix_web::test]
async fn reruns_only_selected_failed_jobs_at_the_current_head() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let (service, grant) = crate::mcp::tests::fixture(home.path())?;
    let caller = grant.endpoint.callers.lock().expect("caller registry")[&grant.token]
        .caller
        .clone();
    let context = Context {
        service: &service,
        caller: &caller,
        origin: "",
    };
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let base = format!("http://{}", listener.local_addr()?);
    let writes = web::Data::new(Mutex::new(Vec::<String>::new()));
    let audit = writes.clone();
    let server = HttpServer::new(move || App::new().app_data(audit.clone()).default_service(web::to(
        |req: HttpRequest, audit: web::Data<Mutex<Vec<String>>>| async move {
            let path = req.path().strip_prefix("/repos/example/repo/").unwrap_or_default();
            if req.method() == "POST" {
                audit.lock().expect("write audit").push(path.to_owned());
                return HttpResponse::Created().finish();
            }
            let data = match path {
                "pulls/1" => json!({"head":{"sha":"abc123"}}),
                "commits/abc123/check-runs" => {
                    let checks: Vec<_> = (1..=3).map(|id| json!({
                        "name":format!("check-{id}"),"status":"completed","conclusion":"failure",
                        "details_url":format!("https://github.com/example/repo/actions/runs/9/job/{id}")
                    })).collect();
                    json!({"check_runs":checks})
                }
                "commits/abc123/status" => json!({"statuses":[{
                    "context":"external","state":"success","target_url":"https://build.example/jobs/1"
                }]}),
                "actions/jobs/1" | "actions/jobs/2" => json!({"run_id":9,"head_sha":"abc123"}),
                "actions/jobs/3" => json!({"run_id":8,"head_sha":"previous"}),
                "actions/runs/9/jobs" => json!({"total_count":2,"jobs":[
                    {"id":1,"conclusion":"failure"},{"id":2,"conclusion":"failure"}
                ]}),
                _ => return HttpResponse::NotFound().finish(),
            };
            HttpResponse::Ok().json(data)
        }
    ))).workers(1).disable_signals().listen(listener)?.run();
    let handle = server.handle();
    actix_web::rt::spawn(server);
    let client = Github::build(&base, None).map_err(io::Error::other)?;
    let repo = Repository::parse("example/repo").expect("fixture repo");
    let invoke = |name, args| github::call(&context, &client, &repo, home.path(), name, args);
    let result = invoke("ci_rerun", json!({"number":1}))
        .await
        .expect("rerun");
    let results = result["checks"]
        .as_array()
        .ok_or_else(|| io::Error::other("missing checks"))?;
    assert_eq!(
        results.iter().map(|r| &r["rerun"]).collect::<Vec<_>>(),
        vec![&json!(true), &json!(true), &json!(false)]
    );
    let named = invoke("ci_rerun", json!({"number":1,"check":"check-2"}))
        .await
        .expect("named rerun");
    assert_eq!(named["checks"][0]["rerun"], true);
    let reply = invoke("ci_logs", json!({"number":1,"check":"external"}))
        .await
        .expect("external check");
    let logs = &reply["checks"];
    assert_eq!(logs[0]["name"], "external");
    assert!(logs[0]["log"].is_null());
    assert!(logs[0]["detail"].is_string());
    let mut stale = caller.clone();
    stale.run_id = uuid::Uuid::new_v4();
    let stale_context = Context {
        caller: &stale,
        ..context
    };
    let error = github::call(
        &stale_context,
        &client,
        &repo,
        home.path(),
        "ci_rerun",
        json!({"number":1}),
    )
    .await
    .expect_err("a stale caller must not submit a rerun");
    assert_eq!(error.error_code(), "capability_denied");
    assert_eq!(
        writes.lock().expect("write audit").as_slice(),
        ["actions/runs/9/rerun-failed-jobs", "actions/jobs/2/rerun"]
    );
    handle.stop(false).await;
    service.shutdown().await;
    Ok(())
}
