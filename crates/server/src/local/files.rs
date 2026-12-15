use super::{Editor, Session};
pub use ice_workspace::files::*;
use std::{io, path::Path};

#[cfg(test)]
mod tests;

impl Session {
    pub fn project_files(&self, project_id: &str) -> io::Result<WorkspaceFiles> {
        self.project_root(project_id).map(WorkspaceFiles)
    }

    pub fn checkout_files(
        &self,
        project_id: &str,
        checkout: Option<&Path>,
    ) -> io::Result<WorkspaceFiles> {
        match checkout {
            Some(root) => Ok(WorkspaceFiles(root.to_owned())),
            None => self.project_files(project_id),
        }
    }

    pub fn list_project_directory(
        &self,
        project_id: &str,
        directory: &Path,
    ) -> io::Result<Vec<Entry>> {
        self.project_files(project_id)?.list_directory(directory)
    }
    pub fn preview_project_file(&self, project_id: &str, path: &Path) -> io::Result<Preview> {
        self.project_files(project_id)?.preview(path)
    }
    pub fn open_project_file(
        &self,
        project_id: &str,
        path: &Path,
        editor: &Editor,
    ) -> io::Result<()> {
        self.project_files(project_id)?.open(path, editor)
    }
}
