use super::*;
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

type Response = oneshot::Sender<io::Result<Value>>;

enum Command {
    Call(Value, Option<Response>),
    Attach(String, PageEvents),
    Detach(String),
    Console(String, Response),
}

#[derive(Clone)]
pub(super) struct Wire(mpsc::UnboundedSender<Command>);

pub(super) struct PageEvents {
    pub body: Option<String>,
    pub loaded: Option<oneshot::Sender<()>>,
    pub console: Vec<Value>,
    pub surface_size: watch::Receiver<(u32, u32)>,
    pub frames: watch::Sender<Option<String>>,
    pub events: mpsc::Sender<Value>,
}

// Read the PNG signature and IHDR dimensions without decoding the whole frame.
pub(super) fn png_size(data: &str) -> Option<(u32, u32)> {
    let mut header = [0; 24];
    STANDARD.decode_slice(data.get(..32)?, &mut header).ok()?;
    if !header.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    let width = u32::from_be_bytes(header[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(header[20..24].try_into().ok()?);
    Some((width, height))
}

impl PageEvents {
    fn console(&mut self, level: &str, text: &str) {
        if self.console.len() < 80 {
            self.console
                .push(json!({"level":level,"text":text.chars().take(2048).collect::<String>()}));
        }
    }
    fn event(&mut self, method: &str, mut p: Value) -> Option<(&'static str, Value)> {
        match method {
            "Fetch.requestPaused" => {
                let id = &p["requestId"];
                let url = p["request"]["url"].as_str()?;
                if url == PAGE
                    && p["resourceType"] == "Document"
                    && let Some(body) = self.body.take()
                {
                    let mut args = json!({"requestId":id,"responseCode":200,"responseHeaders":[
                        {"name":"Content-Type","value":"text/html; charset=utf-8"},
                        {"name":"Cache-Control","value":"no-store"},
                        {"name":"Referrer-Policy","value":"no-referrer"},
                        {"name":"Content-Security-Policy","value":"sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' https: blob:; style-src 'unsafe-inline' https:; img-src data: blob: https:; font-src data: https:; connect-src https:; media-src data: blob: https:; worker-src blob:; form-action 'none'; base-uri 'none'"},
                        {"name":"Permissions-Policy","value":"camera=(),microphone=(),geolocation=(),clipboard-read=(),clipboard-write=()"}
                    ]});
                    args["body"] = Value::String(body);
                    return Some(("Fetch.fulfillRequest", args));
                }
                if p["resourceType"] != "Document" && url.starts_with("https://") {
                    return Some(("Fetch.continueRequest", json!({"requestId":id})));
                }
                return Some((
                    "Fetch.failRequest",
                    json!({"requestId":id,"errorReason":"BlockedByClient"}),
                ));
            }
            "Page.loadEventFired" if self.body.is_none() => {
                if let Some(signal) = self.loaded.take() {
                    let _ = signal.send(());
                }
            }
            "Page.javascriptDialogOpening" => {
                return Some(("Page.handleJavaScriptDialog", json!({"accept":false})));
            }
            "Page.screencastFrame" => {
                // Chromium can emit intermediate sizes between changing the
                // CSS viewport and resizing the compositor. ACK every frame,
                // but only publish frames for the requested physical surface.
                if let Value::String(data) = p["data"].take()
                    && png_size(&data) == Some(*self.surface_size.borrow())
                {
                    self.frames.send_if_modified(|latest| {
                        if latest.as_ref() == Some(&data) {
                            return false;
                        }
                        *latest = Some(data);
                        true
                    });
                }
                return Some((
                    "Page.screencastFrameAck",
                    json!({"sessionId":p["sessionId"]}),
                ));
            }
            "Runtime.bindingCalled" if p["name"] == "__iceHtmlBridge" => {
                let raw = p["payload"].as_str()?;
                if raw.len() <= 36 * 1024 * 1024
                    && let Ok(event) = serde_json::from_str(raw)
                {
                    let _ = self.events.try_send(event);
                }
            }
            "Runtime.consoleAPICalled" if self.console.len() < 80 => {
                let level = match p["type"].as_str()? {
                    "warning" => "warning",
                    "info" => "info",
                    "error" | "assert" => "error",
                    _ => "log",
                };
                let text = p["args"]
                    .as_array()?
                    .iter()
                    .take(40)
                    .map(|v| {
                        v["description"]
                            .as_str()
                            .or(v["value"].as_str())
                            .map(|s| s.chars().take(2048).collect())
                            .unwrap_or_else(|| v["value"].to_string())
                    })
                    .collect::<Vec<String>>()
                    .join(" ");
                self.console(level, &text);
            }
            "Runtime.exceptionThrown" => {
                let d = &p["exceptionDetails"];
                self.console(
                    "error",
                    d["exception"]["description"]
                        .as_str()
                        .or(d["text"].as_str())?,
                );
            }
            _ => {}
        }
        None
    }
}

// A reply can arrive after a quick hover has already cancelled the open
// operation. Dispose the orphaned browser context in that case too.
fn response(value: &mut Value, reply: Response) -> Option<Value> {
    let result = match value.get("error") {
        Some(error) => Err(io::Error::other(error.to_string())),
        None => Ok(value["result"].take()),
    };
    if let Err(Ok(result)) = reply.send(result)
        && let Some(id) = result["browserContextId"].as_str()
    {
        return Some(json!({
            "method": "Target.disposeBrowserContext",
            "params": {"browserContextId": id},
        }));
    }
    None
}

fn incoming(
    mut value: Value,
    pages: &mut HashMap<String, PageEvents>,
    pending: &mut HashMap<u64, Response>,
) -> Option<Value> {
    if let Some(id) = value["id"].as_u64() {
        return response(&mut value, pending.remove(&id)?);
    }
    let params = value["params"].take();
    let method = value["method"].as_str()?;
    if method == "Target.detachedFromTarget" {
        pages.remove(params["sessionId"].as_str()?);
        return None;
    }
    let session = value["sessionId"].as_str()?;
    let page = pages.get_mut(session)?;
    let (method, params) = page.event(method, params)?;
    let mut response = json!({"sessionId":session,"method":method});
    response["params"] = params;
    Some(response)
}

impl Wire {
    pub async fn open(url: &str) -> io::Result<Self> {
        // Base64-encoded PNG frames from tall HiDPI cards can exceed the
        // default 16 MiB WebSocket frame limit.
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_frame_size(Some(96 * 1024 * 1024))
            .max_message_size(Some(96 * 1024 * 1024));
        let (mut socket, _) =
            tokio_tungstenite::connect_async_with_config(url, Some(config), false)
                .await
                .map_err(io::Error::other)?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut next = 0u64;
            let mut pending = HashMap::<u64, Response>::new();
            let mut pages = HashMap::<String, PageEvents>::new();
            loop {
                let mut request = tokio::select! {
                    command = rx.recv() => match command {
                        Some(Command::Attach(id, page)) => {
                            pages.insert(id, page);
                            continue;
                        }
                        Some(Command::Detach(id)) => {
                            pages.remove(&id);
                            continue;
                        }
                        Some(Command::Console(id, reply)) => {
                            if let Some(page) = pages.get_mut(&id) {
                                let messages = std::mem::take(&mut page.console);
                                let _ = reply.send(Ok(Value::Array(messages)));
                            }
                            continue;
                        }
                        Some(Command::Call(mut args, reply)) => {
                            if let Some(reply) = reply {
                                pending.insert(next, reply);
                            }
                            if args["sessionId"].is_null() && let Some(obj) = args.as_object_mut() {
                                obj.remove("sessionId");
                            }
                            args
                        }
                        None => break,
                    },
                    message = socket.next() => {
                        let Some(Ok(message)) = message else { break };
                        let Message::Text(data) = message else { continue };
                        let Ok(value) = serde_json::from_str(&data) else { continue };
                        let Some(request) = incoming(value, &mut pages, &mut pending) else {
                            continue;
                        };
                        request
                    }
                };
                request["id"] = next.into();
                next += 1;
                if socket
                    .send(Message::Text(request.to_string().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok(Self(tx))
    }

    pub fn attach(&self, id: String, page: PageEvents) {
        let _ = self.0.send(Command::Attach(id, page));
    }
    pub fn detach(&self, id: String) {
        let _ = self.0.send(Command::Detach(id));
    }
    pub async fn console(&self, session: &str) -> io::Result<Value> {
        let (tx, rx) = oneshot::channel();
        self.0
            .send(Command::Console(session.to_owned(), tx))
            .map_err(|_| io::Error::other("Chromium disconnected"))?;
        rx.await.map_err(io::Error::other)?
    }
    pub fn send(&self, session: Option<&str>, method: &str, params: Value) {
        let _ = self.0.send(Command::Call(
            json!({"sessionId":session,"method":method,"params":params}),
            None,
        ));
    }
    pub async fn call(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> io::Result<Value> {
        let (tx, rx) = oneshot::channel();
        self.0
            .send(Command::Call(
                json!({"sessionId":session,"method":method,"params":params}),
                Some(tx),
            ))
            .map_err(|_| io::Error::other("Chromium disconnected"))?;
        tokio::time::timeout(Duration::from_secs(12), rx)
            .await
            .map_err(|_| io::Error::other(format!("CDP timeout: {method}")))?
            .map_err(io::Error::other)?
    }
    pub fn closed(&self) -> bool {
        self.0.is_closed()
    }
}
