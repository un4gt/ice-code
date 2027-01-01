use ice_desktop_client::preferences::{Preferences, TimeFormat};
use std::collections::{BTreeMap, HashMap, HashSet};

use ice::orchestration::{
    Activity, ActivityKind, ActivityStatus, AssistantMessage, Attachment, AttachmentKind,
    DelegatedTask, ModelSelection, ModelSpeed, Run, RunStatus, SteerReceipt, Thread,
};
use ice::provider::ProviderCatalogs;
use ice_ui::Element;
use ice_ui::tooltip::tooltip;
use ice_workspace::attachments::Storage;
use iced::{
    Center, ContentFit, Fill, Length, Right,
    alignment::Horizontal,
    widget::{Space, column, container, image, row, text},
};
use shadcn_iced::{attachment::attachment, button::Size, icon::lucide};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use uuid::Uuid;

use super::super::gallery;
use super::{
    AttachmentPreview, ChangedFileSummary, Disclosure, ForkButton, Message,
    hover_reveal::HoverReveal, navigation,
};
mod activity;
pub(super) mod mcp_presentation;
mod prompt_body;
pub(super) mod subagent;
use crate::{
    i18n, motion,
    style::{self, ButtonStyle, Colors},
};

pub(super) struct UserMessage<'a> {
    pub(super) id: &'a str,
    pub(super) text: &'a str,
    pub(super) time: &'a str,
    pub(super) attachments: &'a [Attachment],
    pub(super) edit_run: Option<Uuid>,
    pub(super) show_steer_marker: bool,
    pub(super) receipt: Option<SteerReceipt>,
    pub(super) restore_run: Option<Uuid>,
}

pub(super) struct Cards<'a> {
    pub(super) selection: &'a super::selection::Document,
    pub(super) expanded: &'a HashSet<Disclosure>,
    pub(super) disclosures: &'a motion::SpringMap<Disclosure>,
    pub(super) attachments: &'a HashMap<Uuid, AttachmentPreview>,
    pub(super) preferences: Preferences,
    pub(super) width: f32,
    pub(super) colors: Colors,
}

impl Cards<'_> {
    pub(super) fn pending<'a>(
        &self,
        pending: &'a super::PendingMessage,
        formatted: Option<Element<'a, Message>>,
    ) -> Element<'a, Message> {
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
                edit_run: None,
                show_steer_marker: false,
                receipt: None,
                restore_run: None,
            },
            formatted,
            None,
        );
        content
            .push(prompt)
            .push(
                container(activity::animated(
                    i18n::transcript().starting.into(),
                    size,
                    self.colors,
                ))
                .padding([3, 4]),
            )
            .into()
    }

    pub(super) fn prompt<'a>(
        &self,
        thread: &str,
        message: UserMessage<'a>,
        formatted: Option<Element<'a, Message>>,
        session: Option<Storage<'_>>,
    ) -> Element<'a, Message> {
        let tt = i18n::transcript();
        let preferences = self.preferences;
        let width = self.width;
        let cs = self.colors;
        let typography = preferences.typography;
        let size = typography.chat_size();
        let mut card = column![].spacing(size * 0.5).align_x(Right);
        if message.show_steer_marker || message.receipt.is_some() {
            let (label, hint) = match message.receipt {
                Some(SteerReceipt::Submitted) => (tt.steer_submitted, tt.steer_receipt_hint),
                Some(SteerReceipt::Included) => (tt.steer_included, tt.steer_receipt_hint),
                None => (tt.steer, tt.steered_active_turn),
            };
            let label_size = (size * 0.85).max(8.0);
            let marker = row![
                lucide::REDO_2.sized(label_size).color(cs.muted),
                text(label).size(label_size).color(cs.muted),
            ]
            .spacing(4)
            .align_y(Center);
            let mut status = row![tooltip(container(marker).padding([0, 4]), hint)].align_y(Center);
            if let Some(run_id) = message.restore_run {
                status = status.push(tooltip(
                    style::control(tt.restore_follow_up, ButtonStyle::Quiet)
                        .text_size(12.0)
                        .on_press(Message::RestoreFollowUp {
                            thread_id: thread.to_owned(),
                            run_id,
                            message_id: message.id.to_owned(),
                        }),
                    tt.restore_hint,
                ));
            }
            card = card.push(status);
        }
        if !message.attachments.is_empty() {
            enum AttachmentTile {
                Ready { index: usize, handle: image::Handle },
                Loading,
                Card,
            }

            let available = (width * 0.78).max(1.0);
            let gap = size * 0.5;
            let mut files = column![].align_x(Right).spacing(gap);
            let mut images = Vec::new();
            let previews: Vec<_> = message
                .attachments
                .iter()
                .map(|file| {
                    let Some(session) = session.filter(|_| file.kind == AttachmentKind::Image)
                    else {
                        return AttachmentTile::Card;
                    };
                    match self.attachments.get(&file.id) {
                        Some(AttachmentPreview::Ready(resolved)) => {
                            let index = images.len();
                            images.push(gallery::Item {
                                name: file.name.clone(),
                                source: gallery::Source::Attachment(resolved.original.clone()),
                            });
                            AttachmentTile::Ready {
                                index,
                                handle: resolved.thumbnail.clone(),
                            }
                        }
                        Some(AttachmentPreview::Loading(_)) => AttachmentTile::Loading,
                        Some(AttachmentPreview::Unavailable) => AttachmentTile::Card,
                        None => {
                            let thumb = session
                                .attachment_preview(file)
                                .filter(|path| path.is_file());
                            let original =
                                session.attachment_file(file).filter(|path| path.is_file());
                            let Some(path) = original.or_else(|| thumb.clone()) else {
                                return AttachmentTile::Card;
                            };
                            let thumbnail = thumb.unwrap_or_else(|| path.clone());
                            let index = images.len();
                            images.push(gallery::Item {
                                name: file.name.clone(),
                                source: gallery::Source::Attachment(path),
                            });
                            AttachmentTile::Ready {
                                index,
                                handle: image::Handle::from_path(thumbnail),
                            }
                        }
                    }
                })
                .collect();
            let images: std::sync::Arc<[_]> = images.into();
            // Fit consecutive pictures across the message, keeping a usable size
            // on narrow panels. Loading tiles occupy the same space as previews.
            let count = previews
                .iter()
                .filter(|tile| !matches!(tile, AttachmentTile::Card))
                .count();
            let columns = (((available + gap) / (112.0 + gap)).floor() as usize)
                .min(count)
                .max(1);
            let tile_width = ((available + gap) / columns as f32 - gap).min(240.0);
            let tile_height = tile_width.min(144.0);
            let mut thumbnails = Vec::new();
            for (file, preview) in message.attachments.iter().zip(previews) {
                match preview {
                    AttachmentTile::Ready { index, handle } => {
                        let thumb = image(handle)
                            .width(tile_width)
                            .height(tile_height)
                            .content_fit(ContentFit::Contain)
                            .border_radius(10.0);
                        thumbnails.push(gallery::thumbnail(
                            thumb,
                            Message::Inspect(gallery::Selection {
                                items: images.clone(),
                                index,
                            }),
                        ));
                    }
                    AttachmentTile::Loading => {
                        thumbnails.push(
                            style::surface(Space::new(), cs.selected, 10.0)
                                .width(tile_width)
                                .height(tile_height)
                                .into(),
                        );
                    }
                    AttachmentTile::Card => {
                        if !thumbnails.is_empty() {
                            files = files.push(row(std::mem::take(&mut thumbnails)).spacing(gap));
                        }
                        files = files.push(attachment_card(file, session, available));
                    }
                }
                if thumbnails.len() == columns {
                    files = files.push(row(std::mem::take(&mut thumbnails)).spacing(gap));
                }
            }
            if !thumbnails.is_empty() {
                files = files.push(row(thumbnails).spacing(gap));
            }
            card = card.push(files);
        }
        if !message.text.trim().is_empty() {
            let body = formatted.unwrap_or_else(|| {
                super::selection::body_text(
                    cs,
                    self.selection
                        .plain(message.text, size, typography.chat_font.font(), None),
                )
            });
            // In a shrink-wrapped column, Iced would size a fill-width code block
            // from its siblings (the Steer label, or nothing for a regular prompt).
            let max_width = width * 0.8;
            let bubble_width = if body.as_widget().size_hint().width.is_fill() {
                Length::Fixed(max_width)
            } else {
                Length::Shrink
            };
            let key = Disclosure::Prompt(message.id.to_owned());
            let expanded = self.expanded.contains(&key);
            let body = prompt_body::view(body, key, expanded, cs);
            card = card.push(
                container(body)
                    .width(bubble_width)
                    .max_width(max_width)
                    .padding([size * 0.5, size * 0.8])
                    .style(move |_| container::Style {
                        background: Some(cs.message_surface.into()),
                        text_color: Some(cs.message_foreground),
                        border: iced::border::rounded(style::Radius::XL),
                        ..Default::default()
                    }),
            );
        }
        let show_time = preferences.show_timestamps && !message.time.is_empty();
        let time = show_time.then(|| time_label(message.time, preferences.time_format, cs));
        let edit = message.edit_run.map(|run_id| {
            style::icon_button(
                lucide::PENCIL,
                tt.edit_from_here,
                ButtonStyle::Quiet,
                Some(Message::Fork {
                    thread_id: thread.to_owned(),
                    point: ice::client::ForkPoint::BeforeRun { run_id },
                }),
            )
        });
        let copy = (!message.text.is_empty()).then(|| {
            copy(
                &ice::prompt_context::readable(message.text),
                tt.copy_message,
            )
        });
        let content: Element<'a, Message> = if edit.is_some() || copy.is_some() {
            HoverReveal::new(card, row![edit, copy].align_y(Center).spacing(2))
                .pinned(time)
                .width(Length::Shrink)
                .align(Horizontal::Right)
                .spacing(size * 0.5)
                .footer_spacing(4.0)
                .into()
        } else {
            if let Some(time) = time {
                card = card.push(time);
            }
            card.into()
        };
        container(content)
            .id(navigation::message_id(thread, message.id))
            .align_right(Fill)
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
        let key = Disclosure::Work(run.id, group);
        let opened = expanded.contains(&key);
        let progress = self.disclosures.progress(&key, opened);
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
            text(title)
                .size(font_size)
                .color(cs.muted)
                .wrapping(text::Wrapping::None)
                .into()
        };
        let label = container(label).clip(true);
        let main: Element<'_, Message> = if items.is_empty() {
            container(label).padding([3, 4]).into()
        } else {
            let arrow = if opened {
                lucide::CHEVRON_DOWN
            } else {
                lucide::CHEVRON_RIGHT
            };
            shadcn_iced::primitive::Pressable::new(
                row![label, arrow.sized(font_size).color(cs.muted)]
                    .align_y(Center)
                    .spacing(font_size * 0.4),
            )
            .padding([font_size * 0.25, 4.0])
            .focusable(true)
            .style(|theme, status| {
                shadcn_iced::button::style(theme, status, shadcn_iced::button::Variant::Ghost)
            })
            .on_press(Message::Toggle(key))
            .into()
        };
        let mut card = column![main].spacing(font_size * 0.3).width(Fill);
        if !items.is_empty() && (opened || progress > 0.001) {
            let entries = items
                .into_iter()
                .map(|item| activity::entry(self, item, run.id, expanded));
            let body = iced::widget::Column::with_children(entries)
                .padding([0, 4])
                .width(Fill);
            card = card.push(motion::collapse(progress, opened, body).fade(true));
        }
        card.into()
    }

    pub(super) fn model_change<'a>(
        &self,
        previous: &Run,
        current: &Run,
        providers: Option<&ProviderCatalogs>,
    ) -> Option<Element<'a, Message>> {
        let (from, to) = model_change_labels(previous, current, providers)?;
        let size = (self.preferences.typography.chat_size() * 0.85).clamp(11.0, 12.5);
        let label = text(format!("{from} → {to}"))
            .size(size)
            .color(self.colors.muted)
            .wrapping(text::Wrapping::None);
        Some(timeline_divider(label, self.colors))
    }

    pub(super) fn notice<'a>(
        &self,
        run_id: Uuid,
        item: &'a Activity,
        expanded: &HashSet<Disclosure>,
    ) -> Element<'a, Message> {
        let cs = self.colors;
        let tt = i18n::transcript();
        let size = (self.preferences.typography.chat_size() * 0.88).clamp(11.5, 13.0);
        if let ActivityKind::ProviderRetry(retry) = item.kind {
            let (icon, color) = match item.status {
                ActivityStatus::Running => (lucide::REFRESH_CW, cs.text),
                ActivityStatus::Completed => (lucide::CHECK, cs.muted),
                ActivityStatus::Failed => (lucide::CIRCLE_ALERT, cs.danger),
                ActivityStatus::Interrupted => (lucide::CIRCLE_STOP, cs.muted),
            };
            let label = i18n::current().provider_retry(retry, item.status);
            return row![
                icon.sized(size).color(color),
                text(label).size(size).color(color)
            ]
            .align_y(Center)
            .spacing(6)
            .width(Fill)
            .into();
        }
        let (color, label): (iced::Color, Element<'a, Message>) = match item.status {
            ActivityStatus::Running => {
                return timeline_divider(
                    activity::animated(tt.compacting_context.into(), size, cs),
                    cs,
                );
            }
            ActivityStatus::Completed => (
                cs.muted,
                text(tt.context_compacted)
                    .size(size)
                    .color(cs.muted)
                    .wrapping(text::Wrapping::None)
                    .into(),
            ),
            ActivityStatus::Failed => (
                cs.danger,
                text(tt.context_compaction_failed)
                    .size(size)
                    .color(cs.danger)
                    .wrapping(text::Wrapping::None)
                    .into(),
            ),
            ActivityStatus::Interrupted => {
                let muted = cs.muted.scale_alpha(0.65);
                (
                    muted,
                    text(tt.context_compaction_stopped)
                        .size(size)
                        .color(muted)
                        .wrapping(text::Wrapping::None)
                        .into(),
                )
            }
        };
        let detail = item
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|detail| !detail.is_empty());
        let mut center = row![lucide::MINIMIZE_2.sized(size).color(color), label]
            .align_y(Center)
            .spacing(6);
        let Some(detail) = detail else {
            return timeline_divider(center, cs);
        };
        let key = Disclosure::Activity(run_id, item.id.clone());
        let open = expanded.contains(&key);
        let progress = self.disclosures.progress(&key, open);
        let arrow = if open {
            lucide::CHEVRON_DOWN
        } else {
            lucide::CHEVRON_RIGHT
        };
        center = center.push(arrow.sized(size).color(color));
        let toggle = shadcn_iced::primitive::Pressable::new(center)
            .padding([2.0, 6.0])
            .focusable(true)
            .style(|theme, status| {
                shadcn_iced::button::style(theme, status, shadcn_iced::button::Variant::Ghost)
            })
            .on_press(Message::Toggle(key));
        let divider = timeline_divider(toggle, cs);
        if !open && progress <= 0.001 {
            return divider;
        }
        let body = style::surface(
            self.selection.plain(
                detail,
                (size - 0.5).max(10.5),
                self.preferences.typography.chat_font.font(),
                Some(if item.status == ActivityStatus::Failed {
                    cs.danger
                } else {
                    cs.muted
                }),
            ),
            cs.surface,
            8.0,
        )
        .padding([8, 11])
        .width(Fill);
        column![divider, motion::collapse(progress, open, body).fade(true)]
            .spacing(6)
            .width(Fill)
            .into()
    }

    pub(super) fn subagent_card<'a>(
        &self,
        task: &'a DelegatedTask,
        child: &'a Thread,
    ) -> Element<'a, Message> {
        subagent::card(
            task,
            child,
            self.preferences.typography.chat_size(),
            self.colors,
        )
    }

    pub(super) fn turn_work_header<'a>(&self, run: &'a Run, opened: bool) -> Element<'a, Message> {
        let cs = self.colors;
        let size = self.preferences.typography.chat_size();
        let arrow = if opened {
            lucide::CHEVRON_DOWN
        } else {
            lucide::CHEVRON_RIGHT
        };
        let left = shadcn_iced::primitive::Pressable::new(
            row![
                text(duration(run))
                    .size(size)
                    .color(cs.muted)
                    .wrapping(text::Wrapping::None),
                arrow.sized(size).color(cs.muted),
            ]
            .align_y(Center)
            .spacing(size * 0.35),
        )
        .padding([size * 0.2, 4.0])
        .focusable(true)
        .style(|theme, status| {
            shadcn_iced::button::style(theme, status, shadcn_iced::button::Variant::Ghost)
        })
        .on_press(Message::Toggle(Disclosure::TurnWork(run.id)));

        let at = run
            .completed_at
            .as_deref()
            .into_iter()
            .chain(run.replies.last().map(|reply| reply.created_at.as_str()))
            .chain([run.requested_at.as_str()])
            .find(|at| !at.is_empty());

        let header = row![
            left,
            Space::new().width(Fill),
            at.map(|at| time_label(at, self.preferences.time_format, cs)),
        ]
        .align_y(Center)
        .width(Fill);

        if opened {
            column![
                header,
                container(Space::new().width(Fill).height(1.0)).style(move |theme| {
                    let tokens = shadcn_iced::theme::tokens(theme);
                    container::Style {
                        background: Some(tokens.palette.border.scale_alpha(0.55).into()),
                        ..Default::default()
                    }
                }),
            ]
            .spacing(6)
            .width(Fill)
            .into()
        } else {
            header.into()
        }
    }
}

fn divider_rule<'a, M: 'a>(cs: Colors) -> Element<'a, M> {
    container(Space::new().width(Fill).height(1.0))
        .style(move |_| container::Style {
            background: Some(cs.line.scale_alpha(0.75).into()),
            ..Default::default()
        })
        .into()
}

fn timeline_divider<'a, M: 'a>(center: impl Into<Element<'a, M>>, cs: Colors) -> Element<'a, M> {
    container(
        row![divider_rule(cs), center.into(), divider_rule(cs)]
            .align_y(Center)
            .spacing(12)
            .width(Fill),
    )
    .padding([4, 0])
    .width(Fill)
    .into()
}

fn model_change_labels(
    previous: &Run,
    current: &Run,
    providers: Option<&ProviderCatalogs>,
) -> Option<(String, String)> {
    if previous.model == current.model
        && previous.options.reasoning_effort == current.options.reasoning_effort
        && previous.options.speed == current.options.speed
    {
        return None;
    }
    let (prev_name, prev_provider) = resolve_model_name(&previous.model, providers);
    let (curr_name, curr_provider) = resolve_model_name(&current.model, providers);
    let disambiguate_provider =
        previous.model.instance_id != current.model.instance_id && prev_name == curr_name;
    let show_speed = previous.options.speed != current.options.speed
        || previous.options.speed == Some(ModelSpeed::Fast)
        || current.options.speed == Some(ModelSpeed::Fast);
    let from = format_model_label(
        prev_name,
        disambiguate_provider.then_some(prev_provider),
        previous,
        show_speed,
    );
    let to = format_model_label(
        curr_name,
        disambiguate_provider.then_some(curr_provider),
        current,
        show_speed,
    );
    (from != to).then_some((from, to))
}

fn resolve_model_name<'a>(
    selection: &'a ModelSelection,
    providers: Option<&'a ProviderCatalogs>,
) -> (&'a str, &'a str) {
    let Some(catalog) = providers.and_then(|catalogs| catalogs.get(&selection.instance_id)) else {
        return (selection.model.as_str(), selection.instance_id.as_str());
    };
    let name = catalog
        .models
        .iter()
        .find(|entry| entry.matches_slug(&selection.model))
        .map_or(selection.model.as_str(), |entry| entry.name.as_str());
    let provider = if catalog.display_name.trim().is_empty() {
        selection.instance_id.as_str()
    } else {
        catalog.display_name.as_str()
    };
    (name, provider)
}

fn format_model_label(name: &str, provider: Option<&str>, run: &Run, show_speed: bool) -> String {
    let locale = i18n::current();
    let mut parts = Vec::with_capacity(4);
    if let Some(provider) = provider {
        parts.push(format!("{provider} · {name}"));
    } else {
        parts.push(name.to_owned());
    }
    if let Some(effort) = run
        .options
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|effort| !effort.is_empty())
    {
        parts.push(locale.effort_label(effort));
    }
    if show_speed {
        let ct = locale.composer();
        match run.options.speed {
            Some(ModelSpeed::Fast) => parts.push(ct.speed_fast.to_owned()),
            Some(ModelSpeed::Standard) | None => parts.push(ct.speed_standard.to_owned()),
        }
    }
    parts.join(" ")
}

fn attachment_card<'a>(
    file: &Attachment,
    session: Option<Storage<'_>>,
    width: f32,
) -> Element<'a, Message> {
    attachment(ice_desktop_client::short(&file.name, 38))
        .icon(if file.kind == AttachmentKind::Image {
            lucide::IMAGE
        } else {
            lucide::FILE_TEXT
        })
        .description(file_description(file))
        .width(width.min(257.0))
        .action(style::icon_button(
            lucide::FOLDER_OPEN,
            i18n::transcript().show_in_folder,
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
    files: &'a [ChangedFileSummary],
    expanded: &HashSet<Disclosure>,
    disclosures: &motion::SpringMap<Disclosure>,
    chat_size: f32,
    cs: Colors,
) -> Element<'a, Message> {
    let locale = i18n::current();
    let tt = locale.transcript();
    let size = (chat_size * 0.94).clamp(8.0, 22.0);
    let gap = (size * 0.44).max(4.0);
    let (added, removed) = totals(files);
    let title = locale.changed_files_count(files.len());
    let mut body = column![
        row![
            text(title)
                .size(chat_size)
                .font(shadcn_iced::font::medium()),
            stats(added, removed, size, cs),
            Space::new().width(Fill),
            style::control_with(
                row![
                    text(tt.open_diff).size(size),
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
        .spacing(gap * 1.5),
    ]
    .spacing(1);
    let mut groups = BTreeMap::<&str, Vec<(usize, &ChangedFileSummary)>>::new();
    for (index, file) in files.iter().enumerate() {
        let group = file.path.rsplit_once('/').map_or("", |(parent, _)| parent);
        groups.entry(group).or_default().push((index, file));
    }
    for (group, rows) in groups {
        let key = Disclosure::Folder(run, group.to_owned());
        let grouped = !group.is_empty() && rows.len() > 1;
        let open = !grouped || expanded.contains(&key);
        let progress = if grouped {
            disclosures.progress(&key, open)
        } else {
            1.0
        };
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
                    text(ice_desktop_client::short(group, 64))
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
        if open || progress > 0.001 {
            let mut entries = Vec::with_capacity(rows.len());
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
                entries.push(
                    tooltip(
                        change_row(label, Message::InspectDiff(run, Some(index)), gap),
                        file.path.as_str(),
                    )
                    .into(),
                );
            }
            if grouped {
                body = body.push(
                    motion::collapse(
                        progress,
                        open,
                        iced::widget::Column::with_children(entries)
                            .spacing(1)
                            .width(Fill),
                    )
                    .fade(true),
                );
            } else {
                body = body.extend(entries);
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

fn lines(file: &ChangedFileSummary) -> (usize, usize) {
    (file.added, file.removed)
}

fn totals(files: &[ChangedFileSummary]) -> (usize, usize) {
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
    reply: &'a AssistantMessage,
    thread: &str,
    fork: ForkButton,
    time_format: TimeFormat,
    cs: Colors,
) -> Element<'a, Message> {
    let at = run
        .completed_at
        .as_deref()
        .into_iter()
        .chain([reply.created_at.as_str(), run.requested_at.as_str()])
        .find(|at| !at.is_empty());
    let tt = i18n::transcript();
    let copy = style::icon_button(
        lucide::COPY,
        tt.copy_turn,
        ButtonStyle::Quiet,
        Some(Message::CopyTurn(run.id)),
    );
    let fork_button =
        (run.status == RunStatus::Completed && fork != ForkButton::Hidden).then(|| {
            style::icon_button(
                lucide::GIT_FORK,
                if fork == ForkButton::Pending {
                    tt.forking
                } else {
                    tt.fork_from_response
                },
                ButtonStyle::Quiet,
                matches!(fork, ForkButton::Ready | ForkButton::ReadyWithEdit).then(|| {
                    Message::Fork {
                        thread_id: thread.to_owned(),
                        point: run.id.into(),
                    }
                }),
            )
        });
    row![
        copy,
        fork_button,
        at.map(|at| time_label(at, time_format, cs))
    ]
    .spacing(4)
    .align_y(Center)
    .into()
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
    let locale = i18n::current();
    let tt = locale.transcript();
    let elapsed_seconds = || {
        let start = run.started_at.as_deref().unwrap_or(&run.requested_at);
        let elapsed = OffsetDateTime::parse(start, &Rfc3339).ok().zip(
            run.completed_at
                .as_deref()
                .and_then(|end| OffsetDateTime::parse(end, &Rfc3339).ok()),
        );
        let (start, end) = elapsed?;
        Some((end - start).whole_seconds().max(1))
    };
    match run.status {
        RunStatus::Starting => tt.starting.into(),
        RunStatus::Running => tt.working.into(),
        RunStatus::Interrupted => elapsed_seconds()
            .map(|seconds| locale.stopped_after(seconds))
            .unwrap_or_else(|| tt.stopped.into()),
        RunStatus::Failed => elapsed_seconds()
            .map(|seconds| locale.failed_after(seconds))
            .unwrap_or_else(|| tt.failed.into()),
        RunStatus::Completed => elapsed_seconds()
            .map(|seconds| locale.worked_for(seconds))
            .unwrap_or_else(|| tt.completed.into()),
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
