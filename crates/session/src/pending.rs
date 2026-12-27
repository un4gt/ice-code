//! Only completed, atomically written JSON files are eligible for replay.
use super::Intent;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Clone)]
pub struct PendingStore {
    directory: PathBuf,
}

impl PendingStore {
    pub fn new(userdata: &Path) -> Self {
        Self {
            directory: userdata.join("pending-migrations"),
        }
    }

    pub fn load(&self) -> impl Iterator<Item = (Uuid, Box<Intent>)> + '_ {
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => Some(entries),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "cannot enumerate pending migrations");
                None
            }
        };
        entries.into_iter().flatten().filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            if path.extension()? != "json" {
                return None;
            }
            let id = Uuid::parse_str(path.file_stem()?.to_str()?).ok()?;
            if path != self.file(id) || !entry.file_type().ok()?.is_file() {
                return None;
            }
            let record = fs::File::open(path).and_then(|file| {
                serde_json::from_reader::<_, Box<Intent>>(file).map_err(io::Error::from)
            });
            match record {
                Ok(intent) => Some((id, intent)),
                Err(error) => {
                    tracing::warn!(%id, kind = ?error.kind(), "cannot restore pending migration");
                    None
                }
            }
        })
    }

    fn file(&self, id: Uuid) -> PathBuf {
        self.directory.join(format!("{id}.json"))
    }

    pub async fn save(&self, id: Uuid, intent: Box<Intent>) -> io::Result<Box<Intent>> {
        let path = self.file(id);
        tokio::task::spawn_blocking(move || {
            store(&path, &intent)?;
            Ok(intent)
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn remove(&self, id: Uuid) -> io::Result<()> {
        match tokio::fs::remove_file(self.file(id)).await {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

fn store(path: &Path, intent: &Intent) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut file, intent)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn resumes_existing_desktop_records_without_overwriting_them() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        let directory = home.path().join("pending-migrations");
        fs::create_dir(&directory)?;
        let id = Uuid::new_v4();
        let path = directory.join(format!("{id}.json"));
        let saved = r#"{
            "probe": {
                "environmentId": "00000000-0000-4000-8000-000000000001",
                "threadId": "original",
                "lastRunId": "00000000-0000-4000-8000-000000000002",
                "model": {"instanceId": "codex", "model": "source"},
                "driver": "codex"
            },
            "target": {
                "environmentId": "00000000-0000-4000-8000-000000000003",
                "projectId": "project",
                "projectRoot": "/work",
                "model": {"instanceId": "codex", "model": "destination"},
                "driver": "codex"
            }
        }"#;
        fs::write(&path, saved)?;
        let store = PendingStore::new(home.path());
        let (restored_id, mut intent) = store.load().next().ok_or(io::ErrorKind::NotFound)?;
        assert_eq!(restored_id, id);
        assert_eq!(intent.probe.thread_id, "original");
        assert_eq!(intent.target.model.model, "destination");
        intent.probe.thread_id = "different".into();
        assert!(store.save(id, intent).await.is_err());
        assert_eq!(fs::read_to_string(&path)?, saved);
        store.remove(id).await?;
        store.remove(id).await?;
        assert!(store.load().next().is_none());
        Ok(())
    }
}
