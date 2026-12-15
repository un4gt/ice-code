use super::Session;
pub use ice_workspace::diff::*;
use std::io;

impl Session {
    pub fn diff_files(&self, project_id: &str, scope: Scope) -> io::Result<FileList> {
        self.project_files(project_id)?
            .diff_files(project_id, scope)
    }

    pub fn diff_patch(
        &self,
        project_id: &str,
        list: &FileList,
        file: usize,
    ) -> io::Result<FilePatch> {
        self.project_files(project_id)?
            .diff_patch(project_id, list, file)
    }
}
