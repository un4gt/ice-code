use super::{Backend, Message, Workbench, composer, search, sidebar};
use crate::app::{accessibility::Control, windows::Shortcut};
use accesskit::Role;
use iced::widget::Id;
use std::collections::HashMap;

impl Workbench {
    pub(in crate::app) fn accessible_controls(&self, backend: &Backend) -> HashMap<Id, Control> {
        let mut controls = HashMap::new();
        if self.gallery_open() {
            use super::gallery::Event;
            for (id, label, event) in [
                ("gallery-back", "Back", Event::Close),
                ("gallery-previous", "Previous image", Event::Step(false)),
                ("gallery-next", "Next image", Event::Step(true)),
                ("gallery-folder", "Show in folder", Event::Reveal),
            ] {
                controls.insert(id.into(), Control::button(label, Message::Gallery(event)));
            }
            return controls;
        }
        let mut add = |id: Id, control| {
            controls.insert(id, control);
        };
        add(
            "sidebar-search".into(),
            Control::new(Role::SearchInput, "Search threads").value(self.sidebar.search.clone()),
        );
        add(
            "thread-list".into(),
            Control::new(Role::ListBox, "Conversations"),
        );
        let query = self.sidebar.search.trim().to_lowercase();
        for thread in backend
            .workspace
            .threads
            .values()
            .filter(|t| !t.is_side_chat() && !t.is_subagent())
        {
            let mut control = Control::new(Role::ListBoxOption, &thread.title);
            control.selected = Some(self.thread.as_ref() == Some(&thread.id));
            let action = self.sidebar.message_hit(thread, &query).map_or_else(
                || sidebar::Message::Thread(thread.id.clone()),
                |hit| sidebar::Message::Match(thread.id.clone(), hit.message),
            );
            control.click = Some(Message::Sidebar(action));
            add(format!("thread-row/{}", thread.id).into(), control);
        }
        add(
            "composer-editor".into(),
            Control::new(Role::MultilineTextInput, "Message").value(self.composer.text()),
        );
        for (id, label, action) in [
            ("composer-send", "Send", composer::Message::Send),
            ("composer-stop", "Stop", composer::Message::Stop),
        ] {
            let mut control = Control::new(Role::Button, label);
            control.click = Some(Message::Composer(action));
            add(id.into(), control);
        }
        let mut model = Control::new(Role::Button, "Choose model");
        model.click = self
            .composer
            .shortcut(Shortcut::ModelPicker)
            .map(Message::Composer);
        add("composer-model".into(), model);
        add(
            "command-dialog".into(),
            Control::new(Role::Dialog, "Command palette"),
        );
        if let Some((placeholder, query)) = self.search.palette_input() {
            add(
                "command-query".into(),
                Control::new(Role::SearchInput, placeholder).value(query.to_owned()),
            );
        }
        if let search::Search::Find { query, .. } = &self.search {
            add(
                "thread-find".into(),
                Control::new(Role::SearchInput, "Find in thread").value(query.clone()),
            );
        }
        add(
            "settings-dialog".into(),
            Control::new(Role::Dialog, "Settings"),
        );
        if let Some(thread) = self
            .thread
            .as_ref()
            .and_then(|id| backend.workspace.threads.get(id))
        {
            use super::transcript::navigation::{message_id, transcript_id};
            add(
                transcript_id(&thread.id),
                Control::new(Role::Document, "Conversation"),
            );
            for run in &thread.runs {
                add(
                    message_id(&thread.id, &run.message_id),
                    Control::new(Role::Paragraph, &run.prompt),
                );
                for reply in &run.replies {
                    add(
                        message_id(&thread.id, &reply.id.to_string()),
                        Control::new(Role::Paragraph, &reply.text),
                    );
                }
            }
        }
        for (id, label, msg) in [
            (
                "jump-to-latest",
                "Jump to latest",
                Message::Transcript(super::transcript::Message::Latest),
            ),
            (
                "changes",
                "Changes",
                Message::Details(super::details::Message::OpenDiff),
            ),
            (
                "right-panel-toggle",
                "Toggle right panel",
                Message::RightPanel(super::right_panel::Message::Toggle),
            ),
            (
                "close-Files",
                "Close Files",
                Message::RightPanel(super::right_panel::Message::Close(super::Surface::Files)),
            ),
        ] {
            add(id.into(), Control::button(label, msg));
        }
        self.right_panel.accessible_diff(&mut controls);
        controls
    }
    pub(in crate::app) fn accessible_value(id: &Id, value: String) -> Option<Message> {
        if id == &Id::from(sidebar::SEARCH) {
            Some(Message::Sidebar(sidebar::Message::Search(value)))
        } else if id == &Id::from("composer-editor") {
            Some(Message::Composer(composer::Message::SetText(value)))
        } else if id == &Id::from("thread-find") || id == &Id::from("command-query") {
            Some(Message::Search(search::Event::Query(value)))
        } else {
            None
        }
    }
}
