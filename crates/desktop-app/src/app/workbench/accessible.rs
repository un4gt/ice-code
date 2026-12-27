use super::{Backend, Message, Workbench, composer, search, sidebar};
use crate::app::{accessibility::Control, i18n, windows::Shortcut};
use ice_desktop_platform::accessibility::Role;
use iced::widget::Id;
use std::collections::HashMap;

impl Workbench {
    pub(in crate::app) fn accessible_controls(
        &self,
        backend: &Backend,
    ) -> HashMap<Id, Control<Message>> {
        let locale = i18n::current();
        let pt = locale.panels();
        let mut controls = HashMap::new();
        if self.gallery_open() {
            use super::gallery::Event;
            for (id, label, event) in [
                ("gallery-back", locale.common().back, Event::Close),
                (
                    "gallery-previous",
                    pt.accessible_prev_image,
                    Event::Step(false),
                ),
                ("gallery-next", pt.accessible_next_image, Event::Step(true)),
                ("gallery-folder", pt.gallery_show_in_folder, Event::Reveal),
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
            Control::new(Role::SearchInput, pt.action_search_threads)
                .value(self.sidebar.search.clone()),
        );
        add(
            "thread-list".into(),
            Control::new(Role::ListBox, pt.accessible_conversations),
        );
        let query = self.sidebar.search.trim().to_lowercase();
        for thread in backend
            .workspace
            .threads
            .summaries()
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
            Control::new(Role::MultilineTextInput, pt.accessible_message)
                .value(self.composer.text()),
        );
        add(
            "composer-send".into(),
            Control::button(
                pt.accessible_send,
                Message::Composer(composer::Message::Send),
            ),
        );
        let mut model = Control::new(Role::Button, pt.accessible_choose_model);
        model.click = self
            .composer
            .shortcut(Shortcut::ModelPicker)
            .map(Message::Composer);
        add("composer-model".into(), model);
        add(
            "command-dialog".into(),
            Control::new(Role::Dialog, pt.accessible_command_palette),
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
                Control::new(Role::SearchInput, pt.find_placeholder).value(query.clone()),
            );
        }
        add(
            "settings-dialog".into(),
            Control::new(Role::Dialog, locale.common().settings),
        );
        if let Some(thread) = self
            .thread
            .as_ref()
            .and_then(|id| backend.workspace.threads.get(id))
        {
            use super::transcript::navigation::{message_id, transcript_id};
            if let Some(run) = thread.runs.last().filter(|run| run.status.is_active()) {
                add(
                    "composer-stop".into(),
                    Control::button(
                        pt.accessible_stop,
                        Message::Composer(composer::Message::Stop(run.id)),
                    ),
                );
            }
            add(
                transcript_id(&thread.id),
                Control::new(Role::Document, pt.accessible_conversation),
            );
            for run in self.transcript.mounted_runs(thread) {
                for message in run.chat_messages() {
                    add(
                        message_id(&thread.id, &message.id),
                        Control::new(Role::Paragraph, message.text),
                    );
                }
            }
        }
        let close_files = locale.close_surface(pt.surface_files);
        for (id, label, msg) in [
            (
                "jump-to-latest",
                locale.transcript().jump_to_latest,
                Message::Transcript(super::transcript::Message::Latest),
            ),
            (
                "changes",
                pt.changes,
                Message::Details(super::details::Message::OpenDiff),
            ),
            (
                "right-panel-toggle",
                pt.accessible_toggle_right_panel,
                Message::RightPanel(super::right_panel::Message::Toggle),
            ),
            (
                "close-Files",
                close_files.as_str(),
                Message::RightPanel(super::right_panel::Message::Close(super::Surface::Files)),
            ),
        ] {
            add(id.into(), Control::button(label, msg));
        }
        self.right_panel.accessible_controls(&mut controls);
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
