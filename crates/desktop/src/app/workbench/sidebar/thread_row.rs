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
use t3coder_core::orchestration::Project;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{DraftRow, Message, View, short};
use crate::app::{
    brand,
    style::{self, Colors},
};

fn title(value: &str, color: iced::Color) -> Element<'static, Message> {
    shadcn_iced::tooltip::tooltip(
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
    let thread = entry.thread;
    let project = entry.project;
    let active = thread.runs.last().filter(|run| run.status.is_active());
    let regenerating = context.regenerating.contains(&thread.id);
    let hint = match active {
        _ if regenerating => "Regenerating title…".into(),
        Some(run) => {
            let started = run
                .started_at
                .as_deref()
                .and_then(|stamp| OffsetDateTime::parse(stamp, &Rfc3339).ok())
                .or_else(|| OffsetDateTime::parse(&run.requested_at, &Rfc3339).ok())
                .unwrap_or(now);
            let duration = elapsed((now - started).whole_seconds(), true);
            format!("Working {duration}")
        }
        None => elapsed((now - thread.activity_at(now)).whole_seconds(), false),
    };
    let directory = project
        .root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&project.title);
    let header = row![
        style::project_icon(&project.title),
        label(directory, 12, 20, cs.muted),
        match shortcut {
            Some(label) => shortcut_badge(label),
            None => text(hint)
                .size(11)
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
    .spacing(5);
    let environment = context
        .environment
        .map_or("Local", |identity| identity.name.as_str());
    let provider = active.map_or(&thread.model, |run| &run.model);
    let footer = row![
        lucide::MONITOR.sized(12).color(cs.muted),
        label(environment, 11, 28, cs.muted),
        provider_icon(&provider.instance_id, cs),
    ]
    .align_y(Center)
    .spacing(5);
    let title = row![
        title(&thread.title, cs.text),
        thread
            .metadata
            .unread
            .then(|| lucide::CIRCLE.sized(8).color(cs.accent)),
    ]
    .align_y(Center)
    .spacing(5);
    let selected = context.thread == Some(thread.id.as_str());
    container(pressable(
        column![
            header,
            title,
            entry
                .hit
                .as_ref()
                .map(|h| text(h.snippet.clone()).size(11).color(cs.muted)),
            footer
        ]
        .spacing(4)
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
    let header = row![
        lucide::SQUARE_PEN.sized(12).color(cs.muted),
        style::project_icon(&project.title),
        label(&project.title, 12, 24, cs.muted),
        shortcut.map(shortcut_badge),
    ]
    .align_y(Center)
    .spacing(5);
    pressable(
        column![
            header,
            title(&draft.preview, cs.text),
            text("Unsent draft").size(11).color(cs.muted),
        ]
        .spacing(4)
        .width(Fill),
        draft.active,
        menu_open,
        cs,
        Message::Project(project.id.clone()),
    )
}

fn shortcut_badge(label: String) -> Element<'static, Message> {
    container(text(label).size(11).wrapping(text::Wrapping::None))
        .center_y(16)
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
        .padding([5, 7])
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
    size: u32,
    max_chars: usize,
    color: iced::Color,
) -> Element<'static, Message> {
    container(
        text(short(value, max_chars))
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

fn elapsed(seconds: i64, working: bool) -> String {
    let seconds = seconds.max(0);
    match seconds {
        0..=59 if working => format!("{seconds}s"),
        0..=59 => "Now".into(),
        60..=3599 => format!("{}m", seconds / 60),
        3600..=86399 => format!("{}h", seconds / 3600),
        _ if working => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}
