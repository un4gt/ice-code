use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Config,
    catalog::ModelId,
    external::ExternalSession,
    rpc::{Rpc, invalid},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct State {
    pub(super) model: Option<ModelId>,
    pub(super) session_id: Uuid,
    pub(super) session_file: Option<PathBuf>,
    is_streaming: bool,
    is_compacting: bool,
    pending_message_count: u64,
}

impl State {
    pub(super) async fn read(rpc: &mut Rpc) -> io::Result<Self> {
        let data = rpc
            .call(json!({"type":"get_state"}))
            .await?
            .data("get_state")?;
        Self::parse(data)
    }

    pub(super) fn parse(data: Value) -> io::Result<Self> {
        serde_json::from_value(data).map_err(|_| invalid("Invalid Pi get_state response"))
    }

    pub(super) fn idle(&self) -> bool {
        !self.is_streaming && !self.is_compacting && self.pending_message_count == 0
    }
}

/// The opaque thread ID stored by Ice. Pi owns the referenced JSONL file.
#[derive(Serialize, Deserialize)]
pub(super) struct Session {
    pub(super) id: Uuid,
    path: PathBuf,
}

impl Session {
    pub(super) fn from_state(state: State, directory: &Path) -> io::Result<Self> {
        let session = Self {
            id: state.session_id,
            path: state
                .session_file
                .ok_or_else(|| invalid("Pi did not report a persistent session file"))?,
        };
        session.validate_path(directory)?;
        Ok(session)
    }

    pub(super) fn decode(
        thread: &str,
        directory: &mut PathBuf,
        config: &Config,
    ) -> io::Result<Self> {
        if let Ok(external) = serde_json::from_str::<ExternalSession>(thread) {
            let path = external.resolve(&config.external_session_directory()?)?;
            *directory = path
                .parent()
                .ok_or_else(|| invalid("Invalid Pi session path"))?
                .to_owned();
            return Ok(Self {
                id: external.id,
                path,
            });
        }
        let session: Self =
            serde_json::from_str(thread).map_err(|_| invalid("Invalid Pi session reference"))?;
        session.validate_path(directory)?;
        Ok(session)
    }

    pub(super) fn encode(&self) -> io::Result<String> {
        Ok(serde_json::to_string(self)?)
    }

    pub(super) fn matches(&self, state: &State, directory: &Path) -> bool {
        state.session_id == self.id
            && state.session_file.as_ref().is_some_and(|path| {
                path.file_name() == self.path.file_name()
                    && path
                        .parent()
                        .and_then(|parent| fs::canonicalize(parent).ok())
                        .as_deref()
                        == Some(directory)
            })
    }

    pub(super) fn lease(&self, directory: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(format!("{}.lock", self.id)))?;
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => {
                io::Error::new(io::ErrorKind::WouldBlock, "Pi session is already open")
            }
            TryLockError::Error(error) => error,
        })?;
        Ok(file)
    }

    pub(super) fn switch_request(&self, directory: &Path, cwd: &Path) -> io::Result<Value> {
        let resolved = fs::canonicalize(&self.path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Pi session file is missing or was never written by Pi",
                )
            } else {
                error
            }
        })?;
        if resolved.parent() != Some(directory) || !resolved.is_file() {
            return Err(invalid(
                "Pi session file is outside its instance session directory",
            ));
        }
        let mut line = Vec::new();
        BufReader::new(File::open(&resolved)?.take(64 * 1024)).read_until(b'\n', &mut line)?;
        let header: Value =
            serde_json::from_slice(&line).map_err(|_| invalid("Invalid Pi session header"))?;
        if header["type"] != "session"
            || header["id"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                != Some(self.id)
        {
            return Err(invalid("Pi session header does not match its ID"));
        }
        let header_cwd = header["cwd"]
            .as_str()
            .map(Path::new)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| invalid("Pi session header is missing an absolute working directory"))?;
        ensure_cwd(cwd, header_cwd)?;
        Ok(json!({"type":"switch_session", "sessionPath":self.path}))
    }

    fn validate_path(&self, directory: &Path) -> io::Result<()> {
        if self.path.is_absolute()
            && self
                .path
                .extension()
                .is_some_and(|extension| extension == "jsonl")
            && self
                .path
                .parent()
                .and_then(|parent| fs::canonicalize(parent).ok())
                .as_deref()
                == Some(directory)
        {
            Ok(())
        } else {
            Err(invalid(
                "Pi session file is outside its instance session directory",
            ))
        }
    }
}

pub(super) fn absolute_dir(path: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    if !fs::metadata(&path)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "Pi working or agent directory is not a directory",
        ));
    }
    Ok(path)
}

pub(super) fn ensure_cwd(canonical: &Path, requested: &Path) -> io::Result<()> {
    if fs::canonicalize(requested)? == canonical {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Pi session belongs to a different working directory",
        ))
    }
}
