use std::collections::{BTreeMap, HashSet};

use iced::{
    Center, ContentFit, Element, Fill, Right,
    widget::{Space, column, container, image, row, text},
};
use shadcn_iced::{
    attachment::attachment,
    bubble,
    button::Size,
    code_block::code_block,
    icon::lucide,
    tooltip::tooltip,
    trace::{Status, trace, trace_line},
};
use t3coder_core::orchestration::{
    Activity, ActivityKind, ActivityStatus, Attachment, AttachmentKind, Run, RunStatus,
};
use t3coder_server::local::{
    Session,
    diff::{PatchKind, TurnFile},
};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use uuid::Uuid;

use super::super::gallery;
use super::{Disclosure, ForkButton, Message, navigation};
mod activity;
use crate::app::{
    settings::{Preferences, TimeFormat},
    style::{self, ButtonStyle, Colors},
};

pub(super) struct UserMessage<'a> {
    pub(super) id: &'a str,
    pub(super) text: &'a str,
    pub(super) time: &'a str,
    pub(super) attachments: &'a [Attachment],
    pub(super) show_steer_marker: bool,
}

pub(super) struct Cards<'a> {
    pub(super) selection: &'a super::selection::Document,
    pub(super) preferences: Preferences,
    pub(super) width: f32,
    pub(super) colors: Colors,
}

impl Cards<'_> {
    pub(super) fn pending<'a>(&self, pending: &'a super::PendingMessage) -> Element<'a, Message> {
        let size = self.preferences.typography.chat_size();
        let mut content = column![].spacing(size * 0.8).width(Fill);
        for file in &pending.files {
            let path = file.path();
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            content = content.push(container(text(name).size(size)).align_right(Fill));
        }
        let prompt = self.prompt(
            &pending.thread,
            UserMessage {
                id: &pending.id,
                text: &pending.prompt,
                time: &pending.time,
                attachments: &[],
                show_steer_marker: false,
            },
            None,
            None,
        );
        content
            .push(prompt)
            .push(
                container(activity::animated("Starting…".into(), size, self.colors))
                    .padding([3, 4]),
            )
            .into()
    }

    pub(super) fn prompt<'a>(
        &self,
        thread: &str,
        message: UserMessage<'a>,
        formatted: Option<Element<'a, Message>>,
        session: Option<&Session>,
    ) -> Element<'a, Message> {
        let preferences = self.preferences;
        let width = self.width;
        let cs = self.colors;
        let typography = preferences.typography;
        let size = typography.chat_size();
        let mut card = column![].width(Fill).spacing(size * 0.5).align_x(Right);
        if message.show_steer_marker {
            let label_size = (size * 0.85).max(8.0);
            let marker = row![
                lucide::REDO_2.sized(label_size).color(cs.muted),
                text("Steer").size(label_size).color(cs.muted),
            ]
            .spacing(4)
            .align_y(Center);
            card = card.push(tooltip(
                container(marker).padding([0, 4]),
                "Steered the active turn",
            ));
        }
        if !message.attachments.is_empty() {
            let max_width = (width * 0.78).min(322.0);
            let mut files = column![].align_x(Right).spacing(size * 0.5).width(Fill);
            let mut images = Vec::new();
            let previews: Vec<_> = message
                .attachments
                .iter()
                .map(|file| {
                    let session = session.filter(|_| file.kind == AttachmentKind::Image)?;
                    let thumb = session
                        .attachment_preview(file)
                        .filter(|path| path.is_file());
                    let original = session.attachment_file(file).filter(|path| path.is_file());
                    let path = original.or_else(|| thumb.clone())?;
                    let thumbnail = thumb.unwrap_or_else(|| path.clone());
                    let index = images.len();
                    images.push(gallery::Item {
                        name: file.name.clone(),
                        source: gallery::Source::Attachment(path),
                    });
                    Some((index, thumbnail))
                })
                .collect();
            let images: std::sync::Arc<[_]> = images.into();
            for (file, preview) in message.attachments.iter().zip(previews) {
                if let Some((index, path)) = preview {
                    let thumb = image(path)
                        .width(max_width.min(240.0))
                        .height(144.0)
                        .content_fit(ContentFit::Contain)
                        .border_radius(10.0);
                    files = files.push(gallery::thumbnail(
                        thumb,
                        Message::Inspect(gallery::Selection {
                            items: images.clone(),
                            index,
                        }),
                    ));
                } else {
                    files = files.push(attachment_card(file, session, max_width));
                }
            }
            card = card.push(container(files).align_right(Fill));
        }
        if !message.text.trim().is_empty() {
            let body = formatted.unwrap_or_else(|| {
                self.selection
                    .plain(message.text, size, typography.chat_font.font(), None)
            });
            card = card.push(
                container(body)
                    .max_width(width * 0.8)
                    .padding([size * 0.5, size * 0.8])
                    .style(|theme| {
                        bubble::style(
                            theme,
                            bubble::Variant::Secondary,
                            iced::widget::button::Status::Active,
                        )
                    }),
            );
        }
        let mut meta = row![].spacing(4).align_y(Center);
        let show_time = preferences.show_timestamps && !message.time.is_empty();
        if show_time {
            meta = meta.push(time_label(message.time, preferences.time_format, cs));
        }
        if !message.text.is_empty() {
            meta = meta.push(copy(message.text, "Copy message"));
        }
        if !message.text.is_empty() || show_time {
            card = card.push(meta);
        }
        container(card)
            .id(navigation::message_id(thread, message.id))
            .width(Fill)
            .into()
    }

    pub(super) fn work<'a>(
        &self,
        run: &Run,
        group: usize,
        items: Vec<&'a Activity>,
        live: Option<&Activity>,
        expanded: &HashSet<Disclosure>,
    ) -> Element<'a, Message> {
        let cs = self.colors;
        let font_size = self.preferences.typography.chat_size();
        let selection = self.selection;
        let key = Disclosure::Work(run.id, group);
        let opened = expanded.contains(&key);
        let label: Element<'_, Message> = if let Some(item) = live {
            activity::animated(activity::current(item), font_size, cs)
        } else if items.is_empty() && run.status.is_active() {
            activity::animated(duration(run), font_size, cs)
        } else {
            let title = if items.is_empty() {
                duration(run)
            } else {
                activity::summary(&items)
            };
            text(title).size(font_size).color(cs.muted).into()
        };
        let main: Element<'_, Message> = if items.is_empty() {
            container(label).padding([3, 4]).into()
        } else {
            style::control_with(
                row![
                    label,
                    if opened {
                        lucide::CHEVRON_DOWN
                    } else {
                        lucide::CHEVRON_RIGHT
                    }
                    .sized(13)
                    .color(cs.muted),
                ]
                .align_y(Center)
                .spacing(5),
                ButtonStyle::Quiet,
            )
            .size(Size::Xs)
            .padding_x(4.0)
            .on_press(Message::Toggle(key))
            .into()
        };
        let mut card = column![main].spacing(4).width(Fill);
        if opened {
            card = card.push(
                container(trace(items.into_iter().map(|item| {
                    let icon = match item.kind {
                        ActivityKind::Reasoning => lucide::BRAIN,
                        ActivityKind::Plan => lucide::LIST_CHECKS,
                        ActivityKind::Command => lucide::TERMINAL,
                        ActivityKind::Edit => lucide::FILE_DIFF,
                        ActivityKind::Tool => lucide::WRENCH,
                        ActivityKind::Search => lucide::SEARCH,
                        ActivityKind::Agent => lucide::BOT,
                    };
                    let status = match item.status {
                        ActivityStatus::Completed => Status::Done,
                        ActivityStatus::Running => Status::Running,
                        ActivityStatus::Failed => Status::Error,
                        ActivityStatus::Interrupted => Status::Pending,
                    };
                    let line = trace_line(super::super::sidebar::short(
                        &item.title.replace('\n', " "),
                        85,
                    ))
                    .icon(icon)
                    .status(status);
                    if let Some(detail) = &item.detail {
                        let key = Disclosure::Activity(run.id, item.id.clone());
                        let open = expanded.contains(&key);
                        let detail: Element<'a, Message> = match item.kind {
                            ActivityKind::Command | ActivityKind::Tool | ActivityKind::Edit => {
                                selection.code(
                                    detail,
                                    shadcn_iced::style::text::SM,
                                    code_block(detail)
                                        .title(if item.kind == ActivityKind::Command {
                                            "Output"
                                        } else {
                                            "Details"
                                        })
                                        .wrap(true)
                                        .max_height(240.0)
                                        .copy_button(Message::Copy(detail.clone()), false)
                                        .into(),
                                )
                            }
                            _ => selection.plain(detail, 13.0, iced::Font::DEFAULT, Some(cs.muted)),
                        };
                        line.collapsible(detail)
                            .open(open, move |_| Message::Toggle(key.clone()))
                            .into()
                    } else {
                        line.into()
                    }
                })))
                .padding([6, 4]),
            );
        }
        card.into()
    }
}

fn attachment_card<'a>(
    file: &Attachment,
    session: Option<&Session>,
    width: f32,
) -> Element<'a, Message> {
    attachment(super::super::sidebar::short(&file.name, 38))
        .icon(if file.kind == AttachmentKind::Image {
            lucide::IMAGE
        } else {
            lucide::FILE_TEXT
        })
        .description(file_description(file))
        .width(width.min(257.0))
        .action(style::icon_button(
            lucide::FOLDER_OPEN,
            "Show in folder",
            ButtonStyle::Quiet,
            session.map(|_| Message::RevealAttachment(file.clone())),
        ))
        .into()
}

fn file_description(file: &Attachment) -> String {
    if file.bytes < 1024 {
        format!("{} B", file.bytes)
    } else if file.bytes < 1024 * 1024 {
        format!("{:.1} KB", file.bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", file.bytes as f64 / (1024.0 * 1024.0))
    }
}

pub(super) fn changed_files<'a>(
    run: Uuid,
    files: &'a [TurnFile],
    expanded: &HashSet<Disclosure>,
    chat_size: f32,
    cs: Colors,
) -> Element<'a, Message> {
    let size = (chat_size * 0.94).clamp(8.0, 22.0);
    let gap = (size * 0.44).max(4.0);
    let (added, removed) = totals(files);
    let title = match files.len() {
        0 => "Changed files".into(),
        1 => "1 changed file".into(),
        n => format!("{n} changed files"),
    };
    let mut body = column![
        row![
            text(title)
                .size(chat_size)
                .font(shadcn_iced::font::medium()),
            stats(added, removed, size, cs),
            Space::new().width(Fill),
            style::control_with(
                row![
                    text("Open diff").size(size),
                    lucide::ARROW_UP_RIGHT.sized(size + 1.0)
                ]
                .align_y(Center)
                .spacing(4),
                ButtonStyle::Quiet,
            )
            .size(Size::Xs)
            .padding_x(3.0)
            .on_press(Message::InspectDiff(run, None)),
        ]
        .align_y(Center)
        .spacing(gap * 1.5)
    ]
    .spacing(1);
    let mut groups = BTreeMap::<&str, Vec<(usize, &TurnFile)>>::new();
    for (index, file) in files.iter().enumerate() {
        let group = file.path.rsplit_once('/').map_or("", |(parent, _)| parent);
        groups.entry(group).or_default().push((index, file));
    }
    for (group, rows) in groups {
        let key = Disclosure::Folder(run, group.to_owned());
        let grouped = !group.is_empty() && rows.len() > 1;
        let open = !grouped || expanded.contains(&key);
        if grouped {
            let (added, removed) = rows
                .iter()
                .map(|(_, file)| lines(file))
                .fold((0, 0), |(add, del), (a, d)| (add + a, del + d));
            let label = row![
                if open {
                    lucide::CHEVRON_DOWN
                } else {
                    lucide::CHEVRON_RIGHT
                }
                .sized(size)
                .color(cs.muted),
                lucide::FOLDER.sized(size + 2.0).color(cs.muted),
                container(
                    text(super::super::sidebar::short(group, 64))
                        .size(size)
                        .color(cs.muted)
                        .wrapping(text::Wrapping::None)
                )
                .width(Fill)
                .clip(true),
                stats(added, removed, size, cs),
            ]
            .spacing(gap)
            .align_y(Center)
            .width(Fill);
            body = body.push(change_row(label, Message::Toggle(key), gap));
        }
        if open {
            for (index, file) in rows {
                let name = file.path.rsplit('/').next().unwrap_or(&file.path);
                let (added, removed) = lines(file);
                let label = row![
                    grouped.then(|| Space::new().width(size + 2.0)),
                    lucide::FILE.sized(size + 2.0).color(cs.muted),
                    container(
                        row![
                            text(name)
                                .size(size)
                                .color(cs.text)
                                .wrapping(text::Wrapping::None),
                            (!grouped && !group.is_empty()).then(|| text(group)
                                .size(size * 0.92)
                                .color(cs.muted)
                                .wrapping(text::Wrapping::None)),
                        ]
                        .align_y(Center)
                        .spacing(gap * 1.5)
                    )
                    .width(Fill)
                    .clip(true),
                    stats(added, removed, size, cs),
                ]
                .spacing(gap)
                .align_y(Center)
                .width(Fill);
                body = body.push(tooltip(
                    change_row(label, Message::InspectDiff(run, Some(index)), gap),
                    file.path.as_str(),
                ));
            }
        }
    }
    style::surface(body, cs.muted.scale_alpha(0.055), gap * 1.5)
        .padding([gap, gap * 1.8])
        .width(Fill)
        .into()
}

fn change_row<'a>(
    label: impl Into<Element<'a, Message>>,
    action: Message,
    gap: f32,
) -> Element<'a, Message> {
    shadcn_iced::primitive::Pressable::new(label)
        .focusable(true)
        .width(Fill)
        .padding([gap * 0.7, gap])
        .style(|theme, status| {
            shadcn_iced::button::style(theme, status, shadcn_iced::button::Variant::Ghost)
        })
        .on_press(action)
        .into()
}

fn lines(file: &TurnFile) -> (usize, usize) {
    match file.patch.kind {
        PatchKind::Text { added, removed } => (added, removed),
        _ => (0, 0),
    }
}

fn totals(files: &[TurnFile]) -> (usize, usize) {
    files
        .iter()
        .map(lines)
        .fold((0, 0), |(add, del), (a, d)| (add + a, del + d))
}

fn stats<'a>(added: usize, removed: usize, size: f32, cs: Colors) -> Element<'a, Message> {
    row![
        (added > 0).then(|| text(format!("+{added}"))
            .size(size * 0.94)
            .font(iced::Font::MONOSPACE)
            .color(cs.success)),
        (removed > 0).then(|| text(format!("−{removed}"))
            .size(size * 0.94)
            .font(iced::Font::MONOSPACE)
            .color(cs.danger)),
    ]
    .spacing(5)
    .into()
}

pub(super) fn turn_footer<'a>(
    run: &'a Run,
    thread: &str,
    fork: ForkButton,
    time_format: TimeFormat,
    cs: Colors,
) -> Option<Element<'a, Message>> {
    if run.status.is_active() {
        return None;
    }
    let has_reply = run
        .replies
        .iter()
        .any(|reply| !reply.text.trim().is_empty());
    let at = run
        .completed_at
        .as_deref()
        .into_iter()
        .chain(run.replies.last().map(|reply| reply.created_at.as_str()))
        .chain([run.requested_at.as_str()])
        .find(|at| !at.is_empty());
    if !has_reply && at.is_none() {
        return None;
    }
    let copy = has_reply.then(|| {
        style::icon_button(
            lucide::COPY,
            "Copy turn",
            ButtonStyle::Quiet,
            Some(Message::CopyTurn(run.id)),
        )
    });
    let fork_button = (has_reply
        && run.status == RunStatus::Completed
        && fork != ForkButton::Hidden)
        .then(|| {
            style::icon_button(
                lucide::GIT_FORK,
                if fork == ForkButton::Pending {
                    "Forking…"
                } else {
                    "Fork from this response"
                },
                ButtonStyle::Quiet,
                (fork == ForkButton::Ready).then(|| Message::Fork {
                    thread_id: thread.to_owned(),
                    run_id: run.id,
                }),
            )
        });
    Some(
        row![
            copy,
            fork_button,
            at.map(|at| time_label(at, time_format, cs))
        ]
        .spacing(4)
        .align_y(Center)
        .into(),
    )
}

fn copy<'a>(value: &str, label: &'a str) -> Element<'a, Message> {
    style::icon_button(
        lucide::COPY,
        label,
        ButtonStyle::Quiet,
        Some(Message::Copy(value.to_owned())),
    )
}

fn duration(run: &Run) -> String {
    match run.status {
        RunStatus::Starting => "Starting…".into(),
        RunStatus::Running => "Working…".into(),
        RunStatus::Interrupted => "Stopped".into(),
        RunStatus::Failed => "Failed".into(),
        RunStatus::Completed => {
            let elapsed = OffsetDateTime::parse(&run.requested_at, &Rfc3339).ok().zip(
                run.completed_at
                    .as_deref()
                    .and_then(|end| OffsetDateTime::parse(end, &Rfc3339).ok()),
            );
            let Some((start, end)) = elapsed else {
                return "Completed".into();
            };
            let seconds = (end - start).whole_seconds().max(1);
            if seconds < 60 {
                format!("Worked for {seconds}s")
            } else {
                format!("Worked for {}m {}s", seconds / 60, seconds % 60)
            }
        }
    }
}

fn time_label(at: &str, format: TimeFormat, cs: Colors) -> Element<'_, Message> {
    let Ok(at) = OffsetDateTime::parse(at, &Rfc3339) else {
        return text(at).size(style::TEXT_SIZE).color(cs.muted).into();
    };
    let offset = UtcOffset::local_offset_at(at).unwrap_or(at.offset());
    let local = at.to_offset(offset);
    let clock = format.clock(local);
    let full = format!("{} {} {}", local.date(), local.time(), offset);
    tooltip(text(clock).size(style::TEXT_SIZE).color(cs.muted), full).into()
}
