use ice::orchestration::Project;
use ice_code_server::local::ProviderDriver;
use iced::{
    Center, Element, Fill,
    widget::{button::Status, column, container, row, text},
};
use shadcn_iced::{
    icon::lucide,
    primitive::{Pressable, focus::Ring},
    sidebar::button_style,
    tokens,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{DraftRow, Message, View, short};
use crate::app::{
    brand, i18n,
    style::{self, Colors},
};

fn title(value: &str, color: iced::Color) -> Element<'static, Message> {
    ice_ui::tooltip::tooltip(
        super::super::ellipsized::label(value, color, Fill),
        value.to_owned(),
    )
    .into()
}

pub(super) fn view<'a>(
    entry: &super::list::Entry<'a>,
    context: &View<'a>,
    now: OffsetDateTime,
    menu_open: bool,
    shortcut: Option<String>,
    cs: Colors,
) -> Element<'a, Message> {
    let locale = i18n::current();
    let wt = locale.workbench();
    let thread = entry.thread;
    let project = entry.project;
    let active = thread.runs.last().filter(|run| run.status.is_active());
    let regenerating = context.regenerating.contains(&thread.id);
    let hint = match active {
        _ if regenerating => wt.regenerating_title.into(),
        Some(run) => {
            let started = run
                .started_at
                .as_deref()
                .and_then(|stamp| OffsetDateTime::parse(stamp, &Rfc3339).ok())
                .or_else(|| OffsetDateTime::parse(&run.requested_at, &Rfc3339).ok())
                .unwrap_or(now);
            let duration = locale.relative_elapsed((now - started).whole_seconds(), true);
            locale.working_elapsed(&duration)
        }
        None => locale.relative_elapsed((now - thread.activity_at(now)).whole_seconds(), false),
    };
    let selected = context.thread == Some(thread.id.as_str());
    let directory = project
        .root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&project.title);
    let primary = row![
        style::project_icon_subtle(&project.title, selected || active.is_some()),
        title(&thread.title, cs.text),
        thread
            .metadata
            .unread
            .then(|| lucide::CIRCLE.sized(7).color(cs.accent)),
        match shortcut {
            Some(label) => shortcut_badge(label),
            None => style::ui_text(hint)
                .size(style::scaled(11.0))
                .wrapping(text::Wrapping::None)
                .color(if active.is_some() || regenerating {
                    cs.accent
                } else {
                    cs.muted
                })
                .into(),
        },
    ]
    .align_y(Center)
    .spacing(6);
    let provider = active.map_or(&thread.model, |run| &run.model);
    let meta = row![
        label(directory, style::scaled(11.0), 24, cs.muted),
        provider_icon(&provider.instance_id, cs),
    ]
    .align_y(Center)
    .spacing(6)
    .padding(iced::Padding::ZERO.left(24.0));
    container(pressable(
        column![
            primary,
            entry.hit.as_ref().map(|h| container(
                style::ui_text(h.snippet.clone())
                    .size(style::scaled(11.0))
                    .color(cs.muted)
            )
            .padding(iced::Padding::ZERO.left(24.0))),
            meta,
        ]
        .spacing(3)
        .width(Fill),
        selected,
        menu_open,
        cs,
        entry.target(),
    ))
    .id(format!("thread-row/{}", thread.id))
    .width(Fill)
    .into()
}

pub(super) fn draft<'a>(
    draft: &DraftRow<'_>,
    project: &Project,
    menu_open: bool,
    shortcut: Option<String>,
    cs: Colors,
) -> Element<'a, Message> {
    let primary = row![
        lucide::SQUARE_PEN.sized(13).color(cs.muted),
        title(&draft.preview, cs.text),
        shortcut.map(shortcut_badge),
    ]
    .align_y(Center)
    .spacing(6);
    let meta = row![
        label(&project.title, style::scaled(11.0), 20, cs.muted),
        style::ui_text(i18n::workbench().unsent_draft)
            .size(style::scaled(11.0))
            .color(cs.muted)
            .wrapping(text::Wrapping::None),
    ]
    .align_y(Center)
    .spacing(6)
    .padding(iced::Padding::ZERO.left(19.0));
    pressable(
        column![primary, meta].spacing(3).width(Fill),
        draft.active,
        menu_open,
        cs,
        Message::Project(project.id.clone()),
    )
}

fn shortcut_badge(label: String) -> Element<'static, Message> {
    container(
        style::ui_text(label)
            .size(style::scaled(11.0))
            .wrapping(text::Wrapping::None),
    )
    .center_y(style::scaled(16.0))
    .padding([0, 4])
    .style(shadcn_iced::kbd::style)
    .into()
}

fn pressable<'a>(
    content: impl Into<Element<'a, Message>>,
    selected: bool,
    menu_open: bool,
    cs: Colors,
    message: Message,
) -> Element<'a, Message> {
    Pressable::new(content)
        .width(Fill)
        .padding([6, 8])
        .focusable(true)
        .style(move |theme, status| {
            let mut style = button_style(theme, status, selected);
            if menu_open || status == Status::Pressed {
                style.background = Some(cs.selected.into());
                let opacity = if status == Status::Pressed {
                    0.75
                } else {
                    0.48
                };
                style.border = style.border.color(cs.accent.scale_alpha(opacity)).width(1);
            }
            style
        })
        .ring(|theme, _, focused| {
            let theme = tokens(theme);
            focused.then(|| Ring {
                color: theme.palette.sidebar_ring.scale_alpha(0.5),
                width: 2.0,
                radius: theme.radius_md().into(),
            })
        })
        .on_press(message)
        .into()
}

fn label(
    value: &str,
    size: f32,
    max_chars: usize,
    color: iced::Color,
) -> Element<'static, Message> {
    container(
        style::ui_text(short(value, max_chars))
            .size(size)
            .color(color)
            .wrapping(text::Wrapping::None),
    )
    .width(Fill)
    .clip(true)
    .into()
}

fn provider_icon(instance_id: &str, cs: Colors) -> Element<'static, Message> {
    let driver = match instance_id {
        "codex" => Some(ProviderDriver::Codex),
        "claude" => Some(ProviderDriver::Claude),
        "opencode" => Some(ProviderDriver::OpenCode),
        "pi" => Some(ProviderDriver::Pi),
        "antigravity" => Some(ProviderDriver::Antigravity),
        _ => None,
    };
    brand::provider_icon(driver, cs.muted, 13)
}
