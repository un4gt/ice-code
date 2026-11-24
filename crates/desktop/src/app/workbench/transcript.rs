use std::collections::HashMap;

use iced::{
    Element, Fill, Task, clipboard,
    widget::{Space, column, container, markdown, row, scrollable, stack, text},
};
use t3coder_core::orchestration::{Run, RunStatus, Thread};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::app::style::{self, Appearance, ButtonStyle, Colors, Icon};

const SCROLL: &str = "thread-transcript";

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Scrolled(f32),
    Latest,
    Copy(String),
    OpenLink(String),
}

pub(super) struct Transcript {
    follow: bool,
    replies: HashMap<String, (String, Vec<markdown::Item>)>,
}

impl Default for Transcript {
    fn default() -> Self {
        Self {
            follow: true,
            replies: HashMap::new(),
        }
    }
}

impl Transcript {
    pub(super) fn reset(&mut self) {
        self.follow = true;
        self.replies.clear();
    }

    pub(super) fn sync(&mut self, thread: Option<&Thread>) -> Task<Message> {
        if let Some(thread) = thread {
            for message in thread.runs.iter().flat_map(|run| &run.replies) {
                let (previous, items) = self.replies.entry(message.id.to_string()).or_default();
                if previous != &message.text {
                    *items = markdown::parse(&message.text).collect();
                    previous.clone_from(&message.text);
                }
            }
        }
        if self.follow {
            iced::widget::operation::snap_to(SCROLL, scrollable::RelativeOffset::END)
        } else {
            Task::none()
        }
    }

    pub(super) fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Scrolled(offset) => self.follow = offset >= 0.97 || !offset.is_finite(),
            Message::Latest => {
                self.follow = true;
                return iced::widget::operation::snap_to(SCROLL, scrollable::RelativeOffset::END);
            }
            Message::Copy(text) => return clipboard::write(text),
            Message::OpenLink(link)
                if link.starts_with("https://") || link.starts_with("http://") =>
            {
                let _ = open::that_detached(link);
            }
            Message::OpenLink(_) => {}
        }
        Task::none()
    }

    pub(super) fn view<'a>(
        &'a self,
        thread: Option<&'a Thread>,
        appearance: Appearance,
        timestamps: bool,
        width: f32,
    ) -> Element<'a, Message> {
        let cs = appearance.colors();
        let Some(thread) = thread.filter(|thread| !thread.runs.is_empty()) else {
            return container(
                column![
                    Icon::Compose.view(cs.accent, 27),
                    text("New thread").size(22),
                ]
                .spacing(8)
                .align_x(iced::Center),
            )
            .center(Fill)
            .into();
        };
        let mut turns = column![].spacing(28).width(Fill);
        for run in &thread.runs {
            let mut content = column![].spacing(13).width(Fill);
            let mut prompt = column![text(&run.prompt).size(15)].spacing(3);
            if timestamps {
                prompt = prompt.push(time_label(&run.requested_at, cs));
            }
            content = content.push(
                container(
                    style::surface(prompt.padding([10, 13]), cs.selected, None, 16.0)
                        .max_width(width * 0.84),
                )
                .align_right(Fill),
            );
            let meta = row![
                text(activity(run))
                    .size(12)
                    .color(if run.status.is_active() {
                        cs.accent
                    } else {
                        cs.muted
                    }),
                Space::new().width(Fill),
                style::icon_button(
                    Icon::Copy,
                    "Copy prompt",
                    cs,
                    ButtonStyle::Quiet,
                    Some(Message::Copy(run.prompt.clone()))
                ),
            ]
            .align_y(iced::Center);
            content = content.push(column![meta, style::divider(cs)].spacing(2));
            for reply in &run.replies {
                if let Some((_, items)) = self.replies.get(&reply.id.to_string()) {
                    let md = markdown::view(
                        items,
                        markdown::Settings::with_text_size(15, appearance.theme().palette()),
                    )
                    .map(|uri| Message::OpenLink(uri.to_string()));
                    content = content.push(md);
                } else {
                    content = content.push(text(&reply.text).size(15));
                }
                let reply_details = if timestamps {
                    row![time_label(&reply.created_at, cs)]
                } else {
                    row![]
                };
                content = content.push(
                    reply_details
                        .push(Space::new().width(Fill))
                        .push(style::icon_button(
                            Icon::Copy,
                            "Copy reply",
                            cs,
                            ButtonStyle::Quiet,
                            Some(Message::Copy(reply.text.clone())),
                        ))
                        .align_y(iced::Center),
                );
            }
            if let Some(error) = &run.error {
                content = content.push(text(error).size(14).color(cs.danger));
            }
            turns = turns.push(content);
        }
        let body = container(container(turns).width(width).padding([17, 0])).center_x(Fill);
        let timeline = scrollable(body)
            .id(SCROLL)
            .on_scroll(|view| Message::Scrolled(view.relative_offset().y))
            .height(Fill)
            .width(Fill);
        if self.follow {
            timeline.into()
        } else {
            let latest = style::control_with(
                row![
                    Icon::Down.view(cs.text, 13),
                    text("Jump to latest").size(12)
                ]
                .align_y(iced::Center)
                .spacing(5),
                cs,
                ButtonStyle::Selected,
            )
            .on_press(Message::Latest);
            stack![
                timeline,
                container(latest)
                    .center_x(Fill)
                    .align_bottom(Fill)
                    .padding(9)
            ]
            .into()
        }
    }
}

fn activity(run: &Run) -> String {
    match run.status {
        RunStatus::Starting => "Starting Codex…".into(),
        RunStatus::Running => "Codex is working…".into(),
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

fn time_label(at: &str, cs: Colors) -> iced::widget::Text<'_> {
    let stamp = at.get(..16).unwrap_or(at).replace('T', " ");
    text(format!("{stamp} UTC")).size(12).color(cs.muted)
}
