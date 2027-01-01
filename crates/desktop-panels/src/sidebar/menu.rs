use std::{collections::BTreeMap, path::PathBuf};

use ice::environment::EnvironmentIdentity;
use ice::orchestration::{Project, RunStatus, Thread, ThreadMutation, ThreadSection};
use ice_ui::Element;
use ice_ui::menu::{Kind, Menu, item, menu};
use iced::{
    Vector,
    widget::{Space, mouse_area},
};
use shadcn_iced::{
    icon::lucide,
    primitive::{Align, Anchored, Side},
};
use time::OffsetDateTime;

use super::{
    DraftRow, Export, Message as SidebarMessage, Navigation, Sidebar, View, dialog, short, snooze,
};
use crate::{i18n, motion, style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Sidebar,
    Title,
    Snooze,
}

#[derive(Clone, Debug)]
pub enum Message {
    Open {
        thread_id: String,
        project_id: String,
        origin: Origin,
    },
    Close {
        thread_id: String,
        origin: Origin,
    },
    NewThread(String),
    ProjectSettings(String),
    DiscardDraft {
        project_id: String,
        draft_id: String,
    },
    Mutate {
        thread_id: String,
        mutation: ThreadMutation,
    },
    Dialog(dialog::Open),
    Regenerate(String),
    Export(uuid::Uuid, String, Export),
    Navigate(Navigation),
    Filter(Option<String>),
    Copy(String),
}

pub(super) fn anchor<'a>(
    row: Element<'a, SidebarMessage>,
    thread_id: &str,
    project_id: &str,
    actions: Option<Menu<'a, SidebarMessage>>,
    progress: f32,
) -> Element<'a, SidebarMessage> {
    let anchor = mouse_area(row).on_right_press(open(thread_id, project_id, Origin::Sidebar));
    dropdown(anchor.into(), thread_id, actions, Origin::Sidebar, progress)
}

pub(super) fn open(thread_id: &str, project_id: &str, origin: Origin) -> SidebarMessage {
    SidebarMessage::Menu(Message::Open {
        thread_id: thread_id.to_owned(),
        project_id: project_id.to_owned(),
        origin,
    })
}

pub(super) fn snooze_actions<'a>(thread_id: &str, now: OffsetDateTime) -> Menu<'a, SidebarMessage> {
    let wt = i18n::workbench();
    let mut choices = menu().min_width(style::scaled(164.0));
    for (label, at) in snooze::presets(now) {
        choices = choices.item(item(label).on_select(SidebarMessage::Menu(Message::Mutate {
            thread_id: thread_id.to_owned(),
            mutation: ThreadMutation::Snooze(at),
        })));
    }
    choices
        .separator()
        .item(
            item(wt.menu_custom_snooze).on_select(SidebarMessage::Menu(Message::Dialog(
                dialog::Open::Snooze {
                    thread_id: thread_id.to_owned(),
                },
            ))),
        )
}

pub(super) fn dropdown<'a>(
    anchor: Element<'a, SidebarMessage>,
    thread_id: &str,
    actions: Option<Menu<'a, SidebarMessage>>,
    origin: Origin,
    progress: f32,
) -> Element<'a, SidebarMessage> {
    let open = actions.is_some();
    let (side, align, kind) = match origin {
        Origin::Sidebar => (Side::Right, Align::Start, Kind::Context),
        Origin::Title => (Side::Bottom, Align::Start, Kind::Dropdown),
        Origin::Snooze => (Side::Bottom, Align::End, Kind::Dropdown),
    };
    let content: Element<'a, SidebarMessage> = if let Some(actions) = actions {
        let panel: Element<'a, SidebarMessage> = actions.kind(kind).into();
        let p = progress.clamp(0.0, 1.0);
        if p >= 0.995 {
            panel
        } else {
            let offset = match origin {
                Origin::Sidebar => Vector::new((1.0 - p) * -4.0, 0.0),
                Origin::Title | Origin::Snooze => Vector::new(0.0, (1.0 - p) * -3.0),
            };
            motion::reveal(offset, 1.0, motion::popover_opacity(p, true), panel).into()
        }
    } else {
        Space::new().into()
    };
    Anchored::new(anchor, content)
        .open(open)
        .on_dismiss(SidebarMessage::Menu(Message::Close {
            thread_id: thread_id.to_owned(),
            origin,
        }))
        .side(side)
        .align(align)
        .offset(4.0)
        .outset(1.0)
        .modal(true)
        .close_on_select(true)
        .menu_keys(true)
        .animate(false)
        .into()
}

pub(super) fn draft_actions<'a>(
    draft: &DraftRow<'_>,
    project: &Project,
    branch: Option<&str>,
) -> Menu<'a, SidebarMessage> {
    let wt = i18n::workbench();
    let mut copy = menu().item(item(wt.menu_path).icon(lucide::FOLDER).on_select(
        SidebarMessage::Menu(Message::Copy(project.root.to_string_lossy().into_owned())),
    ));
    if let Some(branch) = branch {
        copy = copy.item(
            item(wt.menu_branch)
                .icon(lucide::GIT_BRANCH)
                .on_select(SidebarMessage::Menu(Message::Copy(branch.to_owned()))),
        );
    }
    let item = item(wt.menu_discard_draft)
        .icon(lucide::TRASH_2)
        .destructive();
    let discard = if draft.can_discard {
        item.on_select(SidebarMessage::Menu(Message::DiscardDraft {
            project_id: project.id.clone(),
            draft_id: draft.id.to_owned(),
        }))
    } else {
        item
    };
    menu()
        .sub_with_icon(lucide::COPY, wt.menu_copy, copy)
        .item(project_settings(project))
        .separator()
        .item(discard)
}

pub(super) fn project_settings(project: &Project) -> ice_ui::menu::Item<SidebarMessage> {
    item(i18n::workbench().menu_project_settings)
        .icon(lucide::SETTINGS)
        .on_select(SidebarMessage::Menu(Message::ProjectSettings(
            project.id.clone(),
        )))
}

pub(super) fn actions<'a>(
    thread: &Thread,
    project: &Project,
    view: &View<'_>,
    owner: &Sidebar,
    now: OffsetDateTime,
) -> Menu<'a, SidebarMessage> {
    let locale = i18n::current();
    let wt = locale.workbench();
    let section = thread.section(now, view.auto_settle);
    let pinned = thread.metadata.pinned_at.is_some();
    let settled = section == ThreadSection::Settled || thread.metadata.settled_at.is_some();
    let archived = section == ThreadSection::Archived;
    let active = thread.runs.last().filter(|run| run.status.is_active());
    // NewThread opens a draft at the project root. A fork may run in its
    // own checkout, so its copy actions must use that checkout instead.
    let branch = view.branches.get(&project.root).map(String::as_str);
    let title = branch.map_or_else(
        || wt.menu_new_thread_in_project.to_owned(),
        |branch| locale.new_thread_on_branch(branch),
    );
    let mutate = |mutation| {
        SidebarMessage::Menu(Message::Mutate {
            thread_id: thread.id.clone(),
            mutation,
        })
    };
    let confirm = |kind| {
        SidebarMessage::Menu(Message::Dialog(dialog::Open::Confirm {
            thread_id: thread.id.clone(),
            title: thread.title.clone(),
            kind,
        }))
    };
    let mut actions = menu()
        .width(style::scaled(272.0).min(360.0))
        .item(
            item(title)
                .icon(lucide::SQUARE_PEN)
                .on_select(SidebarMessage::Menu(Message::NewThread(project.id.clone()))),
        )
        .item(
            item(if pinned {
                wt.menu_unpin_thread
            } else {
                wt.menu_pin_thread
            })
            .icon(if pinned { lucide::PIN_OFF } else { lucide::PIN })
            .on_select(if pinned && view.confirm_unpin {
                confirm(dialog::Confirmation::Unpin)
            } else {
                mutate(ThreadMutation::Pin(!pinned))
            }),
        )
        .item(
            item(if settled {
                wt.menu_activate_thread
            } else {
                wt.menu_settle_thread
            })
            .icon(if settled {
                lucide::UNDO_2
            } else {
                lucide::CIRCLE_CHECK
            })
            .on_select(mutate(if settled {
                ThreadMutation::Activate
            } else {
                ThreadMutation::Settle
            })),
        );
    if section == ThreadSection::Snoozed {
        actions = actions.item(
            item(wt.menu_wake_thread)
                .icon(lucide::ALARM_CLOCK_OFF)
                .on_select(mutate(ThreadMutation::Wake)),
        );
    } else if active
        .is_some_and(|run| run.status == RunStatus::Starting || !run.approvals.is_empty())
    {
        actions = actions.item(item(wt.menu_snooze).icon(lucide::ALARM_CLOCK));
    } else {
        actions = actions.sub_with_icon(
            lucide::ALARM_CLOCK,
            wt.menu_snooze,
            snooze_actions(&thread.id, now),
        );
    }
    let regenerate = if view.regenerating.contains(&thread.id) {
        item(wt.regenerating).icon(lucide::REFRESH_CW)
    } else {
        item(wt.menu_regenerate_title)
            .icon(lucide::REFRESH_CW)
            .on_select(SidebarMessage::Menu(Message::Regenerate(thread.id.clone())))
    };
    let unread = thread.metadata.unread;
    let (filter_label, next_filter) = if owner.filter.as_deref() == Some(project.id.as_str()) {
        (wt.menu_show_all_projects.to_owned(), None)
    } else {
        (
            locale.filter_by_project(&short(&project.title, 28)),
            Some(project.id.clone()),
        )
    };
    let archive = item(if archived {
        wt.menu_restore_thread
    } else {
        wt.menu_archive_thread
    })
    .icon(if archived {
        lucide::ARCHIVE_RESTORE
    } else {
        lucide::ARCHIVE
    });
    let archive = if archived || active.is_none() {
        archive.on_select(if view.confirm_archive && !archived {
            confirm(dialog::Confirmation::Archive)
        } else {
            mutate(ThreadMutation::Archive(!archived))
        })
    } else {
        archive
    };
    actions = actions
        .separator()
        .item(
            item(wt.menu_rename_thread)
                .icon(lucide::PENCIL)
                .on_select(SidebarMessage::Menu(Message::Dialog(
                    dialog::Open::Rename {
                        thread_id: thread.id.clone(),
                        title: thread.title.clone(),
                    },
                ))),
        )
        .item(regenerate)
        .item(
            item(if unread {
                wt.menu_mark_read
            } else {
                wt.menu_mark_unread
            })
            .icon(lucide::MAIL)
            .on_select(mutate(ThreadMutation::SetUnread(!unread))),
        )
        .item(
            item(filter_label)
                .icon(lucide::FILTER)
                .on_select(SidebarMessage::Menu(Message::Filter(next_filter))),
        )
        .separator()
        .sub_with_icon(
            lucide::COPY,
            wt.menu_copy,
            copy_items(thread, project, view.branches, view.environment),
        );
    let exports = super::thread_exports(thread, view.providers, view.export_access);
    if view.can_handoff_native
        && let Some(environment) = view.environment
        && let Some(catalog) = view
            .providers
            .and_then(|providers| providers.get(&thread.model.instance_id))
        && thread.can_handoff_native(catalog)
        && let Some(last) = thread.runs.last()
    {
        actions = actions.item(item(wt.native_handoff).icon(lucide::TERMINAL).on_select(
            SidebarMessage::Menu(Message::Export(
                environment.id,
                thread.id.clone(),
                Export::NativeHandoff(last.id),
            )),
        ));
    }
    if let Some(environment) = view.environment
        && (exports.markdown || exports.codex_copy)
    {
        let select =
            |kind| SidebarMessage::Menu(Message::Export(environment.id, thread.id.clone(), kind));
        let mut options = menu();
        if exports.markdown {
            options = options.item(
                item(wt.export_markdown)
                    .icon(lucide::FILE_TEXT)
                    .on_select(select(Export::Markdown)),
            );
        }
        if exports.codex_copy
            && let Some(last) = thread.runs.last()
        {
            options = options.item(
                item(wt.export_codex_copy)
                    .icon(lucide::GIT_FORK)
                    .on_select(select(Export::CodexCopy(last.id))),
            );
        }
        actions = actions.sub_with_icon(lucide::DOWNLOAD, wt.menu_export, options);
    }
    owner
        .migration_actions(actions, thread, view)
        .item(project_settings(project))
        .separator()
        .item(archive)
        .item(
            item(locale.common().delete)
                .icon(lucide::TRASH_2)
                .destructive()
                .on_select(if view.confirm_delete {
                    confirm(dialog::Confirmation::Delete)
                } else {
                    mutate(ThreadMutation::Delete)
                }),
        )
}

fn copy_items<'a>(
    thread: &Thread,
    project: &Project,
    branches: &BTreeMap<PathBuf, String>,
    environment: Option<&EnvironmentIdentity>,
) -> Menu<'a, SidebarMessage> {
    let wt = i18n::workbench();
    let copy = |value| SidebarMessage::Menu(Message::Copy(value));
    let checkout = thread
        .metadata
        .worktree_path
        .as_ref()
        .unwrap_or(&project.root);
    let branch = branches.get(checkout);
    let branch_item = item(wt.menu_branch).icon(lucide::GIT_BRANCH);
    let thread_item = item(wt.menu_thread).icon(lucide::MESSAGE_SQUARE);
    menu()
        .item(
            item(wt.menu_path)
                .icon(lucide::FOLDER)
                .on_select(copy(checkout.to_string_lossy().into_owned())),
        )
        .item(if let Some(branch) = branch {
            branch_item.on_select(copy(branch.to_owned()))
        } else {
            branch_item
        })
        .item(if let Some(environment) = environment {
            thread_item.on_select(copy(environment.thread_reference(&thread.id)))
        } else {
            thread_item
        })
        .item(
            item(wt.menu_thread_id)
                .icon(lucide::HASH)
                .on_select(copy(thread.id.clone())),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::orchestration::{ModelSelection, Workspace};
    use ice_ui::test_interface::Interface;
    use iced::{Event, Size, mouse};

    #[tokio::test]
    async fn copy_and_export_submenus_never_overlap() -> Result<(), Box<dyn std::error::Error>> {
        use iced::time::{Duration, Instant};

        let mut ui = Interface::new(Size::new(620.0, 340.0)).await?;
        let panel = || {
            let copy = menu()
                .item(item("Path").on_select("path"))
                .item(item("Thread ID").on_select("id"));
            let export = menu().item(item("Markdown").on_select("markdown"));
            menu()
                .kind(Kind::Context)
                .width(260.0)
                .sub_with_icon(lucide::COPY, "Copy", copy)
                .sub_with_icon(lucide::DOWNLOAD, "Export", export)
                .into()
        };
        let (rows, _) = ui.prepare(panel(), None);
        let copy = rows.at("Copy").ok_or("copy trigger")?;
        let export = rows.at("Export").ok_or("export trigger")?;
        let start = Instant::now();
        let mut hover = |point, ms| {
            let event = Event::Window(iced::window::Event::RedrawRequested(
                start + Duration::from_millis(ms),
            ));
            ui.prepare(panel(), Some((event, point)));
            ui.prepare(panel(), None).0
        };
        hover(copy, 0);
        let opened = hover(copy, 70);
        assert!(opened.at("Path").is_some());
        hover(export, 75);
        let left = export - Vector::new(16.0, 0.0);
        hover(left, 80);
        let switched = hover(left, 150);
        assert!(switched.at("Markdown").is_some());
        assert!(switched.at("Path").is_none(), "Copy still covers Export");
        hover(copy, 155);
        let back = hover(copy, 225);
        assert!(back.at("Path").is_some());
        assert!(back.at("Markdown").is_none(), "Export still covers Copy");

        // Crossing Export diagonally towards Copy's second item must keep Copy open.
        let target = back.at("Thread ID").ok_or("copy target")?;
        let crossing = iced::Point::new((copy.x + target.x) / 2.0, export.y);
        hover(crossing, 230);
        let diagonal = hover(crossing, 305);
        assert!(diagonal.at("Path").is_some());
        assert!(diagonal.at("Markdown").is_none());
        let inside = hover(target, 315);
        assert!(inside.at("Thread ID").is_some());
        let returned = hover(copy, 325);
        assert!(returned.at("Thread ID").is_some());

        // Release over the area previously occupied by Copy's second item.
        hover(export, 330);
        hover(left, 335);
        let markdown = hover(left, 405).at("Markdown").ok_or("export target")?;
        let mut selected = Vec::new();
        for event in [
            mouse::Event::CursorMoved { position: markdown },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = ui.prepare(panel(), Some((Event::Mouse(event), markdown)));
            selected.extend(messages);
        }
        assert_eq!(selected, ["markdown"]);
        Ok(())
    }

    #[tokio::test]
    async fn copy_branch_uses_only_the_live_checkout() -> Result<(), Box<dyn std::error::Error>> {
        let mut workspace = Workspace::default();
        let project = workspace.add_project("p".into(), "repo".into(), "Project".into(), None)?;
        workspace.open_thread(
            "t".into(),
            project.id.clone(),
            "Thread".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
        let thread = workspace.thread_mut("t")?;
        thread.branch = Some("old".into());
        let mut branches = BTreeMap::from([(project.root.clone(), "current".to_owned())]);
        let mut ui = Interface::new(Size::new(300.0, 240.0)).await?;
        let mut click_branch = |thread: &Thread, branches: &BTreeMap<PathBuf, String>| {
            let menu = || copy_items(thread, &project, branches, None).into();
            let (labels, _) = ui.prepare(menu(), None);
            let point = labels
                .at(i18n::workbench().menu_branch)
                .ok_or("missing branch item")?;
            let mut copied = None;
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                let (_, messages) = ui.prepare(menu(), Some((Event::Mouse(event), point)));
                for message in messages {
                    if let SidebarMessage::Menu(Message::Copy(value)) = message {
                        copied = Some(value);
                    }
                }
            }
            Ok::<_, &'static str>(copied)
        };
        assert_eq!(click_branch(thread, &branches)?.as_deref(), Some("current"));
        thread.metadata.worktree_path = Some("linked".into());
        assert_eq!(click_branch(thread, &branches)?, None);
        branches.insert("linked".into(), "feature".into());
        assert_eq!(click_branch(thread, &branches)?.as_deref(), Some("feature"));
        Ok(())
    }
}
