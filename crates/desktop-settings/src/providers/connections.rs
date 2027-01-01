//! Each watch has a distinct generation. Late events from a replaced connection
//! must never be applied to a different environment with the same host label.
use super::{
    Action, Editor, Message, Settings, SettingsMessage, message,
    remote::{Remote, Snapshot},
};
use ice_desktop_client::remote::SavedConnections;
use iced::Task;
use std::{collections::BTreeMap, io, path::Path, sync::Arc, time::Duration};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) enum Source {
    Manual,
    #[cfg(any(windows, test))]
    Managed,
    Restored(Uuid),
}

pub struct Connection {
    pub remote: Remote,
    pub snapshot: Option<Snapshot>,
    pub online: bool,
    pub managed: bool,
    // A restored session must retain its identity even before the first snapshot.
    environment: Option<Uuid>,
    pub(super) retries: u8,
    pub(super) ssh_error: Option<SshFailure>,
    activate_on_ready: bool,
    watch: iced::task::Handle,
}

pub(super) struct SshFailure {
    pub(super) message: String,
    kind: io::ErrorKind,
    attempts: u64,
}

impl SshFailure {
    // The retry counter stops at the backoff ceiling. Track the whole outage
    // separately, including SSH diagnostics that share ErrorKind::Other.
    fn record(previous: &mut Option<Self>, error: &io::Error) -> bool {
        let kind = error.kind();
        let message = if kind == io::ErrorKind::PermissionDenied {
            super::i18n::providers().ssh_reconnect.to_owned()
        } else {
            error.to_string()
        };
        let attempts = previous.as_ref().map_or(1, |last| last.attempts + 1);
        let changed = previous
            .as_ref()
            .is_none_or(|last| last.kind != kind || last.message != message);
        *previous = Some(Self {
            message,
            kind,
            attempts,
        });
        changed
    }
}

#[derive(Default)]
pub(super) struct Connections {
    pub active: Option<u64>,
    pub entries: BTreeMap<u64, Connection>,
    generation: u64,
    saved: Option<SavedConnections>,
    pub(super) local: Option<Uuid>,
}

fn subscribe(
    id: u64,
    remote: Remote,
    expected: Option<Uuid>,
) -> (Task<SettingsMessage>, iced::task::Handle) {
    if let Some(environment) = expected
        && remote.ssh_target().is_some()
    {
        let (task, handle) = Task::perform(remote.reopen_ssh(environment), move |result| {
            message(Message::TunnelReady(id, result.map_err(Arc::new)))
        })
        .abortable();
        return (task, handle.abort_on_drop());
    }
    watch(id, remote, expected)
}

fn watch(
    id: u64,
    remote: Remote,
    expected: Option<Uuid>,
) -> (Task<SettingsMessage>, iced::task::Handle) {
    let (task, handle) = Task::run(remote.watch_environment(expected), move |result| {
        message(Message::RemoteSnapshot(
            id,
            result.map(Box::new).map_err(Arc::new),
        ))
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
    pub(super) fn tunnel_ready(
        &mut self,
        id: u64,
        result: Result<Remote, Arc<io::Error>>,
    ) -> Result<Action, String> {
        let Some(connection) = self.connections.entries.get_mut(&id) else {
            return Ok(Action::None);
        };
        if connection.online || connection.remote.ssh_target().is_none() {
            return Ok(Action::None);
        }
        let remote = match result {
            Ok(remote) => remote,
            Err(error) => return self.connection_error(id, &error),
        };
        let (task, handle) = watch(id, remote.clone(), connection.environment);
        connection.remote = remote;
        connection.watch = handle;
        Ok(Action::Task(task))
    }

    pub(super) fn attach(&mut self, remote: Remote, source: Source) -> Task<SettingsMessage> {
        let (managed, activate, environment) = match source {
            Source::Manual => (false, true, None),
            #[cfg(any(windows, test))]
            Source::Managed => (true, false, None),
            Source::Restored(id) => (false, false, Some(id)),
        };
        if let Some((&id, connection)) = self.connections.entries.iter_mut().find(|(_, c)| {
            c.remote.same_session(&remote)
                || (environment.is_some() && c.environment == environment)
        }) {
            if activate && self.pending.is_empty() {
                if connection.snapshot.is_some() {
                    self.select_environment(Some(id));
                } else {
                    connection.activate_on_ready = true;
                }
            }
            return Task::none();
        }
        self.connections.generation += 1;
        let id = self.connections.generation;
        let (task, watch) = subscribe(id, remote.clone(), environment);
        self.connections.entries.insert(
            id,
            Connection {
                remote,
                managed,
                environment,
                retries: 0,
                ssh_error: None,
                snapshot: None,
                online: false,
                activate_on_ready: activate,
                watch,
            },
        );
        task
    }

    pub(super) fn disconnect(&mut self, id: u64) -> io::Result<()> {
        let result = self.forget(id);
        self.remove_connection(id);
        result
    }

    fn forget(&self, id: u64) -> io::Result<()> {
        if let Some(connection) = self.connections.entries.get(&id)
            && !connection.managed
            && let Some(environment) = connection.environment
            && let Some(saved) = &self.connections.saved
        {
            saved.forget(environment)?;
        }
        Ok(())
    }

    pub(super) fn remove_connection(&mut self, id: u64) {
        if let Some(connection) = self.connections.entries.remove(&id) {
            connection.remote.close_tunnel();
        }
        if self.connections.active == Some(id) {
            self.select_environment(None);
        }
    }

    fn connection_error(&mut self, id: u64, error: &io::Error) -> Result<Action, String> {
        let Some(connection) = self.connections.entries.get_mut(&id) else {
            return Ok(Action::None);
        };
        connection.online = false;
        if connection.remote.ssh_target().is_some() {
            connection.remote.close_tunnel();
            if SshFailure::record(&mut connection.ssh_error, error) {
                tracing::warn!(
                    environment = ?connection.environment,
                    kind = ?error.kind(),
                    retry = connection.retries,
                    "SSH environment disconnected"
                );
            }
        }
        if !connection.managed {
            if connection.environment.is_none() {
                self.remove_connection(id);
                return Err(error.to_string());
            }
            if error.kind() == io::ErrorKind::PermissionDenied {
                let ssh = connection.remote.ssh_target().is_some();
                // Retain an existing workbench and its unsent draft until a new pairing.
                let forgotten = if connection.snapshot.is_some() {
                    self.forget(id)
                } else {
                    self.disconnect(id)
                };
                forgotten.map_err(|error| error.to_string())?;
                let t = super::i18n::providers();
                return Err(if ssh { t.ssh_reconnect } else { t.pair_again }.into());
            }
        }
        let delay = Duration::from_secs((5 << connection.retries).min(60));
        if !connection.managed {
            connection.retries = (connection.retries + 1).min(4);
        }
        Ok(Action::Task(Task::perform(
            async move { tokio::time::sleep(delay).await },
            move |()| message(Message::Reconnect(id)),
        )))
    }

    pub(super) fn receive(
        &mut self,
        id: u64,
        result: Result<Box<Snapshot>, Arc<io::Error>>,
    ) -> Result<Action, String> {
        let snapshot = match result {
            Ok(snapshot) => *snapshot,
            Err(error) => return self.connection_error(id, &error),
        };
        let Some(connection) = self.connections.entries.get_mut(&id) else {
            return Ok(Action::None);
        };
        if connection.environment.is_some() && snapshot.environment_id != connection.environment {
            connection.watch.abort();
            connection.online = false;
            if connection.managed {
                return Err("Remote environment identity changed".into());
            }
            return self.connection_error(id, &io::ErrorKind::PermissionDenied.into());
        }
        let Some(environment) = snapshot.environment_id else {
            self.remove_connection(id);
            return Err("Missing remote environment identity".into());
        };
        let mut activate =
            std::mem::take(&mut connection.activate_on_ready) && self.pending.is_empty();
        let remember = !connection.managed && connection.environment.is_none();
        let select_ssh = remember && connection.remote.ssh_target().is_some();
        connection.environment = Some(environment);
        connection.retries = 0;
        if let Some(failure) = connection.ssh_error.take() {
            tracing::info!(
                %environment,
                failed_attempts = failure.attempts,
                "SSH environment reconnected"
            );
        }
        connection.online = true;
        connection.snapshot = Some(snapshot);
        let mut target = id;
        if let Some((&other, existing)) = self
            .connections
            .entries
            .iter()
            .find(|(key, candidate)| **key != id && candidate.environment == Some(environment))
        {
            // An explicit SSH connection can replace an earlier direct link.
            // The managed WSL connection retains its own lifecycle.
            let obsolete = if existing.online && (existing.managed || !select_ssh) {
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
        if remember
            && target == id
            && self.connections.local != Some(environment)
            && let Some(saved) = &self.connections.saved
            && let Some(connection) = self.connections.entries.get(&id)
        {
            saved
                .remember(environment, &connection.remote)
                .map_err(|error| {
                    format!(
                        "{} ({error})",
                        super::i18n::providers().save_connection_failed
                    )
                })?;
        }
        Ok(Action::None)
    }

    pub(super) fn reconnect(&mut self, id: u64) -> Action {
        let Some(c) = self.connections.entries.get_mut(&id).filter(|c| !c.online) else {
            return Action::None;
        };
        let (task, watch) = subscribe(
            id,
            c.remote.clone(),
            if c.managed { None } else { c.environment },
        );
        c.watch = watch;
        Action::Task(task)
    }
}

impl Settings {
    pub fn restore_connections(&mut self, userdata: &Path, local: Uuid) -> Task<SettingsMessage> {
        let connections = &mut self.provider_editor.connections;
        if connections.saved.is_some() {
            return Task::none();
        }
        let saved = SavedConnections::new(userdata);
        connections.saved = Some(saved.clone());
        connections.local = Some(local);
        Task::perform(
            ice_desktop_platform::blocking(move || saved.load()),
            |result| message(Message::Restored(result)),
        )
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_warnings_follow_outages_and_changes_in_reason() {
        let mut failure = None;
        let refused = io::Error::other("connection refused");
        assert!(SshFailure::record(&mut failure, &refused));
        for _ in 0..60 {
            assert!(!SshFailure::record(&mut failure, &refused));
        }
        let timeout = io::Error::other("timed out");
        assert!(SshFailure::record(&mut failure, &timeout));
        assert!(SshFailure::record(
            &mut failure,
            &io::Error::new(io::ErrorKind::TimedOut, "timed out")
        ));
        assert_eq!(failure.take().map(|last| last.attempts), Some(63));
        assert!(SshFailure::record(&mut failure, &refused));
    }
}
