use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    time::{Duration, Instant},
};

use ice::orchestration::{ReviewGuideRecord, RunStatus, Thread, Workspace};
use iced_runtime::Task;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;
use uuid::Uuid;

use ice_desktop_i18n as i18n;

#[cfg(windows)]
#[path = "notifications/windows.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "notifications/linux.rs"]
mod platform;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    #[default]
    Off,
    Notifications,
    Sound,
    NotificationsAndSound,
}
impl Mode {
    pub const ALL: [Self; 4] = [
        Self::Off,
        Self::Notifications,
        Self::Sound,
        Self::NotificationsAndSound,
    ];
    fn alerts(self) -> bool {
        matches!(self, Self::Notifications | Self::NotificationsAndSound)
    }
    fn sound(self) -> bool {
        matches!(self, Self::Sound | Self::NotificationsAndSound)
    }
}
impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let t = i18n::updates();
        f.write_str(match self {
            Self::Off => t.notif_mode_off,
            Self::Notifications => t.notif_mode_alerts,
            Self::Sound => t.notif_mode_sound,
            Self::NotificationsAndSound => t.notif_mode_both,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Approval,
    Input,
    Guest,
    Limited,
    Failed,
    Completed,
    GuideReady,
    GuideFailed,
}
impl Kind {
    fn title(self) -> &'static str {
        let t = i18n::updates();
        match self {
            Self::Approval => t.notif_approval,
            Self::Input => t.notif_input,
            Self::Guest => t.notif_guest,
            Self::Limited => t.notif_limited,
            Self::Failed => t.notif_failed,
            Self::Completed => t.notif_completed,
            Self::GuideReady => t.notif_guide_ready,
            Self::GuideFailed => t.notif_guide_failed,
        }
    }
    fn completion(self) -> bool {
        matches!(self, Self::Completed | Self::GuideReady)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Thread(Option<u64>, String),
    Guide(Option<u64>, String),
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signal {
    kind: Kind,
    id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestKind {
    Approval,
    SubagentApproval(String),
    SideChatApproval,
    Input,
}

impl RequestKind {
    pub fn approval(thread: &str, listed: &str, side_chat: bool) -> Self {
        if listed == thread {
            Self::Approval
        } else if side_chat {
            Self::SideChatApproval
        } else {
            Self::SubagentApproval(thread.to_owned())
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Observation {
    title: String,
    parent: Option<String>,
    side_chat: bool,
    signal: Option<Signal>,
    active_since: Option<time::OffsetDateTime>,
    archived: bool,
    wake: bool,
    quiet_completion: bool,
}
fn signal(kind: Kind, id: impl ToString) -> Option<Signal> {
    Some(Signal {
        kind,
        id: id.to_string(),
    })
}
fn request(value: &Value) -> Option<Signal> {
    let kind = match value["kind"].as_str()? {
        "user_input" => Kind::Input,
        "command" | "file-change" | "file-read" | "permission" | "mcp-elicitation"
        | "dynamic_tool_call" => Kind::Approval,
        _ => return None,
    };
    signal(kind, value["id"].as_str()?)
}
fn snoozed(until: Option<&str>, completed: Option<&str>) -> bool {
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    let parse = |s: &str| OffsetDateTime::parse(s, &Rfc3339).ok();
    until.and_then(parse).is_some_and(|end| {
        end > OffsetDateTime::now_utc() || completed.and_then(parse).is_some_and(|at| at < end)
    })
}
impl Observation {
    pub fn nested(&self) -> bool {
        self.parent.is_some()
    }

    pub fn active_since(&self) -> Option<time::OffsetDateTime> {
        self.active_since
    }

    /// A remote shell can report a request without exposing the thread's messages.
    pub fn pending_request<'a>(&'a self, thread: &'a str) -> Option<(&'a str, RequestKind)> {
        if self.archived {
            return None;
        }
        let listed = self.parent.as_deref().unwrap_or(thread);
        let kind = match self.signal.as_ref()?.kind {
            Kind::Approval => RequestKind::approval(thread, listed, self.side_chat),
            Kind::Input => RequestKind::Input,
            _ => return None,
        };
        Some((listed, kind))
    }

    fn local(t: &Thread) -> Self {
        let latest = t.local_runs().last();
        let parent = t
            .side_chat
            .as_ref()
            .map(|s| s.parent_id.clone())
            .or_else(|| {
                t.metadata
                    .delegated_task
                    .and(t.metadata.parent_thread.clone())
            });
        let next = latest.and_then(|r| {
            if let Some(req) = r.pending_runtime_request() {
                return request(&req);
            }
            match r.status {
                RunStatus::Completed => signal(Kind::Completed, r.id),
                RunStatus::Failed => signal(
                    if r.usage_limit_failure() {
                        Kind::Limited
                    } else {
                        Kind::Failed
                    },
                    r.id,
                ),
                _ => None,
            }
        });
        Self {
            title: t.title.clone(),
            parent,
            side_chat: t.is_side_chat(),
            signal: next,
            active_since: None,
            archived: t.metadata.archived_at.is_some(),
            wake: false,
            quiet_completion: latest.is_some_and(|run| run.stop_requested)
                || snoozed(
                    t.metadata.snoozed_until.as_deref(),
                    latest.and_then(|r| r.completed_at.as_deref()),
                ),
        }
    }
    pub fn shell(t: &Value) -> Self {
        let lineage = &t["lineage"];
        let parent = (lineage["sideChat"] == true || lineage["relationshipToParent"] == "subagent")
            .then(|| lineage["parentThreadId"].as_str())
            .flatten()
            .map(str::to_owned);
        let id = t["latestRunId"].as_str().unwrap_or_default();
        let wake = t["latestRunBackgroundWake"] == true;
        let held = t["pendingBackgroundTasks"].as_array().is_some_and(|tasks| {
            tasks.iter().any(|v| {
                v["awaited"] == true
                    || matches!(v["kind"].as_str(), Some("subagent" | "background_task"))
                    || (wake
                        && v["kind"] == "monitor"
                        && !v["taskId"]
                            .as_str()
                            .is_some_and(|id| id.starts_with("pull-request-watch:")))
            })
        });
        let next = request(&t["pendingRuntimeRequest"]).or_else(|| {
            if t["pendingGuestMessageCount"].as_u64().unwrap_or_default() > 0 {
                return signal(Kind::Guest, id);
            }
            match t["status"].as_str()? {
                "completed" if !held => signal(Kind::Completed, id),
                "failed" => signal(
                    if t["lastErrorClass"] == "usage_limit" {
                        Kind::Limited
                    } else {
                        Kind::Failed
                    },
                    id,
                ),
                _ => None,
            }
        });
        Self {
            title: t["title"].as_str().unwrap_or_default().into(),
            parent,
            active_since: t["activeRunId"].as_str().and_then(|_| {
                ["latestRunStartedAt", "latestRunRequestedAt", "updatedAt"]
                    .iter()
                    .find_map(|key| {
                        time::OffsetDateTime::parse(
                            t[*key].as_str()?,
                            &time::format_description::well_known::Rfc3339,
                        )
                        .ok()
                    })
            }),
            side_chat: lineage["sideChat"] == true,
            signal: next,
            archived: !t["archivedAt"].is_null(),
            wake,
            quiet_completion: t["latestRunStopRequested"] == true
                || snoozed(
                    t["snoozedUntil"].as_str(),
                    t["latestRunCompletedAt"].as_str(),
                ),
        }
    }
}

#[derive(Default)]
struct Previous {
    signal: Option<Signal>,
    requests: BTreeSet<(Kind, String)>,
    completed_run: Option<String>,
}
#[derive(Clone, Debug)]
pub enum Event {
    Finished(Target, Uuid, Result<bool, String>),
    Release(Target, Uuid, String),
    CloseGuide,
    GuideLoaded(u64, String, Result<ReviewGuideRecord, String>),
}
#[derive(Default)]
pub struct Notifications {
    pub focused: bool,
    pub guide: Option<(String, ReviewGuideRecord)>,
    previous: BTreeMap<Target, Previous>,
    active: BTreeMap<Target, (Uuid, oneshot::Sender<()>)>,
    delayed: BTreeMap<Target, Uuid>,
    guides: BTreeSet<Target>,
    sounds: [Option<Instant>; 2],
}
impl Notifications {
    pub fn clear(&mut self) {
        self.active.clear();
    }
    pub fn retain_remotes(&mut self, connected: impl Fn(u64) -> bool) {
        let keep = |key: &Target| match key {
            Target::Thread(Some(g), _) | Target::Guide(Some(g), _) => connected(*g),
            _ => true,
        };
        self.previous.retain(|k, _| keep(k));
        self.active.retain(|k, _| keep(k));
        self.delayed.retain(|k, _| keep(k));
        self.guides.retain(keep);
    }
    pub fn local(&mut self, workspace: &Workspace, mode: Mode) -> Task<Event> {
        let threads = workspace
            .threads
            .summaries()
            .map(|t| (t.id.clone(), Observation::local(t)))
            .collect();
        Task::batch([
            self.observe(None, threads, mode),
            self.review_guides(None, &workspace.pull_request_guides, mode),
        ])
    }
    pub fn review_guides(
        &mut self,
        env: Option<u64>,
        records: &BTreeMap<String, ReviewGuideRecord>,
        mode: Mode,
    ) -> Task<Event> {
        let mut tasks = Vec::new();
        for (key, record) in records {
            let target = Target::Guide(env, key.clone());
            if record.generation.is_some() {
                self.guides.insert(target);
            } else if self.guides.remove(&target) {
                let kind = if record.run.as_ref().is_some_and(|r| r["_tag"] == "Failed") {
                    Kind::GuideFailed
                } else if record.guide.is_some() {
                    Kind::GuideReady
                } else {
                    continue;
                };
                tasks.push(self.present(target, kind, key.clone(), mode));
            }
        }
        self.guides.retain(
            |k| !matches!(k,Target::Guide(scope,key) if *scope==env && !records.contains_key(key)),
        );
        Task::batch(tasks)
    }
    pub fn observe(
        &mut self,
        env: Option<u64>,
        mut threads: BTreeMap<String, Observation>,
        mode: Mode,
    ) -> Task<Event> {
        let children = threads
            .extract_if(.., |_, t| t.parent.is_some())
            .map(|(_, t)| t)
            .collect::<Vec<_>>();
        for child in children {
            if !child.archived
                && let Some(s) = child.signal
                && matches!(s.kind, Kind::Input | Kind::Approval)
                && let Some(p) = child.parent.and_then(|id| threads.get_mut(&id))
                && p.signal.as_ref().is_none_or(|old| old.kind > s.kind)
            {
                p.signal = Some(s)
            }
        }
        let keep = |k: &Target| !matches!(k,Target::Thread(scope,id) if *scope==env && !threads.get(id).is_some_and(|t|!t.archived));
        self.previous.retain(|k, _| keep(k));
        self.active.retain(|k, _| keep(k));
        self.delayed.retain(|k, _| keep(k));
        let mut tasks = Vec::new();
        for (id, t) in threads.into_iter().filter(|(_, t)| !t.archived) {
            let key = Target::Thread(env, id);
            let first = !self.previous.contains_key(&key);
            let prev = self.previous.entry(key.clone()).or_default();
            if t.quiet_completion
                && let Some(s) = t.signal.as_ref().filter(|s| s.kind == Kind::Completed)
            {
                self.delayed.remove(&key);
                prev.completed_run = Some(s.id.clone());
            }
            if prev.signal == t.signal {
                continue;
            }
            self.delayed.remove(&key);
            prev.signal = t.signal.clone();
            let attention = t
                .signal
                .as_ref()
                .filter(|s| matches!(s.kind, Kind::Input | Kind::Approval));
            if let Some(s) = attention {
                if !prev.requests.insert((s.kind, s.id.clone())) {
                    continue;
                }
            } else {
                prev.requests.clear()
            }
            if let Some(completion) = t.signal.as_ref().filter(|s| s.kind == Kind::Completed) {
                if prev.completed_run.as_ref() == Some(&completion.id) {
                    continue;
                }
                // A background wake is still provisional until its grace timer fires.
                if first || !t.wake {
                    prev.completed_run = Some(completion.id.clone());
                }
            }
            let Some(s) = t.signal.filter(|_| !first) else {
                continue;
            };
            if s.kind == Kind::Completed && t.wake {
                let token = Uuid::new_v4();
                self.delayed.insert(key.clone(), token);
                tasks.push(Task::perform(
                    async { tokio::time::sleep(Duration::from_secs(5)).await },
                    move |_| Event::Release(key, token, t.title),
                ));
            } else {
                tasks.push(self.present(key, s.kind, t.title, mode))
            }
        }
        Task::batch(tasks)
    }
    pub fn release(&mut self, key: Target, id: Uuid, title: String, mode: Mode) -> Task<Event> {
        if self.delayed.get(&key) != Some(&id) {
            return Task::none();
        }
        self.delayed.remove(&key);
        if let Some(previous) = self.previous.get_mut(&key) {
            previous.completed_run = previous.signal.as_ref().map(|s| s.id.clone());
        }
        self.present(key, Kind::Completed, title, mode)
    }
    pub fn finished(&mut self, key: &Target, id: Uuid) {
        if self.active.get(key).is_some_and(|(token, _)| *token == id) {
            self.active.remove(key);
        }
    }
    fn present(&mut self, key: Target, kind: Kind, body: String, mode: Mode) -> Task<Event> {
        let mut tasks = Vec::new();
        if mode.sound() {
            let slot = &mut self.sounds[usize::from(kind.completion())];
            if slot.is_none_or(|time| time.elapsed() > Duration::from_millis(750)) {
                *slot = Some(Instant::now());
                tasks.push(Task::future(platform::sound(kind.completion())).discard());
            }
        }
        if !self.focused && mode.alerts() {
            let token = Uuid::new_v4();
            let (cancel, rx) = oneshot::channel();
            self.active.insert(key.clone(), (token, cancel));
            // Hide can run after the next toast is shown. Give each delivery its own OS tag.
            let tag = token.simple().to_string()[..16].to_owned();
            let title = kind.title();
            tasks.push(Task::perform(
                async move {
                    platform::show(title, &body, &tag, kind == Kind::Completed, rx)
                        .await
                        .map_err(|e| e.to_string())
                },
                move |result| Event::Finished(key, token, result),
            ));
        }
        Task::batch(tasks)
    }
}
fn audio(completion: bool) -> &'static [u8] {
    if completion {
        include_bytes!("../../../assets/notifications/completion.wav")
    } else {
        include_bytes!("../../../assets/notifications/input.wav")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn background_alerts_follow_changes_and_route_child_requests_to_the_parent() {
        let mut watcher = Notifications::default();
        let key = Target::Thread(None, "t".into());
        let mut header =
            json!({"id":"t","title":"Thread","status":"completed","latestRunId":"previous"});
        let update = |watcher: &mut Notifications, header: &Value, child: Option<Value>| {
            let mut threads = BTreeMap::from([("t".into(), Observation::shell(header))]);
            if let Some(child) = child {
                threads.insert("child".into(), Observation::shell(&child));
            }
            let _ = watcher.observe(None, threads, Mode::Notifications);
        };
        update(&mut watcher, &header, None);
        assert!(watcher.active.is_empty());
        header["status"] = json!("running");
        update(&mut watcher, &header, None);
        let mut child = json!({"lineage":{"relationshipToParent":"subagent","parentThreadId":"t"},"pendingRuntimeRequest":{"kind":"command","id":"a"}});
        assert_eq!(
            Observation::shell(&child).pending_request("child"),
            Some(("t", RequestKind::SubagentApproval("child".into())))
        );
        update(&mut watcher, &header, Some(child.clone()));
        let first = watcher.active[&key].0;
        update(&mut watcher, &header, Some(child.clone()));
        assert_eq!(watcher.active[&key].0, first);
        child["pendingRuntimeRequest"] = json!({"kind":"user_input","id":"b"});
        assert_eq!(
            Observation::shell(&child).pending_request("child"),
            Some(("t", RequestKind::Input))
        );
        update(&mut watcher, &header, Some(child));
        assert_ne!(watcher.active[&key].0, first);
        assert_eq!(watcher.active.len(), 1);
        for (state, expected) in [
            (
                json!({"status":"running","pendingGuestMessageCount":1}),
                Kind::Guest,
            ),
            (
                json!({"status":"failed","lastErrorClass":"usage_limit"}),
                Kind::Limited,
            ),
            (json!({"status":"failed"}), Kind::Failed),
            (json!({"status":"completed"}), Kind::Completed),
        ] {
            let prev = watcher.active[&key].0;
            update(&mut watcher, &state, None);
            assert_eq!(
                watcher.previous[&key].signal.as_ref().map(|s| s.kind),
                Some(expected)
            );
            assert_ne!(watcher.active[&key].0, prev);
        }
        watcher.focused = true;
        watcher.clear();
        update(&mut watcher, &header, None);
        update(&mut watcher, &json!({"status":"failed"}), None);
        assert!(watcher.active.is_empty());
    }

    #[test]
    fn stopped_and_snoozed_runs_stay_quiet_and_new_work_cancels_the_wake_timer() {
        let mut watcher = Notifications::default();
        let key = Target::Thread(Some(1), "t".into());
        let update = |watcher: &mut Notifications, row: Value| {
            let threads = BTreeMap::from([("t".into(), Observation::shell(&row))]);
            let _ = watcher.observe(Some(1), threads, Mode::Notifications);
        };
        update(&mut watcher, json!({"status":"running"}));
        update(
            &mut watcher,
            json!({"status":"completed","latestRunId":"stop","latestRunStopRequested":true}),
        );
        update(
            &mut watcher,
            json!({"status":"completed","latestRunId":"stop"}),
        );
        update(
            &mut watcher,
            json!({"status":"completed","latestRunId":"quiet","snoozedUntil":"2099-01-01T00:00:00Z"}),
        );
        update(
            &mut watcher,
            json!({"status":"completed","latestRunId":"quiet"}),
        );
        assert!(watcher.active.is_empty());

        let wake =
            json!({"status":"completed","latestRunId":"wake","latestRunBackgroundWake":true});
        let mut held = wake.clone();
        held["pendingBackgroundTasks"] = json!([{"kind":"monitor","taskId":"build"}]);
        update(&mut watcher, held);
        assert!(watcher.delayed.is_empty());
        update(&mut watcher, wake);
        let timer = watcher.delayed[&key];
        update(
            &mut watcher,
            json!({"status":"running","latestRunId":"final"}),
        );
        let _ = watcher.release(key, timer, "Thread".into(), Mode::Notifications);
        assert!(watcher.active.is_empty());
    }

    #[test]
    fn guide_notifications_require_an_observed_generation() {
        use ice::orchestration::ReviewGuideRecord;
        let mut workspace = Workspace::default();
        let id = "github.com/example/repo#2";
        let key = Target::Guide(None, id.into());
        let mut watcher = Notifications::default();
        workspace.pull_request_guides.insert(
            id.into(),
            ReviewGuideRecord {
                generation: None,
                run: None,
                guide: Some(json!({})),
            },
        );
        let _ = watcher.local(&workspace, Mode::Notifications);
        assert!(watcher.active.is_empty());
        for failed in [false, true] {
            if let Some(guide) = workspace.pull_request_guides.get_mut(id) {
                guide.generation = Some(Uuid::new_v4())
            }
            let _ = watcher.local(&workspace, Mode::Notifications);
            if let Some(guide) = workspace.pull_request_guides.get_mut(id) {
                guide.generation = None;
                guide.run = failed.then(|| json!({"_tag":"Failed"}))
            }
            let _ = watcher.local(&workspace, Mode::Notifications);
            assert!(watcher.active.contains_key(&key));
            watcher.clear();
        }
    }
}
