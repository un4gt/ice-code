use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    thread,
};

use serde_json::{Value, json};

use super::*;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const BASE_SHA: &str = "abcdef0123456789abcdef0123456789abcdef01";

fn checkout() -> Result<Checkout, &'static str> {
    Ok(Checkout {
        local_ref: "refs/heads/topic".into(),
        local_sha: SHA.into(),
        published_sha: SHA.into(),
        base: Repository::parse("upstream/project").ok_or("fixture repository name")?,
        head: Repository::parse("fork/project").ok_or("fixture repository name")?,
        published_ref: "published/sub#topic".into(),
    })
}

fn pull(head_repo: &str, sha: &str) -> Value {
    json!({
        "number": 42, "title": "Fixture pull request", "state": "open",
        "draft": true, "body": "Discuss the change.", "user": {"login": "fixture"},
        "updated_at": "2026-01-01T00:00:00Z", "changed_files": 2,
        "head": {"ref": "published/sub#topic", "sha": sha, "repo": {"full_name": head_repo}},
        "base": {"ref": "main", "sha": BASE_SHA, "repo": {"full_name": "Upstream/Project"}}
    })
}

struct Reply {
    path: String,
    status: u16,
    headers: &'static str,
    body: Value,
}

impl Reply {
    fn new(path: impl Into<String>, body: Value) -> Self {
        Self {
            path: path.into(),
            status: 200,
            headers: "",
            body,
        }
    }
}

type FixtureServer = thread::JoinHandle<std::io::Result<()>>;

fn fixture(
    replies: Vec<Reply>,
    token: Option<&'static str>,
) -> Result<(Github, FixtureServer), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let base = format!("http://{}", listener.local_addr()?);
    let server = thread::spawn(move || {
        for reply in replies {
            let (stream, _) = listener.accept()?;
            serve(stream, reply, token)?;
        }
        Ok(())
    });
    Ok((Github::build(&base, token.map(str::to_owned))?, server))
}

fn serve(mut stream: TcpStream, reply: Reply, token: Option<&str>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(&mut stream);
    let mut main = String::new();
    reader.read_line(&mut main)?;
    assert_eq!(main.trim_end(), format!("GET {} HTTP/1.1", reply.path));
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line)?, 0);
        if line == "\r\n" {
            break;
        }
        headers.push_str(&line);
    }
    assert!(
        headers
            .to_ascii_lowercase()
            .contains("x-github-api-version: 2022-11-28")
    );
    let authorization = headers
        .lines()
        .find_map(|header| header.strip_prefix("authorization: Bearer "));
    assert_eq!(authorization, token);
    let body = reply.body.to_string();
    write!(
        stream,
        "HTTP/1.1 {} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{body}",
        reply.status,
        body.len(),
        reply.headers,
    )?;
    Ok(())
}

#[tokio::test]
async fn filters_fork_candidates_and_rebuilds_bounded_page_routes()
-> Result<(), Box<dyn std::error::Error>> {
    let route = |page| {
        format!(
            "/repos/upstream/project/pulls?state=open&head=fork%3Apublished%2Fsub%23topic&page={page}&per_page=20"
        )
    };
    let mut first = Reply::new(
        route(1),
        json!([pull("fork/other", SHA), pull("Fork/Project", SHA)]),
    );
    // The presence of a next page cannot redirect a credential-bearing request.
    first.headers = "Link: <http://invalid.example/pulls?page=2>; rel=\"next\"\r\n";
    let mut last = Reply::new(route(5), json!([]));
    last.headers = "Link: <https://api.github.com/pulls?page=6>; rel=\"next\"\r\n";
    let second = Reply::new(route(2), json!([]));
    let (github, server) = fixture(vec![first, second, last], Some("synthetic-fixture-token"))?;
    let checkout = checkout()?;

    let page = github.candidates(&checkout, 1).await?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].number, 42);
    assert_eq!(page.end, PageEnd::More(2));
    assert_eq!(
        github.candidates(&checkout, 2).await?.end,
        PageEnd::Complete
    );
    assert_eq!(github.candidates(&checkout, 5).await?.end, PageEnd::Limited);
    assert!(matches!(
        github.candidates(&checkout, 6).await,
        Err(Error::Limit)
    ));
    server
        .join()
        .map_err(|_| "fixture HTTP server panicked")??;
    Ok(())
}

#[tokio::test]
async fn keeps_comment_checks_status_and_file_failures_independent()
-> Result<(), Box<dyn std::error::Error>> {
    let files_route = "/repos/upstream/project/pulls/42/files?page=1&per_page=20";
    let summary_route = "/repos/upstream/project/pulls/42";
    let comments_route = "/repos/upstream/project/issues/42/comments?page=1&per_page=20";
    let commits_route = format!("/repos/upstream/project/commits/{SHA}");
    let mut checks = Reply::new(
        format!("{commits_route}/check-runs?page=1&per_page=20"),
        json!({}),
    );
    checks.status = 403;
    let statuses = Reply::new(
        format!("{commits_route}/status?page=1&per_page=20"),
        json!({
            "sha": SHA, "total_count": 1,
            "statuses": [{"context": "fixture", "state": "pending", "description": "Running"}]
        }),
    );
    let files = Reply::new(
        files_route,
        json!([
            {"filename": "renamed.rs", "previous_filename": "old.rs", "status": "renamed", "additions": 1, "deletions": 1, "patch": "@@ -1 +1 @@\n-old\n+new"},
            {"filename": "image.png", "status": "added", "additions": 0, "deletions": 0},
        ]),
    );
    let comments = Reply::new(
        comments_route,
        json!([
            {"user": {"login": "reviewer"}, "created_at": "2026-01-01T10:00:00Z", "body": "Fixture comment"}
        ]),
    );
    let (github, server) = fixture(
        vec![
            Reply::new(summary_route, pull("fork/project", SHA)),
            checks,
            statuses,
            comments,
            files,
            Reply::new(summary_route, pull("fork/project", SHA)),
        ],
        None,
    )?;
    let checkout = checkout()?;
    let summary = github.summary(&checkout, 42).await?;
    assert!(summary.draft);
    assert_eq!(
        summary.url(&checkout),
        "https://github.com/upstream/project/pull/42"
    );
    assert!(matches!(
        github.checks(&checkout, &summary, 1).await,
        Err(Error::Permission(403))
    ));
    assert_eq!(
        github.statuses(&checkout, &summary, 1).await?.items[0].state,
        "pending"
    );
    assert_eq!(
        github.comments(&checkout, 42, 1).await?.items[0].body,
        "Fixture comment"
    );
    let files = github.files(&checkout, &summary, 1).await?;
    assert_eq!(files.end, PageEnd::Complete);
    assert!(files.items[0].0.has_patch);
    assert_eq!(files.items[0].0.previous_path.as_deref(), Some("old.rs"));
    assert!(!files.items[1].0.has_patch);
    server
        .join()
        .map_err(|_| "fixture HTTP server panicked")??;
    Ok(())
}

#[tokio::test]
async fn rejects_mismatched_head_sha_and_reports_rate_limit()
-> Result<(), Box<dyn std::error::Error>> {
    let commits_route = format!("/repos/upstream/project/commits/{SHA}");
    let mut limited = Reply::new(
        format!("{commits_route}/status?page=1&per_page=20"),
        json!({}),
    );
    limited.status = 429;
    limited.headers = "Retry-After: 60\r\n";
    let (github, server) = fixture(
        vec![
            Reply::new(
                "/repos/upstream/project/pulls/42",
                pull("fork/project", SHA),
            ),
            Reply::new(
                format!("{commits_route}/check-runs?page=1&per_page=20"),
                json!({
                    "total_count": 1, "check_runs": [{"name": "Build", "head_sha": BASE_SHA, "status": "completed", "conclusion": "success"}]
                }),
            ),
            limited,
        ],
        None,
    )?;
    let checkout = checkout()?;
    let summary = github.summary(&checkout, 42).await?;
    assert!(matches!(
        github.checks(&checkout, &summary, 1).await,
        Err(Error::InvalidResponse)
    ));
    assert!(matches!(
        github.statuses(&checkout, &summary, 1).await,
        Err(Error::RateLimited {
            retry_after: Some(60),
            ..
        })
    ));
    server
        .join()
        .map_err(|_| "fixture HTTP server panicked")??;
    Ok(())
}
