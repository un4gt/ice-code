#[derive(Clone, PartialEq, Eq)]
pub(super) enum Location {
    Home,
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

    pub(super) fn can_go_back(&self) -> bool {
        self.index > 0
    }

    pub(super) fn can_go_forward(&self) -> bool {
        self.index + 1 < self.entries.len()
    }

    pub(super) fn step(&mut self, forward: bool) -> Option<Location> {
        if forward && self.can_go_forward() {
            self.index += 1;
        } else if !forward && self.can_go_back() {
            self.index -= 1;
        } else {
            return None;
        }
        self.entries.get(self.index).cloned()
    }
}
