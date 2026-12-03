use super::*;
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};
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
    let results = call(&context, &client, &repo, "abc123", "ci_rerun", &json!({}))
        .await
        .expect("rerun");
    assert_eq!(
        results.iter().map(|r| &r["rerun"]).collect::<Vec<_>>(),
        vec![&json!(true), &json!(true), &json!(false)]
    );
    let named = call(
        &context,
        &client,
        &repo,
        "abc123",
        "ci_rerun",
        &json!({"check":"check-2"}),
    )
    .await
    .expect("named rerun");
    assert_eq!(named[0]["rerun"], true);
    let logs = call(
        &context,
        &client,
        &repo,
        "abc123",
        "ci_logs",
        &json!({"check":"external"}),
    )
    .await
    .expect("external check");
    assert_eq!(logs[0]["name"], "external");
    assert!(logs[0]["log"].is_null());
    assert!(logs[0]["detail"].is_string());
    assert_eq!(
        writes.lock().expect("write audit").as_slice(),
        ["actions/runs/9/rerun-failed-jobs", "actions/jobs/2/rerun"]
    );
    handle.stop(false).await;
    service.shutdown().await;
    Ok(())
}
