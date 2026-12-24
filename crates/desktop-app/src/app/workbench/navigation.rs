use ice::orchestration::Workspace;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Location {
    Workspace {
        project: String,
        thread: Option<String>,
    },
}

#[derive(Default)]
pub(super) struct History {
    entries: Vec<Location>,
    index: usize,
}

impl History {
    pub(super) fn visit(&mut self, location: Location) {
        if self.entries.get(self.index) == Some(&location) {
            return;
        }
        self.entries.truncate(self.index + 1);
        self.entries.push(location);
        self.index = self.entries.len() - 1;
    }

    fn destination(&self, forward: bool, workspace: &Workspace) -> Option<usize> {
        let current = self.entries.get(self.index)?;
        let mut index = self.index;
        loop {
            index = if forward {
                index + 1
            } else {
                index.checked_sub(1)?
            };
            let entry = self.entries.get(index)?;
            let Location::Workspace { project, thread } = entry;
            if entry != current
                && workspace.projects.contains_key(project)
                && thread
                    .as_ref()
                    .is_none_or(|id| workspace.threads.contains_key(id))
            {
                return Some(index);
            }
        }
    }

    pub(super) fn can_go_back(&self, workspace: &Workspace) -> bool {
        self.destination(false, workspace).is_some()
    }

    pub(super) fn can_go_forward(&self, workspace: &Workspace) -> bool {
        self.destination(true, workspace).is_some()
    }

    pub(super) fn step(&mut self, forward: bool, workspace: &Workspace) -> Option<Location> {
        self.index = self.destination(forward, workspace)?;
        self.entries.get(self.index).cloned()
    }
}
