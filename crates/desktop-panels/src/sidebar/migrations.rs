use ice::orchestration::{Thread, Workspace};
use ice_desktop_environments::Item;
use ice_ui::menu::{Menu, item, menu};
use shadcn_iced::icon::lucide;
use uuid::Uuid;

use super::{
    Message, Navigation, Sidebar, View,
    menu::{Message as MenuMessage, Origin},
    short,
};
use crate::i18n;

struct Link {
    environment: Uuid,
    thread: String,
    label: String,
}

impl Link {
    fn navigation(&self) -> Message {
        Message::Menu(MenuMessage::Navigate(Navigation::OpenMigration(
            self.environment,
            self.thread.clone(),
        )))
    }
}

#[derive(Default)]
pub(super) struct Links {
    source: Option<Link>,
    copies: Vec<Link>,
}

impl Links {
    fn discover<'a>(
        origin: Uuid,
        thread: &Thread,
        environments: impl Iterator<Item = (Item, &'a Workspace)>,
    ) -> Self {
        let mut links = Self::default();
        for (environment, workspace) in environments {
            if !environment.online || environment.id == origin {
                continue;
            }
            if let Some(source) = &thread.metadata.imported_from
                && source.handoff_id.starts_with("migration:")
                && Uuid::parse_str(&source.environment_id).ok() == Some(environment.id)
                && workspace.threads.contains_key(&source.thread_id)
            {
                links.source = Some(Link {
                    environment: environment.id,
                    thread: source.thread_id.clone(),
                    label: environment.full_name(),
                });
            }
            for copy in workspace.threads.values() {
                let Some(source) = &copy.metadata.imported_from else {
                    continue;
                };
                if !source.handoff_id.starts_with("migration:")
                    || source.thread_id != thread.id
                    || Uuid::parse_str(&source.environment_id).ok() != Some(origin)
                {
                    continue;
                }
                let Some(project) = workspace.projects.get(&copy.project_id) else {
                    continue;
                };
                links.copies.push(Link {
                    environment: environment.id,
                    thread: copy.id.clone(),
                    label: format!(
                        "{} · {} · {}",
                        short(&environment.full_name(), 20),
                        short(&project.title, 16),
                        short(&copy.title, 24),
                    ),
                });
            }
        }
        links
            .copies
            .sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.thread.cmp(&b.thread)));
        links
    }
}

impl Sidebar {
    // The row list may be filtered to one environment. Resolve links from all
    // connected workspaces once per menu opening, never on each animation frame.
    pub fn prepare_migration_links<'a>(
        &self,
        view: &View<'_>,
        environments: impl Iterator<Item = (Item, &'a Workspace)>,
    ) {
        let Some((id, Origin::Sidebar | Origin::Title)) = &self.menu else {
            return;
        };
        let (Some(environment), Some(thread)) = (view.environment, view.workspace.threads.get(id))
        else {
            return;
        };
        self.migration_links
            .get_or_init(|| Links::discover(environment.id, thread, environments));
    }

    pub(super) fn migration_actions<'a>(
        &self,
        mut entries: Menu<'a, Message>,
        thread: &Thread,
        view: &View<'_>,
    ) -> Menu<'a, Message> {
        let wt = i18n::workbench();
        if view.can_migrate_session
            && let Some(environment) = view.environment
            && !self.is_nested(thread)
            && thread.metadata.archived_at.is_none()
            && thread.metadata.native_handoff_id.is_none()
            && thread.queued.is_empty()
            && view
                .providers
                .and_then(|providers| providers.get(&thread.model.instance_id))
                .is_some_and(|provider| provider.driver.supports_session_migration())
        {
            let action = if view.remote
                && (view.thread != Some(thread.id.as_str()) || thread.runs.is_empty())
            {
                Some(Navigation::LoadMigration(environment.id, thread.id.clone()))
            } else {
                thread.runs.last().map(|run| {
                    Navigation::MigrateSession(environment.id, thread.id.clone(), run.id)
                })
            };
            if let Some(action) = action {
                entries = entries.item(
                    item(wt.migrate_session)
                        .icon(lucide::UPLOAD)
                        .on_select(Message::Menu(MenuMessage::Navigate(action))),
                );
            }
        }
        let Some(links) = self.migration_links.get() else {
            return entries;
        };
        if let Some(source) = &links.source {
            entries = entries.item(
                item(wt.menu_migration_source)
                    .icon(lucide::UNDO_2)
                    .shortcut(short(&source.label, 16))
                    .on_select(source.navigation()),
            );
        }
        if !links.copies.is_empty() {
            let mut copies = menu();
            for copy in &links.copies {
                let suffix = copy.thread.rsplit(':').next().unwrap_or_default();
                copies = copies.item(
                    item(copy.label.clone())
                        .shortcut(suffix.chars().take(8).collect::<String>())
                        .on_select(copy.navigation()),
                );
            }
            entries = entries.sub_with_icon(lucide::COPY, wt.menu_migration_copies, copies);
        }
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::orchestration::{ModelSelection, ThreadImportSource};
    use ice_desktop_environments::Kind;

    fn environment(index: u128) -> Item {
        Item {
            id: Uuid::from_u128(index),
            kind: Kind::Remote,
            name: "same host".into(),
            host: "same host".into(),
            last_thread: String::new(),
            running: 0,
            waiting: 0,
            online: index != 5,
        }
    }

    #[test]
    fn copies_and_source_are_scoped_to_environment_even_with_identical_ids()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut original = Workspace::default();
        original.add_project("p".into(), "work".into(), "Project".into(), None)?;
        original.open_thread(
            "t".into(),
            "p".into(),
            "Thread".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
        let mut copy = original.clone();
        copy.thread_mut("t")?.metadata.imported_from = Some(ThreadImportSource {
            environment_id: environment(1).id.to_string(),
            thread_id: "t".into(),
            handoff_id: "migration:one".into(),
        });
        let mut other = copy.clone();
        let source = other
            .thread_mut("t")?
            .metadata
            .imported_from
            .as_mut()
            .ok_or("missing link")?;
        source.environment_id = environment(3).id.to_string();
        let mut handoff = copy.clone();
        handoff
            .thread_mut("t")?
            .metadata
            .imported_from
            .as_mut()
            .ok_or("missing handoff")?
            .handoff_id = "mcp-handoff".into();
        let all = || {
            [
                (environment(1), &original),
                (environment(2), &copy),
                (environment(3), &copy),
                (environment(4), &other),
                (environment(5), &copy),
                (environment(6), &handoff),
            ]
            .into_iter()
        };
        let links = Links::discover(environment(1).id, &original.threads["t"], all());
        let targets: Vec<_> = links.copies.iter().map(|link| link.environment).collect();
        assert_eq!(targets, [environment(2).id, environment(3).id]);
        let links = Links::discover(environment(2).id, &copy.threads["t"], all());
        let source = links.source.ok_or("missing source")?;
        assert!(matches!(
            Sidebar::default().update(source.navigation()),
            super::super::Action::Navigate(Navigation::OpenMigration(env, thread))
                if env == environment(1).id && thread == "t"
        ));
        Ok(())
    }
}
