use std::{io, path::Path};

use git2::{ErrorCode, Repository};

use super::Session;

impl Session {
    pub fn has_git_checkout(&self, project_id: &str) -> io::Result<bool> {
        match open(&self.project_root(project_id)?) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

pub(super) fn open(project_root: &Path) -> io::Result<Repository> {
    let repository = Repository::discover(project_root).map_err(|error| {
        if error.code() == ErrorCode::NotFound {
            io::Error::new(io::ErrorKind::NotFound, error)
        } else {
            io::Error::other(error)
        }
    })?;
    if repository.workdir().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "The repository has no working tree",
        ));
    }
    Ok(repository)
}
