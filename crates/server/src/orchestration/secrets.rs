//! Secret answers stay in private files. Workspace records contain only card metadata.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::Weak,
};

use ice::orchestration::{SecretDelivery, SecretRequest, SecretStatus};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::*;

#[cfg(windows)]
mod windows;

const MAX_VALUE_BYTES: usize = 256 * 1024;
const TTL: Duration = Duration::from_secs(24 * 60 * 60);

pub use ice::client::SecretAnswer;

pub(crate) struct SecretStore(PathBuf);

#[derive(Deserialize, Serialize)]
struct Reference {
    project_id: String,
    value: String,
}

impl SecretStore {
    pub(crate) fn mcp_database(&self) -> PathBuf {
        self.0.join("mcp-servers.sqlite")
    }
    pub(crate) fn peer_links_database(&self) -> PathBuf {
        self.0.join("peer-links.sqlite")
    }
    pub(crate) fn open(userdata: &Path) -> io::Result<Self> {
        let path = userdata.join("secrets");
        #[cfg(unix)]
        let created = {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path)
        };
        #[cfg(not(unix))]
        let created = fs::create_dir(&path);
        if let Err(error) = created
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_dir() || is_link(&metadata) {
            return Err(invalid(
                "The private secret directory is not a regular directory.",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        }
        #[cfg(windows)]
        windows::protect_directory(&path)?;
        Ok(Self(path))
    }

    pub(crate) fn save_provider_values(
        &self,
        values: &BTreeMap<String, String>,
    ) -> io::Result<Uuid> {
        let id = Uuid::new_v4();
        self.write(&self.0.join(format!("provider-{id}")), |file| {
            serde_json::to_writer(file, values).map_err(io::Error::other)
        })?;
        Ok(id)
    }

    pub(crate) fn provider_file(&self, id: Uuid) -> io::Result<File> {
        File::open(self.0.join(format!("provider-{id}")))
    }

    pub(crate) fn remove_provider_values(&self, id: Uuid) {
        let _ = fs::remove_file(self.0.join(format!("provider-{id}")));
    }

    fn id(&self, kind: &str, request: Uuid, field: &str) -> io::Result<String> {
        let key_path = self.0.join("request-key");
        let key = match fs::read(&key_path) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let mut bytes = [0; 32];
                SystemRandom::new()
                    .fill(&mut bytes)
                    .map_err(|_| io::Error::other("Could not initialize the secret store"))?;
                match self.write(&key_path, |file| file.write_all(&bytes)) {
                    Ok(()) => bytes.to_vec(),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        fs::read(&key_path)?
                    }
                    Err(error) => return Err(error),
                }
            }
            Err(error) => return Err(error),
        };
        if key.len() != 32 {
            return Err(io::Error::other("Invalid secret store key"));
        }
        let key = hmac::Key::new(hmac::HMAC_SHA256, &key);
        let tag = hmac::sign(&key, format!("{kind}:{request}:{field}").as_bytes());
        let bytes = tag.as_ref()[..16].try_into().expect("16 bytes");
        Ok(Uuid::from_bytes(bytes).simple().to_string())
    }

    fn expiry(path: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if is_link(&metadata)
            || !metadata.is_file()
            || metadata.modified()?.elapsed().unwrap_or_default() >= TTL
        {
            return Err(invalid("The secret expired or is unavailable."));
        }
        Ok(())
    }

    fn write(
        &self,
        path: &Path,
        write: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut temp = tempfile::Builder::new()
            .prefix("pending-")
            .tempfile_in(&self.0)?;
        write(temp.as_file_mut())?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path).map_err(|error| error.error)?;
        Ok(())
    }

    fn delivery_path(&self, kind: &str, id: Uuid, field: &str) -> io::Result<PathBuf> {
        let key = self.id(kind, id, field)?;
        Ok(self.0.join(format!("{kind}-{key}")))
    }

    fn save_pasted(&self, id: Uuid, value: &str) -> io::Result<PathBuf> {
        let path = self.delivery_path("file", id, "pasted")?;
        match self.write(&path, |file| file.write_all(value.as_bytes())) {
            Ok(()) => Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Self::expiry(&path)?;
                Ok(path)
            }
            Err(error) => Err(error),
        }
    }

    fn save_reply(
        &self,
        project_id: &str,
        request: &SecretRequest,
        values: BTreeMap<String, String>,
        created: &mut Vec<PathBuf>,
    ) -> io::Result<()> {
        for (field, value) in values {
            let path = match request.delivery {
                SecretDelivery::File => {
                    let path = self.delivery_path("file", request.id, &field)?;
                    self.write(&path, |file| file.write_all(value.as_bytes()))?;
                    path
                }
                SecretDelivery::SecretRef => {
                    let path = self.delivery_path("ref", request.id, "")?;
                    let record = Reference {
                        project_id: project_id.to_owned(),
                        value,
                    };
                    self.write(&path, |file| {
                        serde_json::to_writer(file, &record).map_err(io::Error::from)
                    })?;
                    path
                }
            };
            created.push(path);
        }
        Ok(())
    }

    fn saved_result(&self, request: &SecretRequest) -> io::Result<Value> {
        match (request.delivery, &request.fields) {
            (SecretDelivery::File, Some(fields)) => {
                let mut files = BTreeMap::new();
                for field in fields {
                    let path = self.delivery_path("file", request.id, &field.name)?;
                    Self::expiry(&path)?;
                    files.insert(&field.name, path);
                }
                Ok(json!({"status":"saved","files":files}))
            }
            (SecretDelivery::File, None) => {
                let path = self.delivery_path("file", request.id, "")?;
                Self::expiry(&path)?;
                Ok(json!({"status":"saved","file":path}))
            }
            (SecretDelivery::SecretRef, _) => {
                let key = self.id("ref", request.id, "")?;
                Self::expiry(&self.0.join(format!("ref-{key}")))?;
                Ok(json!({"status":"saved","secretRef":format!("secret-ref:{key}")}))
            }
        }
    }

    pub(crate) fn read_reference(
        &self,
        reference: &str,
        project_id: &str,
    ) -> io::Result<(String, PathBuf)> {
        let id = reference
            .strip_prefix("secret-ref:")
            .filter(|id| {
                id.len() == 32
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
            .ok_or_else(|| invalid("The secretRef is invalid."))?;
        let path = self.0.join(format!("ref-{id}"));
        Self::expiry(&path).map_err(|_| invalid("The secretRef expired or is unavailable."))?;
        let record: Reference = serde_json::from_reader(File::open(&path)?.take(2 * 1024 * 1024))?;
        if record.project_id != project_id {
            return Err(invalid("The secretRef is unavailable in this project."));
        }
        Ok((record.value, path))
    }

    pub(crate) fn save_signing_key(&self, id: Uuid, value: &str) -> io::Result<PathBuf> {
        let path = self.signing_key(id);
        self.write(&path, |file| file.write_all(value.as_bytes()))?;
        Ok(path)
    }

    pub(crate) fn signing_key(&self, id: Uuid) -> PathBuf {
        self.0.join(format!("webhook-{id}"))
    }

    fn prune(userdata: &Path, workspace: &Workspace) -> io::Result<()> {
        let dir = userdata.join("secrets");
        let metadata = fs::symlink_metadata(&dir)?;
        if !metadata.is_dir() || is_link(&metadata) {
            return Err(invalid(
                "The private secret directory is not a regular directory.",
            ));
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let expired = ["file-", "ref-", "pending-", "lease-"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
                && Self::expiry(&entry.path()).is_err();
            let orphaned = name
                .strip_prefix("webhook-")
                .and_then(|id| Uuid::parse_str(id).ok())
                .is_some_and(|id| {
                    !workspace
                        .scheduled_tasks
                        .values()
                        .any(|task| task.webhook_signing_key == Some(id))
                });
            if expired || orphaned {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
    }
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

struct Waiter {
    service: Weak<Orchestration>,
    thread: String,
    run: Uuid,
    id: Uuid,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let Some(service) = self.service.upgrade() else {
            return;
        };
        let Ok(mut store) = service.lock() else {
            return;
        };
        if let Some(waiters) = store.secret_waiters.get_mut(&self.id) {
            *waiters -= 1;
            if *waiters != 0 {
                return;
            }
            store.secret_waiters.remove(&self.id);
        }
        service.close_secret_card(&mut store, &self.thread, self.run, self.id);
    }
}

impl Orchestration {
    fn close_secret_card(&self, store: &mut Store, thread: &str, run: Uuid, id: Uuid) {
        let Some((index, request)) = store
            .workspace
            .threads
            .get(thread)
            .and_then(|thread| thread.runs.iter().find(|entry| entry.id == run))
            .and_then(|run| {
                run.secret_requests
                    .iter()
                    .enumerate()
                    .find(|(_, request)| request.id == id)
            })
        else {
            return;
        };
        if request.status != SecretStatus::Pending {
            return;
        }
        let mut draft = store.workspace.clone();
        let Ok(thread) = draft.thread_mut(thread) else {
            return;
        };
        let Some(entry) = thread.runs.iter_mut().find(|entry| entry.id == run) else {
            return;
        };
        entry.secret_requests[index].status = SecretStatus::Cancelled;
        if let Some(active) = store.active.get_mut(&run) {
            active.progress.mark("secret_closed");
        }
        draft.sequence = store.workspace.sequence + 1;
        if let Err(error) = store.database.save(&draft) {
            tracing::warn!(kind = ?error.kind(), "could not persist the closed secret request");
        }
        self.publish(store, draft);
    }

    pub(super) fn start_secret_cleanup(self: &Arc<Self>) {
        let service = Arc::downgrade(self);
        self.runtime.spawn(async move {
            let mut timer = tokio::time::interval(Duration::from_secs(3600));
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                timer.tick().await;
                let Some(service) = service.upgrade() else {
                    break;
                };
                let Ok(store) = service.lock() else {
                    break;
                };
                if store.shutting_down {
                    break;
                }
                let _ = SecretStore::prune(service.userdata(), &store.workspace);
            }
        });
    }

    pub(crate) fn save_pasted_secret(
        &self,
        id: Uuid,
        value: &str,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<PathBuf> {
        if value.is_empty() || value.len() > MAX_VALUE_BYTES {
            return Err(invalid(
                "The pasted secret must be nonempty and at most 256 KiB.",
            ));
        }
        let store = self.lock()?;
        authorize(&store.workspace)?;
        SecretStore::open(self.userdata())?.save_pasted(id, value)
    }

    pub(crate) async fn request_secret(
        self: &Arc<Self>,
        thread: &str,
        run_id: Uuid,
        request: SecretRequest,
        wait: Duration,
        authorize: impl FnOnce(&Workspace) -> io::Result<()>,
    ) -> io::Result<Value> {
        let id = request.id;
        let mut changes = self.subscribe();
        {
            let mut store = self.lock()?;
            authorize(&store.workspace)?;
            let run = active_run(&store.workspace, thread, run_id)?;
            if !run.secret_requests.iter().any(|entry| entry.id == id) {
                let mut draft = store.workspace.clone();
                let run = draft
                    .thread_mut(thread)?
                    .runs
                    .last_mut()
                    .expect("active run");
                run.secret_requests.push(request);
                if let Some(active) = store.active.get_mut(&run_id) {
                    active.progress.advance(run, "secret_requested");
                }
                self.commit(&mut store, draft)?;
            }
            *store.secret_waiters.entry(id).or_default() += 1;
        }
        let _waiter = Waiter {
            service: Arc::downgrade(self),
            thread: thread.to_owned(),
            run: run_id,
            id,
        };
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let result = {
                let mut store = self.lock()?;
                let request = store
                    .workspace
                    .threads
                    .get(thread)
                    .filter(|thread| thread.metadata.archived_at.is_none())
                    .and_then(|thread| thread.runs.iter().find(|run| run.id == run_id))
                    .and_then(|run| run.secret_requests.iter().find(|entry| entry.id == id));
                match request.map(|entry| entry.status) {
                    Some(SecretStatus::Pending) if store.shutting_down => {
                        Some(unsaved("cancelled"))
                    }
                    Some(SecretStatus::Pending) if tokio::time::Instant::now() >= deadline => {
                        if store.secret_waiters.get(&id) == Some(&1) {
                            self.close_secret_card(&mut store, thread, run_id, id);
                        }
                        Some(unsaved("timed_out"))
                    }
                    Some(SecretStatus::Pending) => None,
                    Some(SecretStatus::Saved) => Some(
                        SecretStore::open(self.userdata())?
                            .saved_result(request.expect("saved secret request"))?,
                    ),
                    Some(SecretStatus::Declined) => Some(unsaved("declined")),
                    _ => Some(unsaved("cancelled")),
                }
            };
            if let Some(result) = result {
                return Ok(result);
            }
            if let Ok(result) = tokio::time::timeout_at(deadline, changes.changed()).await {
                result.map_err(io::Error::other)?;
            }
        }
    }

    pub(crate) fn answer_secret(
        &self,
        thread: &str,
        id: Uuid,
        answer: SecretAnswer,
    ) -> io::Result<()> {
        let mut store = self.lock()?;
        let thread_state = store
            .workspace
            .threads
            .get(thread)
            .filter(|thread| thread.metadata.archived_at.is_none())
            .ok_or_else(|| invalid("This secret request no longer exists."))?;
        let run = thread_state
            .runs
            .last()
            .filter(|run| run.status.is_active())
            .ok_or_else(|| invalid("The agent that asked for the secret has stopped."))?;
        let index = run
            .secret_requests
            .iter()
            .position(|entry| entry.id == id)
            .ok_or_else(|| invalid("This secret request no longer exists."))?;
        let request = &run.secret_requests[index];
        let run_id = run.id;
        if request.status != SecretStatus::Pending || !store.secret_waiters.contains_key(&id) {
            return Err(invalid("This secret request is no longer pending."));
        }
        let project_id = thread_state.project_id.clone();
        let request = request.clone();
        let mut created = Vec::new();
        let result = (|| {
            let status = match answer {
                SecretAnswer::Decline => SecretStatus::Declined,
                SecretAnswer::Save(mut values) => {
                    let matches = match &request.fields {
                        Some(fields) => {
                            fields.len() == values.len()
                                && fields.iter().all(|field| values.contains_key(&field.name))
                        }
                        None => values.len() == 1 && values.contains_key(""),
                    };
                    if !matches {
                        return Err(invalid("Provide one value for each field on the card."));
                    }
                    for value in values.values_mut() {
                        let trimmed = value.trim();
                        if trimmed.is_empty()
                            || value.len() > MAX_VALUE_BYTES
                            || trimmed.contains(['\r', '\n'])
                        {
                            return Err(invalid("Each field needs a single nonempty line."));
                        }
                        *value = trimmed.to_owned();
                    }
                    SecretStore::open(self.userdata())?.save_reply(
                        &project_id,
                        &request,
                        values,
                        &mut created,
                    )?;
                    SecretStatus::Saved
                }
            };
            let mut draft = store.workspace.clone();
            draft
                .thread_mut(thread)?
                .runs
                .last_mut()
                .expect("active run")
                .secret_requests[index]
                .status = status;
            self.commit(&mut store, draft)?;
            if let Some(active) = store.active.get_mut(&run_id) {
                active.progress.mark("secret_answered");
            }
            Ok(())
        })();
        if result.is_err() {
            for path in created {
                let _ = fs::remove_file(path);
            }
        }
        result
    }
}

fn active_run<'a>(workspace: &'a Workspace, thread: &str, run: Uuid) -> io::Result<&'a Run> {
    workspace
        .threads
        .get(thread)
        .filter(|thread| thread.metadata.archived_at.is_none())
        .and_then(|thread| thread.runs.last())
        .filter(|current| current.id == run && current.status.is_active())
        .ok_or_else(|| invalid("Asking for a secret requires an active run."))
}

fn unsaved(status: &str) -> Value {
    let note = match status {
        "declined" => {
            "The user declined. Don't ask for it in chat or another way; say what's blocked and go on without it."
        }
        "timed_out" => {
            "No answer in time. Don't ask in chat; ask again with a new clientRequestId only if it is still needed."
        }
        _ => {
            "The card closed with the run. Ask again with a new clientRequestId only if the secret is still needed."
        }
    };
    json!({"status":status,"note":note})
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
