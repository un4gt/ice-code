use iced::{Element, widget::mouse_area};
use shadcn_iced::{
    icon::lucide,
    menu::{Kind, Menu, item, menu},
    primitive::{Align, Anchored, Side},
};
use t3coder_core::orchestration::{Project, RunStatus, Thread, ThreadMutation, ThreadSection};
use time::OffsetDateTime;

use super::{Message as SidebarMessage, View, dialog, short, snooze};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Open {
        thread_id: String,
        project_id: String,
    },
    Close(String),
    NewThread(String),
    Mutate {
        thread_id: String,
        mutation: ThreadMutation,
    },
    Dialog(dialog::Open),
    Regenerate(String),
    Filter(Option<String>),
    Copy(String),
}

pub(super) fn anchor<'a>(
    row: Element<'a, SidebarMessage>,
    thread: &Thread,
    actions: Option<Menu<'a, SidebarMessage>>,
) -> Element<'a, SidebarMessage> {
    let anchor = mouse_area(row).on_right_press(SidebarMessage::Menu(Message::Open {
        thread_id: thread.id.clone(),
        project_id: thread.project_id.clone(),
    }));
    let Some(actions) = actions else {
        return anchor.into();
    };
    Anchored::new(anchor, actions.kind(Kind::Context))
        .open(true)
        .on_dismiss(SidebarMessage::Menu(Message::Close(thread.id.clone())))
        .side(Side::Right)
        .align(Align::Start)
        .offset(4.0)
        .outset(1.0)
        .modal(true)
        .close_on_select(true)
        .menu_keys(true)
        .animate(false)
        .into()
}

pub(super) fn actions<'a>(
    thread: &Thread,
    project: &Project,
    view: &View<'_>,
    filter: Option<&str>,
    now: OffsetDateTime,
) -> Menu<'a, SidebarMessage> {
    let section = thread.section(now, view.auto_settle);
    let pinned = thread.metadata.pinned_at.is_some();
    let settled = section == ThreadSection::Settled || thread.metadata.settled_at.is_some();
    let archived = section == ThreadSection::Archived;
    let active = thread.runs.last().filter(|run| run.status.is_active());
    let branch = view.branches.get(&project.id).and_then(Option::as_deref);
    let title = branch.map_or_else(
        || "New thread in project".to_owned(),
        |branch| format!("New thread on {branch}"),
    );
    let mutate = |mutation| {
        SidebarMessage::Menu(Message::Mutate {
            thread_id: thread.id.clone(),
            mutation,
        })
    };
    let mut actions = menu()
        .width(272.0)
        .item(
            item(title)
                .icon(lucide::SQUARE_PEN)
                .on_select(SidebarMessage::Menu(Message::NewThread(project.id.clone()))),
        )
        .item(
            item(if pinned { "Unpin thread" } else { "Pin thread" })
                .icon(if pinned { lucide::PIN_OFF } else { lucide::PIN })
                .on_select(mutate(ThreadMutation::Pin(!pinned))),
        )
        .item(
            item(if settled {
                "Activate thread"
            } else {
                "Settle thread"
            })
            .icon(lucide::CIRCLE_CHECK)
            .on_select(mutate(if settled {
                ThreadMutation::Activate
            } else {
                ThreadMutation::Settle
            })),
        );
    if section == ThreadSection::Snoozed {
        actions = actions.item(
            item("Wake thread")
                .icon(lucide::CLOCK)
                .on_select(mutate(ThreadMutation::Wake)),
        );
    } else if active
        .is_some_and(|run| run.status == RunStatus::Starting || !run.approvals.is_empty())
    {
        actions = actions.item(item("Snooze").icon(lucide::CLOCK));
    } else {
        let mut choices = menu().min_width(164.0);
        for (label, at) in snooze::presets(now) {
            choices = choices.item(item(label).on_select(mutate(ThreadMutation::Snooze(at))));
        }
        choices = choices
            .separator()
            .item(
                item("Custom…").on_select(SidebarMessage::Menu(Message::Dialog(
                    dialog::Open::Snooze {
                        thread_id: thread.id.clone(),
                    },
                ))),
            );
        actions = actions.sub_with_icon(lucide::CLOCK, "Snooze", choices);
    }
    let regenerate = if view.regenerating.contains(&thread.id) {
        item("Regenerating…").icon(lucide::REFRESH_CW)
    } else {
        item("Regenerate title")
            .icon(lucide::REFRESH_CW)
            .on_select(SidebarMessage::Menu(Message::Regenerate(thread.id.clone())))
    };
    let unread = thread.metadata.unread;
    let (filter_label, next_filter) = if filter == Some(project.id.as_str()) {
        ("Show all projects".to_owned(), None)
    } else {
        (
            format!("Filter by {}", short(&project.title, 28)),
            Some(project.id.clone()),
        )
    };
    let archive = item(if archived {
        "Restore thread"
    } else {
        "Archive thread"
    })
    .icon(if archived {
        lucide::ARCHIVE_RESTORE
    } else {
        lucide::ARCHIVE
    });
    let archive = if archived || active.is_none() {
        archive.on_select(mutate(ThreadMutation::Archive(!archived)))
    } else {
        archive
    };
    actions
        .separator()
        .item(
            item("Rename thread")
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
                "Mark as read"
            } else {
                "Mark unread"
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
            "Copy",
            copy_items(thread, project, view, branch),
        )
        .item(item("Project settings").icon(lucide::SETTINGS))
        .separator()
        .item(archive)
        .item(
            item("Delete")
                .icon(lucide::TRASH_2)
                .destructive()
                .on_select(SidebarMessage::Menu(Message::Dialog(
                    dialog::Open::Delete {
                        thread_id: thread.id.clone(),
                        title: thread.title.clone(),
                    },
                ))),
        )
}

fn copy_items<'a>(
    thread: &Thread,
    project: &Project,
    view: &View<'_>,
    branch: Option<&str>,
) -> Menu<'a, SidebarMessage> {
    let copy = |value| SidebarMessage::Menu(Message::Copy(value));
    let branch = thread.branch.as_deref().or(branch);
    let branch_item = item("Branch").icon(lucide::GIT_BRANCH);
    let thread_item = item("Thread").icon(lucide::MESSAGE_SQUARE);
    menu()
        .item(
            item("Path")
                .icon(lucide::FOLDER)
                .on_select(copy(project.root.to_string_lossy().into_owned())),
        )
        .item(if let Some(branch) = branch {
            branch_item.on_select(copy(branch.to_owned()))
        } else {
            branch_item
        })
        .item(if let Some(environment) = view.environment {
            thread_item.on_select(copy(environment.thread_reference(&thread.id)))
        } else {
            thread_item
        })
        .item(
            item("Thread ID")
                .icon(lucide::HASH)
                .on_select(copy(thread.id.clone())),
        )
}
