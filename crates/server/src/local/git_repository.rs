use std::{
    io,
    path::{Path, PathBuf},
};

use git2::{ErrorCode, Repository};

use super::Session;

impl Session {
    pub fn has_git_checkout(&self, project_id: &str) -> io::Result<bool> {
        self.project_files(project_id)?.has_git_checkout()
    }
}

impl super::files::WorkspaceFiles {
    /// A linked worktree stores HEAD and the index outside the working directory.
    pub fn git_directories(&self) -> io::Result<(PathBuf, PathBuf, PathBuf)> {
        let repo = open(&self.0)?;
        let worktree = repo
            .workdir()
            .ok_or_else(|| io::Error::other("Repository has no working tree"))?;
        Ok((
            worktree.to_owned(),
            repo.path().to_owned(),
            repo.commondir().to_owned(),
        ))
    }

    pub fn has_git_checkout(&self) -> io::Result<bool> {
        match open(&self.0) {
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
