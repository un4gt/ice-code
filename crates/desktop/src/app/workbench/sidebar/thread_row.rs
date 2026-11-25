use std::sync::LazyLock;

use iced::{
    Center, Element, Fill,
    widget::{column, container, row, svg, text},
};
use shadcn_iced::{
    icon::lucide,
    primitive::{Pressable, focus::Ring},
    sidebar::button_style,
    tokens,
};
use t3coder_core::orchestration::{Project, Thread};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{Message, View, short};
use crate::app::style::{self, Colors};

pub(super) fn view<'a>(
    thread: &'a Thread,
    project: &'a Project,
    context: &View<'a>,
    now: OffsetDateTime,
    cs: Colors,
) -> Element<'a, Message> {
    let active = thread.runs.last().filter(|run| run.status.is_active());
    let hint = match active {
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
        style::project_icon(&project.title).size(shadcn_iced::avatar::Size::Sm),
        label(directory, 12, 20, cs.muted),
        text(hint)
            .size(11)
            .wrapping(text::Wrapping::None)
            .color(if active.is_some() {
                cs.accent
            } else {
                cs.muted
            }),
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
        label(&thread.title, 14, 33, cs.text),
        thread
            .metadata
            .unread
            .then(|| lucide::CIRCLE.sized(8).color(cs.accent)),
    ]
    .align_y(Center)
    .spacing(5);
    let selected = context.thread == Some(thread.id.as_str());
    Pressable::new(column![header, title, footer].spacing(4).width(Fill))
        .width(Fill)
        .padding([7, 9])
        .focusable(true)
        .style(move |theme, status| button_style(theme, status, selected))
        .ring(|theme, _, focused| {
            let theme = tokens(theme);
            focused.then(|| Ring {
                color: theme.palette.sidebar_ring.scale_alpha(0.5),
                width: 2.0,
                radius: theme.radius_md().into(),
            })
        })
        .on_press(Message::Thread(thread.id.clone()))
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
    if instance_id != "codex" {
        return lucide::BOT.sized(13).color(cs.muted).into();
    }
    static CODEX: LazyLock<svg::Handle> = LazyLock::new(|| {
        svg::Handle::from_memory(
            include_bytes!("../../../../../../assets/providers/codex.svg").as_slice(),
        )
    });
    svg::Svg::new(CODEX.clone())
        .width(13)
        .height(13)
        .style(move |_, _| svg::Style {
            color: Some(cs.muted),
        })
        .into()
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
