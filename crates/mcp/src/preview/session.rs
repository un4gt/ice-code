use super::*;

pub(super) struct Session {
    page: Mutex<Page>,
    tab: Arc<Tab>,
    visible: bool,
    diagnostics: Arc<Mutex<Diagnostics>>,
}

impl Session {
    fn new(visible: bool) -> Result<Self> {
        let page = Page::launch(visible, false)?;
        Ok(Self {
            tab: page.tab.clone(),
            diagnostics: page.diagnostics.clone(),
            visible,
            page: Mutex::new(page),
        })
    }

    fn status(&self, id: &str) -> Result<Value> {
        let info = self.tab.get_target_info().map_err(failed)?;
        let log = self.diagnostics.lock().map_err(failed)?;
        let mut result = json!({"available":true,"tabId":id,"visible":self.visible,"url":info.url,"title":info.title,"loading":log.loading,"dialog":log.dialog,"control":{"owner":"agent","ownedByCaller":true,"generation":1}});
        if let Some(chooser) = &log.chooser {
            result["fileChooser"] =
                json!({"multiple":chooser["mode"]=="selectMultiple","accept":""});
        }
        if let Ok(page) = self.page.try_lock() {
            result["viewportSetting"] = page.setting.clone();
        }
        Ok(result)
    }

    fn list(&self, id: &str, thread: &str) -> Result<Value> {
        let status = self.status(id)?;
        let history = command!(self.tab, "Page.getNavigationHistory", json!({}))?;
        let index = history["currentIndex"].as_u64().unwrap_or(0) as usize;
        let mut result = json!({"threadId":thread,"tabId":id,"navStatus":{"_tag":if status["loading"]==true{"Loading"}else{"Success"},"url":status["url"],"title":status["title"].as_str().unwrap_or("").chars().take(512).collect::<String>()},"canGoBack":index>0,"canGoForward":history["entries"].as_array().is_some_and(|items|index+1<items.len()),"runtime":"server","headless":!self.visible,"updatedAt":now()});
        if let Ok(page) = self.page.try_lock() {
            result["viewport"] = page.setting.clone();
            result["colorScheme"] = json!(page.scheme);
            result["updatedAt"] = json!(page.updated);
        }
        Ok(result)
    }

    fn call(
        &self,
        id: &str,
        name: &str,
        args: &Value,
        directory: &Path,
        full_access: bool,
    ) -> Result<Value> {
        match name {
            "preview_status" => return self.status(id),
            "preview_dialog" => {
                if args["authChallengeId"].is_string() {
                    return Err(Error::invalid("No matching authentication challenge"));
                }
                command!(
                    self.tab,
                    "Page.handleJavaScriptDialog",
                    json!({"accept":args["accept"],"promptText":args["promptText"].as_str().unwrap_or("")})
                )?;
                return self.status(id);
            }
            _ => {}
        }
        let mut page = self.page.lock().map_err(failed)?;
        let started = now();
        let result = page.call(id, name, args, directory, full_access);
        if !matches!(name, "preview_snapshot" | "preview_wait_for") {
            page.updated = now();
            let entry = json!({"id":Uuid::new_v4(),"action":args["action"].as_str().unwrap_or(name),"status":if result.is_ok(){"succeeded"}else{"failed"},"startedAt":started,"completedAt":page.updated});
            push(&mut page.actions, entry);
        }
        result
    }
}

#[derive(Default)]
struct ThreadTabs {
    current: Option<String>,
    tabs: BTreeMap<String, Arc<Session>>,
    revision: u64,
}

pub struct PreviewCleanup(Vec<Arc<Session>>);

impl PreviewCleanup {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn close(self) {
        for session in self.0 {
            let _ = session.tab.close(false);
        }
    }
}

pub struct Previews {
    epoch: Uuid,
    threads: Mutex<BTreeMap<String, ThreadTabs>>,
}
impl Default for Previews {
    fn default() -> Self {
        Self {
            epoch: Uuid::new_v4(),
            threads: Default::default(),
        }
    }
}
impl Previews {
    pub fn take_stale(&self, mut keep_thread: impl FnMut(&str) -> bool) -> PreviewCleanup {
        let Ok(mut threads) = self.threads.lock() else {
            return PreviewCleanup(Vec::new());
        };
        let stale_ids: Vec<String> = threads
            .keys()
            .filter(|id| !keep_thread(id))
            .cloned()
            .collect();
        let mut sessions = Vec::new();
        for id in stale_ids {
            if let Some(state) = threads.remove(&id) {
                sessions.extend(state.tabs.into_values());
            }
        }
        PreviewCleanup(sessions)
    }

    pub fn shutdown(&self) {
        self.take_stale(|_| false).close();
    }
    pub fn call(
        &self,
        thread: &str,
        name: &str,
        args: &Value,
        directory: &Path,
        full_access: bool,
    ) -> Result<Value> {
        let mut threads = self.threads.lock().map_err(failed)?;
        let state = threads.entry(thread.into()).or_default();
        let explicit = args["tabId"].as_str();
        let id = explicit
            .map(str::to_owned)
            .or_else(|| state.current.clone());
        if explicit.is_some_and(|id| !state.tabs.contains_key(id)) {
            return Err(Error::invalid("Unknown tab in this thread"));
        }
        if name == "ice_preview_list" {
            let start = args["cursor"].as_u64().unwrap_or(0) as usize;
            let limit = args["limit"].as_u64().unwrap_or(20) as usize;
            let page: Vec<_> = state
                .tabs
                .iter()
                .skip(start)
                .take(limit)
                .map(|(id, tab)| (id.clone(), tab.clone()))
                .collect();
            let end = start.saturating_add(page.len());
            let next = (end < state.tabs.len()).then_some(end);
            let revision = state.revision;
            drop(threads);
            let sessions = page
                .into_iter()
                .map(|(id, session)| session.list(&id, thread))
                .collect::<Result<Vec<_>>>()?;
            return Ok(
                json!({"sessions":sessions,"serverEpoch":self.epoch,"revision":revision,"nextCursor":next}),
            );
        }
        if name == "preview_status" && id.is_none() {
            let available = headless_chrome::browser::default_executable().is_ok();
            return Ok(
                json!({"available":available,"visible":false,"tabId":null,"url":null,"title":null,"loading":false}),
            );
        }
        if name == "preview_open" {
            let url = page::url(args)?;
            if args["profileId"].as_str().is_some_and(|id| id != "default") {
                return Err(Error::invalid("Unknown preview profile"));
            }
            let selected = id
                .filter(|_| args["reuseExistingTab"] != false)
                .and_then(|id| state.tabs.get(&id).cloned().map(|tab| (id, tab)));
            drop(threads);
            let reused = selected.is_some();
            let (id, session) = match selected {
                Some(pair) => pair,
                None => {
                    let visible = args["open"]
                        .as_bool()
                        .or(args["show"].as_bool())
                        .unwrap_or_else(|| {
                            !cfg!(target_os = "linux")
                                || std::env::var_os("DISPLAY").is_some()
                                || std::env::var_os("WAYLAND_DISPLAY").is_some()
                        });
                    (Uuid::new_v4().to_string(), Arc::new(Session::new(visible)?))
                }
            };
            if let Some(url) = url {
                session.page.lock().map_err(failed)?.navigate(&url, args)?
            }
            let status = session.status(&id)?;
            let mut threads = self.threads.lock().map_err(failed)?;
            let state = threads.entry(thread.into()).or_default();
            if reused && !state.tabs.contains_key(&id) {
                return Err(Error::invalid("The tab was closed during navigation"));
            }
            state.current = Some(id.clone());
            state.tabs.insert(id, session);
            state.revision += 1;
            return Ok(status);
        }
        let id = id.ok_or_else(|| Error::invalid("Open a preview tab first"))?;
        if name == "ice_preview_close" {
            let removed = state.tabs.remove(&id);
            if state.current.as_ref() == Some(&id) {
                state.current = state.tabs.keys().next_back().cloned();
            }
            state.revision += 1;
            drop(threads);
            if let Some(session) = removed {
                session.tab.close(false).map_err(failed)?;
            }
            return Ok(json!({}));
        }
        let session = state
            .tabs
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::invalid("Tab closed"))?;
        if !matches!(
            name,
            "preview_status" | "preview_snapshot" | "preview_wait_for"
        ) {
            state.revision += 1;
        }
        drop(threads);
        session.call(&id, name, args, directory, full_access)
    }
}
