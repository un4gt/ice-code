use std::{
    collections::{HashMap, VecDeque},
    fs::{File, TryLockError},
    io::{self, Read},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use actix_web::{App, HttpRequest, HttpResponse, HttpServer, dev::ServerHandle, web};
use futures_util::stream;
use ice::orchestration::{ActivityStatus, ModelSpeed, TokenUsage, TurnOptions};
use serde_json::Value;
use tokio::{process::Command, sync::mpsc};

use ice_provider::TurnStatus;

use super::*;

const TEST_TIMEOUT: Duration = Duration::from_secs(5);
const FIXTURE_CHILD: &str = "tests::fixture_child";

struct Fixture {
    _temp: tempfile::TempDir,
    cwd: PathBuf,
    other: PathBuf,
    instance: Arc<Instance>,
    state: web::Data<Mutex<ServerState>>,
    server: ServerHandle,
}

#[derive(Default)]
struct ServerState {
    feeds: Vec<mpsc::UnboundedSender<web::Bytes>>,
    sessions: HashMap<String, Session>,
    calls: Vec<Call>,
    admission_failures: VecDeque<bool>,
    catalog_reads: usize,
}

struct Call {
    method: String,
    path: String,
    query: HashMap<String, String>,
    body: Value,
}

struct Session {
    location: Value,
    model: Value,
    running: bool,
    inbox: Vec<Value>,
    history: Vec<Value>,
    permissions: Vec<Value>,
    forms: Vec<Value>,
}

impl Fixture {
    async fn start() -> io::Result<Self> {
        let temp = tempfile::tempdir()?;
        let cwd = temp.path().join("项目 checkout");
        let other = temp.path().join("第二 worktree");
        std::fs::create_dir(&cwd)?;
        std::fs::create_dir(&other)?;

        let state = web::Data::new(Mutex::new(ServerState::default()));
        let app_state = state.clone();
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}", listener.local_addr()?);
        let server = HttpServer::new(move || {
            App::new()
                .app_data(app_state.clone())
                .default_service(web::to(route))
        })
        .workers(1)
        .disable_signals()
        .listen(listener)?
        .run();
        let handle = server.handle();
        actix_web::rt::spawn(server);

        let mut command = Command::new(std::env::current_exe()?);
        #[cfg(windows)]
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        command
            .args(["--exact", FIXTURE_CHILD, "--ignored"])
            .env("ICE_TEST_OPENCODE_FIXTURE_CHILD", "1");
        let (process, _) = process::Process::spawn(&mut command, None)?;
        // Serve the API outside the launcher, just as a separate app server can.
        let (send_ready, ready) = tokio::sync::oneshot::channel();
        send_ready
            .send(Ok(json!({"url":url}).to_string()))
            .map_err(|_| io::Error::other("Fixture readiness channel closed"))?;
        let instance = Instance::connect(process, ready, "fixture".into()).await?;
        assert_eq!(instance.version(), "2.6.6");
        Ok(Self {
            _temp: temp,
            cwd,
            other,
            instance,
            state,
            server: handle,
        })
    }

    fn state(&self) -> MutexGuard<'_, ServerState> {
        self.state.lock().expect("OpenCode fixture state")
    }

    async fn connect(&self, cwd: &Path) -> io::Result<(OpenCode, String)> {
        let mut provider = self.instance.attach(cwd).await?;
        let id = provider
            .open_thread(ThreadRequest::New { cwd, model: None })
            .await?;
        Ok((provider, id))
    }

    fn emit(&self, kind: &str, data: Value) {
        self.state().send(frame(kind, data));
    }

    fn begin(&self, turn: &Turn) {
        let mut state = self.state();
        let session = state
            .sessions
            .get_mut(&turn.thread_id)
            .expect("OpenCode fixture session");
        assert!(session.running);
        assert!(session.inbox.iter().any(|item| item["id"] == turn.turn_id));
        session.inbox.retain(|input| input["id"] != turn.turn_id);
        session
            .history
            .push(json!({"type":"user","id":turn.turn_id}));
        state.send(frame(
            "session.execution.started",
            json!({"sessionID": turn.thread_id}),
        ));
        state.send(frame(
            "session.inbox.delivered",
            json!({"sessionID": turn.thread_id, "inboxID": turn.turn_id}),
        ));
    }

    fn complete(&self, turn: &Turn, outcome: &str, live: bool) {
        let mut state = self.state();
        let session = state
            .sessions
            .get_mut(&turn.thread_id)
            .expect("OpenCode fixture session");
        session.running = false;
        session
            .history
            .push(json!({"type":"idle","id":"msg_idle","outcome":outcome}));
        if live {
            state.send(frame(
                &format!("session.execution.{outcome}"),
                json!({"sessionID":turn.thread_id}),
            ));
        }
    }

    async fn shutdown(self) -> io::Result<()> {
        self.instance.shutdown().await?;
        assert!(!self.instance.is_running());
        self.server.stop(false).await;
        Ok(())
    }
}

impl ServerState {
    fn send(&mut self, bytes: web::Bytes) {
        self.feeds.retain(|feed| feed.send(bytes.clone()).is_ok());
    }
}

#[test]
#[ignore = "stdio test subprocess"]
fn fixture_child() -> io::Result<()> {
    if std::env::var_os("ICE_TEST_OPENCODE_FIXTURE_CHILD").as_deref() == Some("1".as_ref()) {
        let mut input = Vec::new();
        io::stdin().read_to_end(&mut input)?;
        assert!(input.is_empty());
    }
    if let Some(path) = std::env::var_os("ICE_TEST_OPENCODE_TREE_LOCK") {
        if std::env::var_os("ICE_TEST_OPENCODE_TREE_LEAF").is_some() {
            let file = File::create_new(&path)?;
            file.lock()?;
            std::fs::write(PathBuf::from(path).with_extension("ready"), [])?;
            loop {
                std::thread::park();
            }
        } else {
            let mut command = std::process::Command::new(std::env::current_exe()?);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
            }
            command
                .args(["--exact", FIXTURE_CHILD, "--ignored"])
                .env("ICE_TEST_OPENCODE_TREE_LEAF", "1")
                .stdin(std::process::Stdio::null());
            let mut child = command.spawn()?;
            child.wait()?;
        }
    }
    Ok(())
}

#[actix_web::test]
async fn forced_shutdown_reaps_the_process_tree() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("descendant.lock");
    let ready = path.with_extension("ready");
    let mut command = Command::new(std::env::current_exe()?);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
        .args(["--exact", FIXTURE_CHILD, "--ignored"])
        .env("ICE_TEST_OPENCODE_TREE_LOCK", &path);
    let (process, _) = process::Process::spawn(&mut command, None)?;
    timeout(TEST_TIMEOUT, async {
        while !ready.is_file() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await?;
    let file = File::options().read(true).write(true).open(&path)?;
    assert!(matches!(file.try_lock(), Err(TryLockError::WouldBlock)));
    timeout(TEST_TIMEOUT, process.shutdown()).await??;
    assert!(!process.wait().await?.success());
    timeout(TEST_TIMEOUT, async {
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(()),
                Err(TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(30)).await
                }
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
    })
    .await?
}

async fn route(
    state: web::Data<Mutex<ServerState>>,
    request: HttpRequest,
    bytes: web::Bytes,
) -> HttpResponse {
    if request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some("Basic b3BlbmNvZGU6Zml4dHVyZQ==")
    {
        return HttpResponse::Unauthorized().finish();
    }
    let method = request.method().as_str();
    let query: HashMap<String, String> =
        url::form_urlencoded::parse(request.query_string().as_bytes())
            .into_owned()
            .collect();
    let body = serde_json::from_slice::<Value>(&bytes).unwrap_or_default();
    let mut state = state.lock().expect("OpenCode fixture server");
    state.calls.push(Call {
        method: method.into(),
        path: request.path().into(),
        query: query.clone(),
        body: body.clone(),
    });
    let path: Vec<_> = request.path().trim_start_matches('/').split('/').collect();
    let data = |value| HttpResponse::Ok().json(json!({"data":value}));
    let empty = || HttpResponse::NoContent().finish();
    match (method, path.as_slice()) {
        ("GET", ["api", "info"]) => {
            HttpResponse::Ok().json(json!({"version":"2.6.6", "pid":std::process::id()}))
        }
        ("GET", ["api", "location"]) => {
            HttpResponse::Ok().json(json!({"directory":query["location[directory]"]}))
        }
        ("GET", ["api", "command"]) => HttpResponse::Ok().json(json!({
            "location":{"directory":query["location[directory]"]},"data":[{"name":"review","description":"Review changes"}]
        })),
        ("GET", ["api", "skill"]) => HttpResponse::Ok().json(json!({
            "location":{"directory":query["location[directory]"]},"data":[{"id":"guide","name":"Guide","path":"/guide/SKILL.md"}]
        })),
        ("GET", ["api", "model"]) => {
            state.catalog_reads += 1;
            let models = if state.catalog_reads == 1 {
                json!([])
            } else {
                json!([
                    {"id":"family/model","providerID":"fake","name":"Fixture Model","limit":{"context":32000},"variants":[{"id":"high"}],"enabled":true},
                    {"id":"speed-route-42","providerID":"fake","name":"Fixture Fast","limit":{"context":128000,"input":96000},"variants":[{"id":"high"}],"enabled":true,
                     "experimental":{"speed":{"base":"family/model","id":"fast","faster":true}}},
                    {"id":"family/model","providerID":"other","name":"Variant only","variants":[{"id":"fast"}],"enabled":true},
                    {"id":"hidden","providerID":"fake","name":"Disabled","variants":[],"enabled":false}
                ])
            };
            HttpResponse::Ok()
                .json(json!({"location":{"directory":query["location[directory]"]},"data":models}))
        }
        ("GET", ["api", "model", "default"]) => HttpResponse::Ok().json(json!({
            "location":{"directory":query["location[directory]"]},
            "data":{"id":"family/model","providerID":"fake"}
        })),
        ("GET", ["api", "event"]) => {
            if request
                .headers()
                .get("accept")
                .and_then(|value| value.to_str().ok())
                != Some("text/event-stream")
            {
                return HttpResponse::BadRequest().finish();
            }
            let (tx, rx) = mpsc::unbounded_channel();
            tx.send(web::Bytes::from_static(
                b": heartbeat\r\n\r\ndata: {\"type\":\"server.connected\",\r",
            ))
            .expect("fixture stream");
            tx.send(web::Bytes::from_static(b"\ndata: \"data\":{}}\r\n\r\n"))
                .expect("fixture stream");
            state.feeds.push(tx);
            HttpResponse::Ok()
                .content_type("text/event-stream")
                .streaming(stream::unfold(rx, |mut rx| async {
                    rx.recv().await.map(|chunk| (Ok::<_, io::Error>(chunk), rx))
                }))
        }
        ("POST", ["api", "session"]) => {
            let id = format!("ses_fixture_{}", state.sessions.len());
            let location = body["location"].clone();
            state.sessions.insert(
                id.clone(),
                Session {
                    location: location.clone(),
                    model: body["model"].clone(),
                    running: false,
                    inbox: Vec::new(),
                    history: Vec::new(),
                    permissions: Vec::new(),
                    forms: Vec::new(),
                },
            );
            data(json!({"id":id,"location":location,"model":body["model"]}))
        }
        ("GET", ["api", "session"]) => data(Value::Array(
            state
                .sessions
                .iter()
                .map(|(id, session)| json!({
                    "id":id, "title":"Local", "time":{"updated":123},
                    "location":session.location, "model":session.model
                }))
                .collect(),
        )),
        ("GET", ["api", "session", "active"]) => data(Value::Object(
            state
                .sessions
                .iter()
                .filter(|(_, session)| session.running)
                .map(|(id, _)| (id.clone(), json!({"type":"running"})))
                .collect(),
        )),
        (method, ["api", "session", id, rest @ ..]) => {
            let fail_admission = if rest == ["prompt"] {
                if state.feeds.is_empty() {
                    return HttpResponse::Conflict().finish();
                }
                state.admission_failures.pop_front()
            } else {
                None
            };
            let Some(session) = state.sessions.get_mut(*id) else {
                return HttpResponse::NotFound().finish();
            };
            match (method, rest) {
                ("GET", []) => data(json!({"id":id,"location":session.location,"model":session.model,"time":{"updated":123}})),
                ("POST", ["model"]) => {
                    session.model = body["model"].clone();
                    empty()
                }
                ("PATCH", []) | ("POST", ["agent"]) => empty(),
                ("GET", ["inbox"]) => data(json!(session.inbox)),
                ("DELETE", ["inbox", input]) => {
                    session.inbox.retain(|item| item["id"] != *input);
                    empty()
                }
                ("POST", ["command" | "compact"]) => empty(),
                ("POST", ["prompt"]) => {
                    if fail_admission == Some(false) {
                        return HttpResponse::BadRequest().finish();
                    }
                    let input = json!({"id":body["id"],"sessionID":id,"type":"user"});
                    session.inbox.push(input.clone());
                    session.running |= body["resume"] == true;
                    if fail_admission == Some(true) {
                        return HttpResponse::BadGateway().finish();
                    }
                    data(input)
                }
                ("POST", ["interrupt"]) => {
                    let interrupted = std::mem::take(&mut session.running);
                    if interrupted {
                        session
                            .history
                            .push(json!({"type":"idle","id":"msg_stop","outcome":"interrupted"}));
                        session.permissions.clear();
                        session.forms.clear();
                        state.send(frame(
                            "session.execution.interrupted",
                            json!({"sessionID":id,"reason":"user"}),
                        ));
                    }
                    HttpResponse::Ok().json(json!({"interrupted": interrupted}))
                }
                ("GET", ["message"]) => {
                    let offset = query.get("cursor").and_then(|c| c.parse().ok()).unwrap_or(0);
                    let messages: Vec<_> =
                        session.history.iter().rev().skip(offset).take(2).collect();
                    let cursor = if session.history.len() > offset + 2 {
                        json!({"next":(offset + 2).to_string()})
                    } else {
                        json!({})
                    };
                    HttpResponse::Ok().json(json!({"data":messages,"cursor":cursor}))
                }
                ("GET", ["permission"]) => data(json!(session.permissions)),
                ("GET", ["form"]) => data(json!(session.forms)),
                ("POST", ["permission" | "form", _, "reply"]) | ("DELETE", ["form", _]) => empty(),
                ("GET", ["diff"]) => data(json!([{"file":"marker.txt","patch":PATCH}])),
                _ => HttpResponse::NotFound().finish(),
            }
        }
        _ => HttpResponse::NotFound().finish(),
    }
}

const PATCH: &str = "diff --git a/marker.txt b/marker.txt\n--- a/marker.txt\n+++ b/marker.txt\n@@ -1 +1 @@\n-old\n+new\n";

fn frame(kind: &str, data: Value) -> web::Bytes {
    web::Bytes::from(format!(
        "data: {}\r\n\r\n",
        json!({"type":kind,"data":data})
    ))
}

fn turn_request<'a>(id: &'a str, opts: &'a TurnOptions, files: &'a [FileInput]) -> TurnRequest<'a> {
    TurnRequest {
        thread_id: id,
        text: "Hello",
        files,
        model: Some("fake/family/model"),
        workspace: None,
        options: opts,
        output_instructions: None,
        context: &[],
    }
}

async fn next(provider: &mut OpenCode) -> io::Result<ProviderEvent> {
    timeout(TEST_TIMEOUT, provider.next_event()).await?
}

async fn settle(provider: &mut OpenCode) -> io::Result<(TurnStatus, Vec<ProviderEvent>)> {
    let mut events = Vec::new();
    loop {
        match next(provider).await? {
            ProviderEvent::TurnFinished { status, .. } => return Ok((status, events)),
            event => events.push(event),
        }
    }
}

fn form(session: &str) -> Value {
    json!({
        "id":"frm_test","sessionID":session,"title":"Questions","metadata":{"kind":"question"},
        "fields":[
            {"key":"q0","type":"string","title":"Choose","options":[{"value":"one","label":"One"}],"custom":true},
            {"key":"q1","type":"multiselect","title":"Pick more","options":[{"value":"x","label":"X"},{"value":"y","label":"Y"}]}
        ]
    })
}

#[actix_web::test]
async fn advertised_command_with_no_history_completes_without_a_model_prompt() -> io::Result<()> {
    let fixture = Fixture::start().await?;
    let items = fixture.instance.inventory(&fixture.cwd).await?;
    assert_eq!(items.skills[0].name, "guide");
    let (mut provider, session) = fixture.connect(&fixture.cwd).await?;
    let options = TurnOptions::default();
    let mut request = turn_request(&session, &options, &[]);
    request.text = "/review latest";
    provider.start_turn(request).await?;
    assert_eq!(settle(&mut provider).await?.0, TurnStatus::Completed);
    assert!(
        fixture
            .state()
            .calls
            .iter()
            .any(|call| call.path.ends_with("/command")
                && call.body == json!({"name":"review","text":"latest"}))
    );
    provider.shutdown().await?;
    fixture.shutdown().await
}

#[actix_web::test]
async fn location_catalog_prompt_approvals_and_final_events() -> io::Result<()> {
    let fixture = Fixture::start().await?;
    let catalog = fixture.instance.catalog(&fixture.cwd).await?;
    assert_eq!(catalog.len(), 2);
    assert_eq!(catalog[0].slug, "fake/family/model");
    assert_eq!(catalog[0].reasoning_efforts, ["high"]);
    assert!(catalog[0].is_default);
    assert!(catalog[0].supports_fast);
    assert!(catalog[0].matches_slug("fake/speed-route-42"));
    assert!(!catalog[1].supports_fast);
    let (mut provider, session) = fixture.connect(&fixture.cwd).await?;
    let file = fixture.cwd.join("附件 #1.txt");
    std::fs::write(&file, "fixture")?;
    let options = TurnOptions {
        reasoning_effort: Some("high".into()),
        speed: Some(ModelSpeed::Fast),
        ..TurnOptions::default()
    };
    let files = [FileInput {
        path: file.clone(),
        image: false,
    }];
    let mut request = turn_request(&session, &options, &files);
    // The turn's explicit high setting must supersede the variant in the saved slug.
    request.model = Some("fake/family/model#low");
    request.workspace = Some(&fixture.cwd);
    let turn = timeout(TEST_TIMEOUT, provider.start_turn(request)).await??;
    fixture.begin(&turn);
    {
        let state = fixture.state();
        let model = state
            .calls
            .iter()
            .find(|call| call.path.ends_with("/model") && call.method == "POST")
            .expect("model call");
        assert_eq!(
            model.body["model"],
            json!({"providerID":"fake","id":"speed-route-42","variant":"high"})
        );
        let prompt = state
            .calls
            .iter()
            .find(|call| call.path.ends_with("/prompt"))
            .expect("prompt admission");
        assert_eq!(prompt.body["id"], turn.turn_id);
        assert_eq!(prompt.body["delivery"], "queue");
        let uri = Url::parse(
            prompt.body["files"][0]["uri"]
                .as_str()
                .expect("attachment URL"),
        )
        .expect("valid attachment URL");
        assert_eq!(uri.to_file_path().expect("local attachment"), file);
        assert!(uri.as_str().contains("%23"));
        assert!(
            state.calls.iter().any(
                |call| call.method == "PATCH" && call.body["permissions"][0]["effect"] == "ask"
            )
        );
    }
    fixture.emit(
        "session.execution.succeeded",
        json!({"sessionID":"ses_unrelated"}),
    );
    fixture.emit("form.created", json!({"form":form("ses_unrelated")}));
    let delta = frame(
        "session.text.delta",
        json!({
            "sessionID":session,"assistantMessageID":"msg_reply","ordinal":0,"delta":"前"
        }),
    );
    let split = delta.len() - 2;
    fixture.state().send(delta.slice(..split));
    assert!(
        timeout(Duration::from_millis(100), provider.next_event())
            .await
            .is_err()
    );
    fixture.state().send(delta.slice(split..));
    assert!(
        matches!(next(&mut provider).await?, ProviderEvent::TextDelta { delta, .. } if delta == "前")
    );
    let approval = json!({"id":"per_test","sessionID":session,"action":"bash","resources":["echo"],"metadata":{"command":"echo fixture"}});
    fixture.emit("permission.asked", approval);
    let ProviderEvent::ApprovalRequested { id, prompt, .. } = next(&mut provider).await? else {
        panic!("missing approval")
    };
    assert_eq!(prompt.detail.as_deref(), Some("echo fixture"));
    assert_eq!(
        provider
            .respond_to_approval(&RequestId::String("per_other".into()), true)
            .await
            .expect_err("unknown approval")
            .kind(),
        io::ErrorKind::NotFound
    );
    provider.respond_to_approval(&id, true).await?;
    assert_eq!(
        next(&mut provider).await?,
        ProviderEvent::ApprovalResolved(id)
    );
    fixture.emit("form.created", json!({"form":form(&session)}));
    let ProviderEvent::Questions { id, questions, .. } = next(&mut provider).await? else {
        panic!("missing questions")
    };
    assert_eq!(questions[1]["multiple"], true);
    assert_eq!(questions[0]["options"][0]["value"], "one");
    provider
        .answer_questions(
            &id,
            json!({
                "q0":{"answers":["custom"]},"q1":{"answers":["x","y"]}
            }),
        )
        .await?;
    assert_eq!(
        next(&mut provider).await?,
        ProviderEvent::ApprovalResolved(id)
    );

    for (kind, body) in [
        ("session.tool.input.started", json!({"name":"bash"})),
        ("session.tool.input.delta", json!({"delta":"echo"})),
        (
            "session.tool.success",
            json!({"content":[{"type":"text","text":"done"}]}),
        ),
        ("session.text.ended", json!({"ordinal":0,"text":"前后"})),
        (
            "session.step.ended",
            json!({"tokens":{"input":4,"output":6,"reasoning":1,"cache":{"read":2,"write":1}}}),
        ),
    ] {
        let mut body = body;
        body["sessionID"] = json!(session);
        body["assistantMessageID"] = json!("msg_reply");
        body["id"] = json!("tool_one");
        fixture.emit(kind, body);
    }
    fixture.complete(&turn, "succeeded", true);
    fixture.emit("session.execution.succeeded", json!({"sessionID":session}));
    let (status, events) = settle(&mut provider).await?;
    assert_eq!(status, TurnStatus::Completed);
    let usage = provider
        .context_usage(&session)
        .expect("last successful step");
    assert_eq!((usage.used_tokens, usage.max_tokens), (13, Some(96000)));
    assert!(provider.context_usage("ses_other").is_none());
    let standard = TurnOptions {
        speed: Some(ModelSpeed::Standard),
        ..Default::default()
    };
    let mut next_request = turn_request(&session, &standard, &[]);
    next_request.model = None;
    provider
        .prepare_turn(&fixture.instance, &next_request)
        .await?;
    assert_eq!(
        fixture.state().sessions[&session].model,
        json!({"providerID":"fake","id":"family/model","variant":"high"})
    );
    assert!(events.iter().any(|event| matches!(event, ProviderEvent::Activity { item, .. }
        if item.id == "msg_reply/tool/tool_one" && item.status == ActivityStatus::Completed && item.detail.as_deref() == Some("done"))));
    assert!(
        events.iter().any(
            |event| matches!(event, ProviderEvent::TextCompleted { text, .. } if text == "前后")
        )
    );
    assert!(events.iter().any(
        |event| matches!(event, ProviderEvent::Usage { last, .. } if *last ==
        TokenUsage { input_tokens: 7, cached_input_tokens: 2, cache_creation_tokens: 1, output_tokens: 7, reasoning_tokens: 1 })
    ));
    let patch = events
        .iter()
        .find_map(|event| match event {
            ProviderEvent::Diff { patch, .. } => Some(patch),
            _ => None,
        })
        .expect("turn patch");
    assert_eq!(patch, PATCH);
    assert!(
        timeout(Duration::from_millis(50), provider.next_event())
            .await
            .is_err()
    );
    {
        let state = fixture.state();
        assert!(
            state
                .calls
                .iter()
                .any(|call| call.path.ends_with("/permission/per_test/reply")
                    && call.body == json!({"decision":"once"}))
        );
        assert!(
            state
                .calls
                .iter()
                .any(|call| call.path.ends_with("/form/frm_test/reply")
                    && call.body == json!({"answer":{"q0":"custom","q1":["x","y"]}}))
        );
    }
    provider.shutdown().await?;
    assert!(fixture.instance.is_running());
    fixture.shutdown().await
}

#[actix_web::test]
async fn recover_a_lost_admission_and_sse_terminal_from_history() -> io::Result<()> {
    let fixture = Fixture::start().await?;
    let (mut provider, session) = fixture.connect(&fixture.cwd).await?;
    fixture.state().admission_failures.push_back(true);
    let turn = provider
        .start_turn(turn_request(&session, &TurnOptions::default(), &[]))
        .await?;
    fixture.begin(&turn);
    {
        let mut state = fixture.state();
        let native = state
            .sessions
            .get_mut(&session)
            .expect("OpenCode fixture session");
        native.history.push(json!({"type":"assistant","id":"msg_reply","content":[{"type":"text","text":"recovered"}]}));
        native.forms.push(form(&session));
        state.feeds.clear();
    }
    assert!(
        matches!(next(&mut provider).await?, ProviderEvent::TextCompleted { text, .. } if text == "recovered")
    );
    let ProviderEvent::Questions { id, .. } = next(&mut provider).await? else {
        panic!("missing recovered question")
    };
    assert_eq!(id, RequestId::String("frm_test".into()));
    // The snapshot is authoritative for a previous text part.
    fixture.emit(
        "session.text.delta",
        json!({"sessionID":session,"assistantMessageID":"msg_reply","ordinal":0,"delta":"stale"}),
    );
    fixture.complete(&turn, "succeeded", false);
    fixture.state().feeds.clear();
    let (status, events) = settle(&mut provider).await?;
    assert_eq!(status, TurnStatus::Completed);
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, ProviderEvent::TextDelta { .. }))
    );
    assert!(events.contains(&ProviderEvent::ApprovalResolved(id)));
    {
        let state = fixture.state();
        assert_eq!(
            state
                .calls
                .iter()
                .filter(|call| call.path.ends_with("/prompt"))
                .count(),
            1
        );
        assert!(
            state
                .calls
                .iter()
                .any(|call| call.query.contains_key("cursor"))
        );
    }
    provider.shutdown().await?;
    fixture.shutdown().await
}

#[actix_web::test]
async fn delivered_inbox_confirms_only_the_matching_ice_follow_up() -> io::Result<()> {
    let fixture = Fixture::start().await?;
    let (mut provider, session_id) = fixture.connect(&fixture.cwd).await?;
    let options = TurnOptions::default();
    let turn = provider
        .start_turn(turn_request(&session_id, &options, &[]))
        .await?;
    fixture.begin(&turn);
    provider
        .steer_turn(&turn, "ice-follow", "Keep working", &[])
        .await?;
    let native_id = {
        let mut state = fixture.state();
        let session = state.sessions.get_mut(&session_id).expect("session");
        session.inbox.pop().expect("pending follow-up")["id"].clone()
    };
    for session in ["other", &session_id, &session_id] {
        fixture.emit(
            "session.inbox.delivered",
            json!({"sessionID":session, "inboxID":native_id}),
        );
    }
    fixture.complete(&turn, "succeeded", true);
    let (status, events) = settle(&mut provider).await?;
    assert_eq!(status, TurnStatus::Completed);
    let receipts: Vec<_> = events
        .into_iter()
        .filter_map(|event| match event {
            ProviderEvent::InputIncluded { turn, message_id } => Some((turn, message_id)),
            _ => None,
        })
        .collect();
    assert_eq!(receipts, [(turn, "ice-follow".to_owned())]);
    provider.shutdown().await?;
    fixture.shutdown().await
}

#[actix_web::test]
async fn interrupt_is_bound_to_one_session_and_resumes_only_same_checkout() -> io::Result<()> {
    let fixture = Fixture::start().await?;
    let (mut first, first_id) = fixture.connect(&fixture.cwd).await?;
    let (mut second, second_id) = fixture.connect(&fixture.other).await?;
    assert_eq!(
        second
            .open_thread(ThreadRequest::Resume {
                thread_id: &first_id
            })
            .await
            .expect_err("cross-checkout resume")
            .kind(),
        io::ErrorKind::InvalidInput
    );
    let options = TurnOptions::default();
    fixture.state().admission_failures.push_back(false);
    assert_eq!(
        first
            .start_turn(turn_request(&first_id, &options, &[]))
            .await
            .expect_err("request rejected")
            .kind(),
        io::ErrorKind::InvalidInput
    );
    let first_turn = first
        .start_turn(turn_request(&first_id, &options, &[]))
        .await?;
    let second_turn = second
        .start_turn(turn_request(&second_id, &options, &[]))
        .await?;
    fixture.begin(&second_turn);
    second
        .steer_turn(&second_turn, "steer-1", "Keep working", &[])
        .await?;
    // Start was acknowledged but the first input has never been delivered.
    fixture
        .state()
        .sessions
        .get_mut(&first_id)
        .expect("first session")
        .running = false;
    assert!(
        timeout(Duration::from_millis(60), first.next_event())
            .await
            .is_err()
    );
    first.interrupt_turn(&first_turn).await?;
    assert_eq!(settle(&mut first).await?.0, TurnStatus::Interrupted);
    {
        let state = fixture.state();
        assert!(state.sessions[&first_id].inbox.is_empty());
        assert!(state.sessions[&second_id].running);
        let interrupts: Vec<_> = state
            .calls
            .iter()
            .filter(|call| call.path.ends_with("/interrupt"))
            .collect();
        assert_eq!(interrupts.len(), 1);
        assert_eq!(
            interrupts[0].path,
            format!("/api/session/{first_id}/interrupt")
        );
        assert_eq!(
            interrupts[0].query.get("resume").map(String::as_str),
            Some("false")
        );
    }
    first.shutdown().await?;
    let mut resumed = fixture.instance.attach(&fixture.cwd).await?;
    assert_eq!(
        resumed
            .open_thread(ThreadRequest::Resume {
                thread_id: &first_id
            })
            .await?,
        first_id
    );
    second.interrupt_turn(&second_turn).await?;
    assert_eq!(settle(&mut second).await?.0, TurnStatus::Interrupted);
    {
        let state = fixture.state();
        assert!(state.sessions[&second_id].inbox.is_empty());
        assert!(state.calls.iter().any(|call| call.path.ends_with("/prompt")
            && call.body["delivery"] == "steer"
            && call.body["resume"] == false));
    }
    second.shutdown().await?;
    resumed.shutdown().await?;
    fixture.shutdown().await
}

#[actix_web::test]
async fn execution_failure_is_terminal_and_next_turn_can_start() -> io::Result<()> {
    let fixture = Fixture::start().await?;
    let (mut provider, session) = fixture.connect(&fixture.cwd).await?;
    let options = TurnOptions::default();
    let turn = provider
        .start_turn(turn_request(&session, &options, &[]))
        .await?;
    fixture.begin(&turn);
    fixture.complete(&turn, "failed", false);
    fixture.emit(
        "session.execution.failed",
        json!({
            "sessionID":session,"error":{"type":"fixture","message":"model failed"}
        }),
    );
    assert_eq!(
        settle(&mut provider).await?.0,
        TurnStatus::Failed {
            message: Some("model failed".into())
        }
    );
    let turn = provider
        .start_turn(turn_request(&session, &options, &[]))
        .await?;
    fixture.begin(&turn);
    fixture.complete(&turn, "succeeded", true);
    assert_eq!(settle(&mut provider).await?.0, TurnStatus::Completed);
    provider.shutdown().await?;
    fixture.shutdown().await
}

#[actix_web::test]
async fn discovery_filters_checkouts_and_import_reads_only_visible_native_messages()
-> io::Result<()> {
    let fixture = Fixture::start().await?;
    let (mut connection, id) = fixture.connect(&fixture.cwd).await?;
    let (mut elsewhere, _) = fixture.connect(&fixture.other).await?;
    let (mut active, busy) = fixture.connect(&fixture.cwd).await?;
    connection.shutdown().await?;
    elsewhere.shutdown().await?;
    active.shutdown().await?;
    {
        let mut state = fixture.state();
        state.sessions.get_mut(&busy).expect("busy session").running = true;
        let session = state.sessions.get_mut(&id).expect("local session");
        for i in 1..=3 {
            session.history.push(json!({"type":"user","id":format!("msg_{i}"),"time":{"created":i},"text":format!("prompt {i}")}));
            session.history.push(json!({"type":"assistant","content":[
                {"type":"text","text":"public"}, {"type":"reasoning","text":"private"}
            ]}));
            session.history.push(json!({"type":"assistant","content":[{"type":"text","text":format!("answer {i}")}]}));
        }
        session.inbox.push(json!({"id":"msg_pending"}));
    }
    let instance = &fixture.instance;
    let listed = instance.project_sessions(&fixture.cwd, 20).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    {
        // The runner's temp directory may use a Windows short name or a symlink.
        let directory = wire_path(&fixture.cwd.canonicalize()?)?;
        let state = fixture.state();
        let request = state
            .calls
            .iter()
            .find(|call| call.method == "GET" && call.path == "/api/session")
            .expect("session discovery request");
        assert_eq!(request.query["parentID"], "null");
        assert_eq!(request.query["archived"], "false");
        assert_eq!(request.query["directory"], directory);
    }
    assert!(
        matches!(instance.project_history(&fixture.cwd,&id,2).await, Err(e) if e.kind()==io::ErrorKind::WouldBlock)
    );
    fixture
        .state()
        .sessions
        .get_mut(&id)
        .expect("local session")
        .inbox
        .clear();
    assert!(
        instance
            .project_history(&fixture.other, &id, 2)
            .await
            .is_err()
    );
    let history = instance.project_history(&fixture.cwd, &id, 2).await?;
    assert_eq!(history.omitted, 1);
    assert_eq!(history.turns.len(), 2);
    assert_eq!(history.turns[0].id, "msg_1");
    assert_eq!(history.turns[0].response, "public\n\nanswer 1");
    assert_eq!(history.turns[1].prompt, "prompt 3");
    assert_eq!(history.turns[1].response, "public\n\nanswer 3");
    fixture.shutdown().await
}

#[actix_web::test]
#[ignore = "requires a compatible OpenCode v2 executable in ICE_TEST_OPENCODE_EXE"]
async fn native_stdio_handshake_and_persistent_resume() -> io::Result<()> {
    let command = std::env::var_os("ICE_TEST_OPENCODE_EXE")
        .ok_or_else(|| invalid("Set ICE_TEST_OPENCODE_EXE"))?;
    let config = Config {
        command: command.into(),
    };
    let temp = tempfile::tempdir()?;
    let cwd = temp.path().join("本地 checkout");
    let other = temp.path().join("第二 checkout");
    std::fs::create_dir(&cwd)?;
    std::fs::create_dir(&other)?;
    let userdata = temp.path().join("isolated userdata");
    let owned =
        Instance::start(&config.executable().await?, &cwd, &userdata, "native-test").await?;
    let models = owned.catalog(&cwd).await?;
    eprintln!(
        "OpenCode {} reported {} enabled models",
        owned.version(),
        models.len()
    );
    let mut provider = owned.attach(&cwd).await?;
    let mut with_window = 0;
    for model in &models {
        let selected = ModelRef::parse(&model.slug, None)?;
        if owned
            .context_window(&provider.cwd, &selected)
            .await
            .is_some()
        {
            with_window += 1;
        }
    }
    eprintln!("{with_window} models reported a context window");
    let mut events = Stream::subscribe(&owned.api).await?;
    let session = provider
        .open_thread(ThreadRequest::New {
            cwd: &cwd,
            model: None,
        })
        .await?;
    provider
        .set_orchestration_instructions("Use delegate_task.")
        .await?;
    let entries = [
        "experimental",
        "session",
        &session,
        "instructions",
        "entries",
    ];
    let attached: Vec<Value> = owned.api.data(owned.api.get(&entries)).await?;
    assert_eq!(
        attached,
        [json!({"key":"ice-code","value":"Use delegate_task."})]
    );
    timeout(TEST_TIMEOUT, async {
        loop {
            let event = events.next().await?;
            if event.kind == "session.created" && event.data["sessionID"] == session {
                return Ok::<_, io::Error>(());
            }
        }
    })
    .await??;
    let attachment = cwd.join("夹具 #1.txt");
    std::fs::write(&attachment, "Native file URI fixture")?;
    let files = attachments(&[FileInput {
        path: attachment,
        image: false,
    }])
    .await?;
    let input = Turn {
        thread_id: session.clone(),
        turn_id: format!("msg_{}", Uuid::new_v4().simple()),
    };
    // Park an input with an attachment in the real CLI without starting inference.
    submit(
        &owned.api,
        &input,
        &input.turn_id,
        "Fixture prompt",
        &files,
        true,
        &[],
    )
    .await?;
    assert!(!session_running(&owned.api, &session).await?);
    let inbox: Vec<Value> = owned
        .api
        .data(owned.api.get(&["session", &session, "inbox"]))
        .await?;
    assert_eq!(inbox[0]["id"], input.turn_id);
    Api::empty(owned.api.request(
        Method::DELETE,
        &["session", &session, "inbox", &input.turn_id],
    ))
    .await?;
    drop(events);
    let contention =
        Instance::start(&config.executable().await?, &cwd, &userdata, "native-test").await;
    assert!(matches!(contention, Err(error) if error.kind() == io::ErrorKind::AlreadyExists));
    let separate =
        Instance::start(&config.executable().await?, &other, &userdata, "other-test").await?;
    separate.shutdown().await?;
    assert!(!separate.is_running());
    provider.shutdown().await?;
    let detached: Vec<Value> = owned.api.data(owned.api.get(&entries)).await?;
    assert!(detached.is_empty());
    owned.shutdown().await?;

    let instance = Instance::start(
        &config.executable().await?,
        &other,
        &userdata,
        "native-test",
    )
    .await?;
    let mut wrong = instance.attach(&other).await?;
    assert!(
        wrong
            .open_thread(ThreadRequest::Resume {
                thread_id: &session
            })
            .await
            .is_err()
    );
    let mut right = instance.attach(&cwd).await?;
    assert_eq!(
        right
            .open_thread(ThreadRequest::Resume {
                thread_id: &session
            })
            .await?,
        session
    );
    right.shutdown().await?;
    wrong.shutdown().await?;
    instance.shutdown().await
}
