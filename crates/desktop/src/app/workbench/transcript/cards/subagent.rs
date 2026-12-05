//! Dedicated inline card for delegated subagent tasks in the conversation timeline.

use ice::{
    orchestration::{DelegatedTask, Run, RunStatus, Thread},
    provider::ProviderDriver,
};
use iced::{
    Center, Color, Element, Fill, Padding, border,
    widget::{Space, Stack, column, container, row, text},
};
use shadcn_iced::{font, icon::lucide, primitive::Pressable};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::Message;
use crate::app::{brand, style::Colors, workbench::sidebar};

pub(super) fn card<'a>(
    task: &'a DelegatedTask,
    child: &'a Thread,
    chat_size: f32,
    cs: Colors,
) -> Element<'a, Message> {
    let latest_run = child.local_runs().last();
    let (status_label, status_color, is_error) = status_meta(task, latest_run, cs);
    let preview = preview_line(latest_run, child);
    let elapsed = latest_run.and_then(run_elapsed);
    let driver = driver_for(&child.model.instance_id);

    let icon_badge = provider_badge(driver, status_color, cs);
    let title_size = chat_size;
    let meta_size = (chat_size * 0.88).clamp(11.0, 14.0);

    let mut info = column![
        text(sidebar::short(&child.title, 76))
            .size(title_size)
            .font(font::medium())
            .color(cs.text)
            .wrapping(text::Wrapping::None)
    ]
    .spacing(2)
    .width(Fill);

    if let Some((line, danger)) = preview {
        info = info.push(
            text(sidebar::short(&single_line(&line), 96))
                .size(meta_size)
                .color(if danger || is_error {
                    cs.danger
                } else {
                    cs.muted
                })
                .wrapping(text::Wrapping::None),
        );
    }

    let mut right = row![
        text(status_label)
            .size(meta_size)
            .color(if is_error { cs.danger } else { cs.muted })
            .wrapping(text::Wrapping::None),
    ]
    .spacing(8)
    .align_y(Center);

    if let Some(duration) = elapsed {
        right = right.push(
            text(duration)
                .size(meta_size)
                .color(cs.muted)
                .wrapping(text::Wrapping::None),
        );
    }
    right = right.push(lucide::CHEVRON_RIGHT.sized(meta_size + 1.0).color(cs.muted));

    let body = row![icon_badge, container(info).width(Fill).clip(true), right]
        .spacing(10)
        .align_y(Center)
        .width(Fill);

    let child_id = child.id.clone();
    Pressable::new(body)
        .focusable(true)
        .width(Fill)
        .padding([8.0, 11.0])
        .style(move |theme, status| {
            let tokens = shadcn_iced::theme::tokens(theme);
            let bg = match status {
                iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed => {
                    cs.muted.scale_alpha(0.11)
                }
                _ => cs.muted.scale_alpha(0.055),
            };
            iced::widget::button::Style {
                background: Some(bg.into()),
                border: border::rounded(8.0)
                    .width(1.0)
                    .color(tokens.palette.border.scale_alpha(0.55)),
                ..Default::default()
            }
        })
        .on_press(Message::OpenThread(child_id))
        .into()
}

fn provider_badge<'a>(
    driver: Option<ProviderDriver>,
    dot_color: Color,
    cs: Colors,
) -> Element<'a, Message> {
    let base = container(brand::provider_icon(driver, cs.text, 15))
        .width(28)
        .height(28)
        .center(28)
        .style(move |_| container::Style {
            background: Some(cs.muted.scale_alpha(0.12).into()),
            border: border::rounded(14.0),
            ..Default::default()
        });
    let dot = container(Space::new().width(8).height(8)).style(move |theme| {
        let tokens = shadcn_iced::theme::tokens(theme);
        container::Style {
            background: Some(dot_color.into()),
            border: border::rounded(4.0)
                .width(1.5)
                .color(tokens.palette.background),
            ..Default::default()
        }
    });
    Stack::new()
        .push(base)
        .push(
            container(dot)
                .width(28)
                .height(28)
                .align_right(28)
                .align_bottom(28)
                .padding(Padding::ZERO),
        )
        .into()
}

fn status_meta(task: &DelegatedTask, run: Option<&Run>, cs: Colors) -> (&'static str, Color, bool) {
    if task.cancelled {
        return ("Cancelled", cs.muted, false);
    }
    match run.map(|run| run.status) {
        Some(RunStatus::Starting | RunStatus::Running) => ("Running", cs.accent, false),
        Some(RunStatus::Completed) => ("Completed", cs.success, false),
        Some(RunStatus::Interrupted) => ("Stopped", cs.muted, false),
        Some(RunStatus::Failed) => ("Failed", cs.danger, true),
        None => ("Starting", cs.accent, false),
    }
}

fn preview_line(run: Option<&Run>, child: &Thread) -> Option<(String, bool)> {
    if let Some(run) = run {
        if let Some(error) = run
            .error
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some((error.to_owned(), true));
        }
        if let Some(reply) = run
            .replies
            .iter()
            .rev()
            .map(|r| r.text.trim())
            .find(|text| !text.is_empty())
        {
            return Some((reply.to_owned(), false));
        }
        if run.status.is_active()
            && let Some(active) = run.activities.last()
        {
            return Some((active.title.clone(), false));
        }
    }
    if !child.model.model.is_empty() {
        return Some((child.model.model.clone(), false));
    }
    None
}

fn run_elapsed(run: &Run) -> Option<String> {
    let start_str = run.started_at.as_deref().unwrap_or(&run.requested_at);
    let start = OffsetDateTime::parse(start_str, &Rfc3339).ok()?;
    let end = if let Some(completed) = run.completed_at.as_deref() {
        OffsetDateTime::parse(completed, &Rfc3339).ok()?
    } else if run.status.is_active() {
        OffsetDateTime::now_utc()
    } else {
        return None;
    };
    let seconds = (end - start).whole_seconds().max(1);
    Some(if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {}s", seconds / 60, seconds % 60)
    })
}

fn driver_for(instance_id: &str) -> Option<ProviderDriver> {
    let lower = instance_id.to_ascii_lowercase();
    if lower == "codex" || lower.starts_with("codex") {
        Some(ProviderDriver::Codex)
    } else if lower == "claude" || lower.starts_with("claude") {
        Some(ProviderDriver::Claude)
    } else if lower == "pi" || lower.starts_with("pi") {
        Some(ProviderDriver::Pi)
    } else if lower == "opencode" || lower.starts_with("opencode") {
        Some(ProviderDriver::OpenCode)
    } else if lower == "antigravity" || lower.starts_with("antigravity") {
        Some(ProviderDriver::Antigravity)
    } else {
        None
    }
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
