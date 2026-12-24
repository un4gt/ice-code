//! Each watch has a distinct generation. Late events from a replaced connection
//! must never be applied to a different environment with the same host label.
use super::{
    Action, Editor, Message, Settings, SettingsMessage, message,
    remote::{Remote, Snapshot},
};
use iced::Task;
use std::collections::BTreeMap;

pub struct Connection {
    pub remote: Remote,
    pub snapshot: Option<Snapshot>,
    pub online: bool,
    pub managed: bool,
    activate_on_ready: bool,
    watch: iced::task::Handle,
}

#[derive(Default)]
pub(super) struct Connections {
    pub active: Option<u64>,
    pub entries: BTreeMap<u64, Connection>,
    generation: u64,
}

fn subscribe(id: u64, remote: Remote) -> (Task<SettingsMessage>, iced::task::Handle) {
    let (task, handle) = Task::run(remote.watch(), move |result| {
        message(Message::RemoteSnapshot(id, result.map(Box::new)))
    })
    .abortable();
    (task, handle.abort_on_drop())
}

impl Connections {
    pub fn selected(&self) -> Option<&Connection> {
        self.entries.get(&self.active?)
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.selected()?.snapshot.as_ref()
    }

    pub fn remote(&self) -> Option<&Remote> {
        self.selected().filter(|c| c.online).map(|c| &c.remote)
    }
}

impl Editor {
    pub(super) fn attach(&mut self, remote: Remote, managed: bool, activate: bool) -> Action {
        if let Some((&id, connection)) = self
            .connections
            .entries
            .iter_mut()
            .find(|(_, c)| c.remote.same_session(&remote))
        {
            if activate && self.pending.is_empty() {
                if connection.snapshot.is_some() {
                    self.select_environment(Some(id));
                } else {
                    connection.activate_on_ready = true;
                }
            }
            return Action::None;
        }
        self.connections.generation += 1;
        let id = self.connections.generation;
        let (task, watch) = subscribe(id, remote.clone());
        self.connections.entries.insert(
            id,
            Connection {
                remote,
                managed,
                snapshot: None,
                online: false,
                activate_on_ready: activate,
                watch,
            },
        );
        Action::Task(task)
    }

    pub(super) fn remove_connection(&mut self, id: u64) {
        self.connections.entries.remove(&id);
        if self.connections.active == Some(id) {
            self.select_environment(None);
        }
    }

    pub(super) fn receive(
        &mut self,
        id: u64,
        result: Result<Box<Snapshot>, String>,
    ) -> Result<Action, String> {
        let Some(connection) = self.connections.entries.get_mut(&id) else {
            return Ok(Action::None);
        };
        let snapshot = match result {
            Ok(snapshot) => *snapshot,
            Err(error) if connection.snapshot.is_none() && !connection.managed => {
                self.remove_connection(id);
                return Err(error);
            }
            Err(_) => {
                connection.online = false;
                return Ok(Action::Task(Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_secs(5)).await },
                    move |()| message(Message::Reconnect(id)),
                )));
            }
        };
        if let Some(previous) = connection.snapshot.as_ref()
            && snapshot.environment_id != previous.environment_id
        {
            connection.watch.abort();
            connection.online = false;
            return Err("Remote environment identity changed".into());
        }
        let Some(environment) = snapshot.environment_id else {
            self.remove_connection(id);
            return Err("Missing remote environment identity".into());
        };
        let mut activate =
            std::mem::take(&mut connection.activate_on_ready) && self.pending.is_empty();
        connection.online = true;
        connection.snapshot = Some(snapshot);
        let mut target = id;
        if let Some((&other, existing)) =
            self.connections.entries.iter().find(|(key, candidate)| {
                **key != id
                    && candidate.snapshot.as_ref().and_then(|s| s.environment_id)
                        == Some(environment)
            })
        {
            // Preserve a live connection. An offline session may be replaced by a new pairing.
            let obsolete = if existing.online {
                target = other;
                id
            } else {
                other
            };
            activate |= self.connections.active == Some(obsolete);
            self.remove_connection(obsolete);
        }
        if activate && self.connections.active != Some(target) {
            self.select_environment(Some(target));
        } else if self.connections.active == Some(id)
            && let Some(snapshot) = self.connections.snapshot()
        {
            self.antigravity.sync(&snapshot.providers);
        }
        Ok(Action::None)
    }

    pub(super) fn reconnect(&mut self, id: u64) -> Action {
        let Some(c) = self.connections.entries.get_mut(&id).filter(|c| !c.online) else {
            return Action::None;
        };
        let (task, watch) = subscribe(id, c.remote.clone());
        c.watch = watch;
        Action::Task(task)
    }
}

impl Settings {
    pub fn reject_self_pairing(&mut self, generation: u64, local_id: uuid::Uuid) {
        if self
            .connections()
            .get(&generation)
            .and_then(|connection| connection.snapshot.as_ref())
            .and_then(|snapshot| snapshot.environment_id)
            == Some(local_id)
        {
            self.provider_editor.remove_connection(generation);
        }
    }

    pub fn connections(&self) -> &BTreeMap<u64, Connection> {
        &self.provider_editor.connections.entries
    }

    pub fn active_connection(&self) -> Option<u64> {
        self.provider_editor.connections.active
    }

    pub fn select_connection(&mut self, target: Option<u64>) -> bool {
        if self.active_connection() == target {
            return true;
        }
        if target.is_some_and(|id| !self.connections().contains_key(&id))
            || !self.provider_editor.pending.is_empty()
        {
            return false;
        }
        self.provider_editor.select_environment(target);
        true
    }

    #[cfg(windows)]
    pub(crate) fn detach_wsl(&mut self) {
        if let Some((&id, _)) = self.connections().iter().find(|(_, c)| c.managed) {
            self.provider_editor.remove_connection(id);
        }
    }
}
