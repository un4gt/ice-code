use super::Session;
use std::io;

impl Session {
    pub fn has_git_checkout(&self, project_id: &str) -> io::Result<bool> {
        self.project_files(project_id)?.has_git_checkout()
    }
}
