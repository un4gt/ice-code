use crate::{Error, Result};
use headless_chrome::{Browser, LaunchOptions, Tab, protocol::cdp::types::Event};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

mod actions;
mod page;
mod session;
#[cfg(test)]
mod tests;
pub use page::html_preview;
pub use session::{PreviewCleanup, Previews};

fn failed(e: impl std::fmt::Display) -> Error {
    Error::code("preview_unavailable", e.to_string())
}
fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| Error::invalid(format!("{key} is required")))
}
fn now() -> String {
    ice::orchestration::timestamp()
}

// Chrome's protocol interleaves asynchronous events with request replies. The
// transport handles that multiplexing, including dialogs which suspend JS.
macro_rules! command {
    ($tab:expr, $name:literal, $params:expr) => {{
        #[derive(Debug, serde::Serialize)]
        struct Command(serde_json::Value);
        impl headless_chrome::protocol::cdp::types::Method for Command {
            const NAME: &'static str = $name;
            type ReturnObject = serde_json::Value;
        }
        $tab.call_method(Command($params))
            .map_err($crate::preview::failed)
    }};
}
pub(crate) use command;

#[derive(Default)]
struct Diagnostics {
    loading: bool,
    chooser: Option<Value>,
    requests: BTreeMap<String, (String, String)>,
    dialog: Option<Value>,
    console: VecDeque<Value>,
    network: VecDeque<Value>,
}

fn push(entries: &mut VecDeque<Value>, value: Value) {
    if entries.len() == 80 {
        entries.pop_front();
    }
    entries.push_back(value);
}

struct Page {
    refs: BTreeMap<String, u64>,
    tab: Arc<Tab>,
    _browser: Browser,
    visible: bool,
    setting: Value,
    scheme: String,
    diagnostics: Arc<Mutex<Diagnostics>>,
    actions: VecDeque<Value>,
    updated: String,
}

impl Page {
    fn launch(visible: bool, html: bool) -> Result<Self> {
        let browser = Browser::new(LaunchOptions {
            headless: !visible,
            ignore_certificate_errors: false,
            idle_browser_timeout: Duration::from_secs(65),
            args: if html {
                vec![
                    std::ffi::OsStr::new("--proxy-server=127.0.0.1:0"),
                    std::ffi::OsStr::new("--proxy-bypass-list=<-loopback>"),
                    std::ffi::OsStr::new(
                        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
                    ),
                ]
            } else {
                vec![]
            },
            window_size: Some((1280, 800)),
            ..Default::default()
        })
        .map_err(failed)?;
        let tab = browser.new_tab().map_err(failed)?;
        let keepalive = Arc::downgrade(&tab);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(30));
                let Some(tab) = keepalive.upgrade() else {
                    break;
                };
                if tab.get_target_info().is_err() {
                    break;
                }
            }
        });
        let diagnostics = Arc::new(Mutex::new(Diagnostics::default()));
        let log = diagnostics.clone();
        tab.add_event_listener(Arc::new(move |event: &Event| {
            let Ok(mut log) = log.lock() else { return };
            match event {
                Event::PageFileChooserOpened(e)=>log.chooser=Some(json!(e.params)),
                Event::PageFrameStartedLoading(_)=>log.loading=true,
                Event::PageLoadEventFired(_)=>log.loading=false,
                Event::NetworkRequestWillBeSent(e)=>{
                    let p=json!(e.params);
                    if log.requests.len()>=512{log.requests.pop_first();}
                    if let (Some(id),Some(url),Some(method))=(p["requestId"].as_str(),p["request"]["url"].as_str(),p["request"]["method"].as_str()){
                        log.requests.insert(id.into(),(url.into(),method.into()));
                    }
                }
                Event::NetworkLoadingFailed(e)=>{
                    let p=json!(e.params);
                    if let Some((url,method))=p["requestId"].as_str().and_then(|id|log.requests.remove(id)){
                        push(&mut log.network,json!({"url":url,"method":method,"failed":true,"errorText":p["errorText"],"timestamp":now()}));
                    }
                }
                Event::PageJavascriptDialogOpening(e) => {
                    let p=json!(e.params);
                    log.dialog=Some(json!({"type":p["type"],"message":p["message"],"defaultValue":p["defaultPrompt"].as_str().unwrap_or("")}));
                }
                Event::PageJavascriptDialogClosed(_) => log.dialog=None,
                Event::RuntimeConsoleAPICalled(e) => {
                    let p=json!(e.params);
                    let text=p["args"].as_array().into_iter().flatten().map(|a| a["value"].as_str().or(a["description"].as_str()).map(str::to_owned).unwrap_or_else(|| a["value"].to_string())).collect::<Vec<_>>().join(" ");
                    push(&mut log.console,json!({"level":p["type"],"text":text.chars().take(2048).collect::<String>(),"timestamp":now()}));
                }
                Event::NetworkResponseReceived(e) => {
                    let p=json!(e.params);
                    if let Some((url,method))=p["requestId"].as_str().and_then(|id|log.requests.remove(id)){
                        push(&mut log.network,json!({"url":url,"method":method,"status":p["response"]["status"],"failed":false,"timestamp":now()}));
                    }
                }
                _=>{}
            }
        })).map_err(failed)?;
        tab.enable_runtime().map_err(failed)?;
        command!(
            tab,
            "Page.setInterceptFileChooserDialog",
            json!({"enabled":true})
        )?;
        command!(tab, "Network.enable", json!({}))?;
        command!(
            tab,
            "Network.setBlockedURLs",
            json!({"urls":["file://*","chrome://*","devtools://*","chrome-extension://*"]})
        )?;
        Ok(Self {
            tab,
            _browser: browser,
            visible,
            diagnostics,
            setting: json!({"_tag":"fill"}),
            scheme: "system".into(),
            actions: Default::default(),
            refs: Default::default(),
            updated: now(),
        })
    }

    fn status(&self, id: &str) -> Result<Value> {
        let info = self.tab.get_target_info().map_err(failed)?;
        let log = self.diagnostics.lock().map_err(failed)?;
        Ok(
            json!({"available":true,"tabId":id,"visible":self.visible,"url":info.url,"title":info.title,"loading":log.loading,"dialog":log.dialog,"viewportSetting":self.setting,"control":{"owner":"agent","ownedByCaller":true,"generation":1}}),
        )
    }
}
