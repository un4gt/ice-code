use super::{Action, Content, Cursor, DraftText, Edit, Mark, Motion};
use ice::orchestration::Thread;
use ice::prompt_context::Reference;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct History {
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    group: Option<(Group, Instant)>,
    recalled_id: Option<String>,
}

#[derive(PartialEq)]
enum Group {
    Typing,
    Backspace,
    Delete,
}

// The visible buffer alone cannot reconstruct skill, file or thread references.
struct Snapshot {
    text: String,
    cursor: Cursor,
    marks: Vec<Mark>,
    recalled_id: Option<String>,
    // Only a prompt recall replaces the cards. Some(empty) restores a blank
    // draft, while a text-only edit leaves the current cards untouched.
    references: Option<Vec<Reference>>,
}

impl DraftText {
    fn snapshot(&self, references: Option<Vec<Reference>>) -> Snapshot {
        Snapshot {
            text: self.text(),
            cursor: self.cursor(),
            marks: self.marks.clone(),
            recalled_id: self.history.recalled_id.clone(),
            references,
        }
    }

    pub(crate) fn checkpoint(&mut self) {
        self.record_checkpoint(None);
    }

    fn record_checkpoint(&mut self, references: Option<Vec<Reference>>) {
        const MAX_STEPS: usize = 100;
        const TEXT_BUDGET: usize = 4 * 1024 * 1024;

        let snapshot = self.snapshot(references);
        let history = &mut self.history;
        history.redo.clear();
        history.group = None;
        history.recalled_id = None;
        history.undo.push_back(snapshot);
        // Always allow the most recent edit, even for an unusually large paste.
        let mut bytes = 0;
        let keep = history
            .undo
            .iter()
            .rev()
            .take(MAX_STEPS)
            .take_while(|step| {
                bytes += step.text.len();
                if let Some(references) = &step.references {
                    for reference in references {
                        bytes += reference.excerpt().len()
                            + reference.comment().unwrap_or_default().len();
                    }
                }
                bytes <= TEXT_BUDGET
            })
            .count()
            .max(1);
        history.undo.drain(..history.undo.len() - keep);
    }

    pub(crate) fn edit(&mut self, action: Action) {
        let Action::Edit(change) = &action else {
            if !matches!(action, Action::Scroll { .. }) {
                self.history.group = None;
            }
            return self.perform(action);
        };
        let cursor = self.cursor();
        let group = if cursor.selection.is_some() {
            None
        } else {
            match change {
                Edit::Insert(c) if !c.is_whitespace() => Some(Group::Typing),
                Edit::Backspace => {
                    if cursor.position.line == 0 && cursor.position.column == 0 {
                        return;
                    }
                    Some(Group::Backspace)
                }
                Edit::Delete => {
                    let pos = cursor.position;
                    if pos.line + 1 == self.line_count()
                        && self
                            .line(pos.line)
                            .is_some_and(|line| pos.column == line.text.len())
                    {
                        return;
                    }
                    Some(Group::Delete)
                }
                _ => None,
            }
        };
        let continues = self.history.group.as_ref().is_some_and(|(previous, at)| {
            Some(previous) == group.as_ref() && at.elapsed() < Duration::from_secs(1)
        });
        if !continues {
            self.checkpoint();
        }
        self.history.group = group.map(|group| (group, Instant::now()));
        self.perform(action);
    }

    pub(crate) fn restore_edit(&mut self, redo: bool, references: &mut Vec<Reference>) -> bool {
        let previous = if redo {
            self.history.redo.pop()
        } else {
            self.history.undo.pop_back()
        };
        let Some(previous) = previous else {
            return false;
        };
        let outgoing = previous
            .references
            .map(|saved| std::mem::replace(references, saved));
        let current = self.snapshot(outgoing);
        if redo {
            self.history.undo.push_back(current);
        } else {
            self.history.redo.push(current);
        }
        self.history.group = None;
        self.history.recalled_id = previous.recalled_id;
        self.content = Content::with_text(&previous.text);
        self.marks.clear();
        self.layout = None;
        self.clicked_mark = None;
        self.move_to(previous.cursor);
        for mark in previous.marks {
            self.add_mark(mark);
        }
        true
    }

    pub(crate) fn is_recalled(&self) -> bool {
        self.history.recalled_id.is_some()
    }

    // Only return a skill lookup decision when the prompt changed. Moving within a wrapped message
    // must leave its in-flight skill lookup intact.
    pub(crate) fn recall(
        &mut self,
        thread: Option<&Thread>,
        newer: bool,
        references: &mut Vec<Reference>,
    ) -> Option<bool> {
        let motion = Action::Move(if newer { Motion::Down } else { Motion::Up });
        // An edit may have arrived since the key binding was evaluated.
        if self.cursor().selection.is_some() || (!self.is_recalled() && !self.is_empty()) {
            self.perform(motion);
            return None;
        }
        let Some(thread) =
            thread.filter(|t| ice_desktop_client::requests::pending_input(t).is_none())
        else {
            self.perform(motion);
            return None;
        };
        if self.is_recalled() && self.move_vertical(motion) {
            return None;
        }

        let mut prompts = Vec::new();
        for run in thread.local_runs().iter().rev() {
            for message in run.steering.iter().rev() {
                prompts.push((message.id.as_str(), message.text.as_str()));
            }
            if !run.is_system_delivery() && run.scheduled_task.is_none() {
                prompts.push((run.message_id.as_str(), run.prompt.as_str()));
            }
        }
        prompts.retain(|(_, text)| !text.trim().is_empty());
        prompts.dedup_by(|a, b| a.1 == b.1);
        let current = self
            .history
            .recalled_id
            .as_ref()
            .and_then(|id| prompts.iter().position(|(key, _)| key == id));
        let entry = if newer {
            // Stepping past the newest prompt restores the empty input.
            current?.checked_sub(1).and_then(|index| prompts.get(index))
        } else {
            Some(prompts.get(current.map_or(0, |index| index + 1))?)
        };

        self.record_checkpoint(Some(std::mem::take(references)));
        self.content = Content::new();
        self.marks.clear();
        self.layout = None;
        self.clicked_mark = None;
        let Some(&(id, text)) = entry else {
            return Some(false);
        };
        self.history.recalled_id = Some(id.to_owned());
        let (text, restored) = ice::prompt_context::extract(text);
        *references = restored;
        let resolve = text.contains('$');
        self.perform(Action::Edit(Edit::Paste(text.into())));
        Some(resolve)
    }
}
