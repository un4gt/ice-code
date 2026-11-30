use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use iced::{
    Element, Fill, Padding, Task, clipboard,
    widget::{Container, Space, Stack, column, container, image, markdown, row, scrollable, text},
};
use shadcn_iced::{
    dialog,
    empty::empty,
    icon::lucide,
    primitive::{Layer, layer::Animation},
    scroll_area::scroll_area,
};
use t3coder_core::orchestration::{
    ActivityStatus, AssistantMessage, Attachment, Thread, TimelineEntry,
};
use t3coder_server::local::{
    Session,
    diff::{self, TurnFile},
};
use uuid::Uuid;

use super::{gallery, right_panel::patch};
use crate::app::style::{self, ButtonStyle, Colors};

mod cards;
pub(super) mod media;
pub(super) mod navigation;
mod prose;

pub(super) use media::file_link_path;

pub(super) const RAIL_WIDTH: f32 = navigation::WIDTH;

#[derive(Clone, Copy)]
pub(super) struct MessageColumn {
    pub(super) left: f32,
    pub(super) width: f32,
}

impl MessageColumn {
    pub(super) fn place<'a, M: 'a>(self, content: impl Into<Element<'a, M>>) -> Container<'a, M> {
        container(container(content).width(self.width))
            .padding(Padding::ZERO.left(self.left))
            .width(Fill)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::app) enum Disclosure {
    Work(Uuid, usize),
    Activity(Uuid, String),
    Folder(Uuid, String),
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Scrolled {
        thread: String,
        remaining: f32,
        position: f32,
    },
    Jump(String),
    ReadingAnchor {
        thread: String,
        position: f32,
        anchor: Option<(iced::widget::Id, f32)>,
    },
    Located {
        thread: String,
        message: String,
        position: Option<f32>,
    },
    Latest,
    Copy(String),
    CopyTurn(Uuid),
    Fork {
        thread_id: String,
        run_id: Uuid,
    },
    OpenLink(String),
    Toggle(Disclosure),
    WrapCode(prose::CodeKey),
    Inspect(gallery::Selection),
    InlineImage(usize),
    ImageLoaded {
        source: String,
        request: Uuid,
        result: Result<image::Handle, String>,
    },
    RevealAttachment(Attachment),
    InspectDiff(Uuid, Option<usize>),
    ClosePreview,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ForkButton {
    Hidden,
    Ready,
    Pending,
}

enum Preview {
    Diff(Uuid, Option<usize>),
}

#[derive(Default)]
struct Reply {
    source: String,
    document: markdown::Content,
}

struct Changes {
    source: String,
    files: Vec<TurnFile>,
}

pub(super) struct Transcript {
    thread: Option<String>,
    follow: bool,
    position: f32,
    anchor: Option<(iced::widget::Id, f32)>,
    pending_jump: Option<String>,
    prompts: HashMap<Uuid, markdown::Content>,
    replies: HashMap<Uuid, Reply>,
    pub(super) images: media::Images,
    changes: HashMap<Uuid, Changes>,
    expanded: HashSet<Disclosure>,
    wrap_overrides: HashSet<prose::CodeKey>,
    preview: Option<Preview>,
}

impl Default for Transcript {
    fn default() -> Self {
        Self {
            thread: None,
            follow: true,
            position: 0.0,
            anchor: None,
            pending_jump: None,
            prompts: HashMap::new(),
            replies: HashMap::new(),
            images: media::Images::default(),
            changes: HashMap::new(),
            expanded: HashSet::new(),
            wrap_overrides: HashSet::new(),
            preview: None,
        }
    }
}

impl Transcript {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn dismiss(&mut self) -> bool {
        self.preview.take().is_some()
    }

    pub(super) fn sync(
        &mut self,
        thread: Option<&Thread>,
        directory: Option<&Path>,
    ) -> Task<Message> {
        self.sync_conversation(thread, directory, true)
    }

    pub(super) fn sync_remote(&mut self, thread: Option<&Thread>) -> Task<Message> {
        self.sync_conversation(thread, None, false)
    }

    fn sync_conversation(
        &mut self,
        thread: Option<&Thread>,
        directory: Option<&Path>,
        load_images: bool,
    ) -> Task<Message> {
        if self.thread.as_deref() != thread.map(|thread| thread.id.as_str()) {
            self.reset();
            self.thread = thread.map(|thread| thread.id.clone());
        }
        let Some(thread) = thread else {
            return Task::none();
        };
        self.images.set_directory(directory);
        for run in &thread.runs {
            self.prompts
                .entry(run.id)
                .or_insert_with(|| markdown::Content::parse(&run.prompt));
            if let Some(source) = &run.diff {
                if self
                    .changes
                    .get(&run.id)
                    .is_none_or(|changes| &changes.source != source)
                {
                    self.changes.insert(
                        run.id,
                        Changes {
                            source: source.clone(),
                            files: diff::turn_files(source).unwrap_or_default(),
                        },
                    );
                }
            } else {
                self.changes.remove(&run.id);
            }
            for reply in &run.replies {
                let cached = self.replies.entry(reply.id).or_default();
                if cached.source == reply.text {
                    continue;
                }
                if let Some(delta) = reply.text.strip_prefix(&cached.source) {
                    cached.document.push_str(delta);
                } else {
                    cached.document = markdown::Content::parse(&reply.text);
                }
                cached.source.clone_from(&reply.text);
            }
        }
        let sources = self
            .prompts
            .values()
            .chain(self.replies.values().map(|reply| &reply.document));
        let images = Task::batch(
            sources
                .filter(|_| load_images)
                .flat_map(|document| document.images())
                .map(|source| self.images.load(source, false)),
        );
        let scroll = if self.follow {
            latest(&thread.id)
        } else {
            Task::none()
        };
        Task::batch([images, scroll])
    }

    pub(super) fn resume(&self) -> Task<Message> {
        self.thread.as_deref().map_or_else(Task::none, |thread| {
            if self.follow {
                latest(thread)
            } else if let Some((id, offset)) = &self.anchor {
                let thread = thread.to_owned();
                let fallback = self.position;
                let offset = *offset;
                crate::app::scrolling::locate(navigation::transcript_id(&thread), id.clone()).then(
                    move |top| {
                        navigation::scroll_to(
                            &thread,
                            top.map_or(fallback, |y| (y + offset).max(0.0)),
                        )
                    },
                )
            } else {
                navigation::scroll_to(thread, self.position)
            }
        })
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        thread: Option<&Thread>,
        session: Option<&Session>,
    ) -> Task<Message> {
        match message {
            Message::Scrolled {
                thread: id,
                remaining,
                position,
            } => {
                if self.thread.as_ref() == Some(&id) && self.pending_jump.is_none() {
                    self.follow = remaining <= 28.0;
                    self.position = position;
                    if !self.follow
                        && let Some(thread) = thread
                    {
                        let anchors =
                            thread
                                .runs
                                .iter()
                                .flat_map(|run| {
                                    std::iter::once(navigation::message_id(&id, &run.message_id))
                                        .chain(run.replies.iter().map(|r| {
                                            navigation::message_id(&id, &r.id.to_string())
                                        }))
                                        .chain(
                                            run.steering
                                                .iter()
                                                .map(|s| navigation::message_id(&id, &s.id)),
                                        )
                                })
                                .collect();
                        return crate::app::scrolling::reading_anchor(
                            navigation::transcript_id(&id),
                            anchors,
                            position,
                        )
                        .map(move |anchor| Message::ReadingAnchor {
                            thread: id.clone(),
                            position,
                            anchor,
                        });
                    }
                }
            }
            Message::ReadingAnchor {
                thread,
                position,
                anchor,
            } => {
                if self.thread.as_ref() == Some(&thread)
                    && self.position == position
                    && !self.follow
                {
                    self.anchor = anchor;
                }
            }
            Message::Jump(message) => {
                if let Some(thread) = &self.thread {
                    self.follow = false;
                    self.pending_jump = Some(message.clone());
                    return navigation::jump(thread, &message);
                }
            }
            Message::Located {
                thread,
                message,
                position,
            } if self.thread.as_ref() == Some(&thread)
                && self.pending_jump.as_ref() == Some(&message) =>
            {
                self.pending_jump = None;
                if let Some(position) = position {
                    self.position = position;
                    self.anchor = Some((navigation::message_id(&thread, &message), 0.0));
                    return navigation::scroll_to(&thread, position);
                }
            }
            Message::Located { .. } => {}
            Message::Latest => {
                self.pending_jump = None;
                self.follow = true;
                if let Some(thread) = &self.thread {
                    return latest(thread);
                }
            }
            Message::Copy(text) => return clipboard::write(text),
            Message::CopyTurn(id) => {
                if let Some(run) = thread.and_then(|thread| {
                    thread
                        .runs
                        .iter()
                        .find(|run| run.id == id && !run.status.is_active())
                }) {
                    let reply = run
                        .replies
                        .iter()
                        .map(|reply| reply.text.as_str())
                        .filter(|text| !text.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    if !reply.is_empty() {
                        return clipboard::write(reply);
                    }
                }
            }
            Message::OpenLink(_) | Message::Fork { .. } => {}
            Message::Toggle(key) => {
                if !self.expanded.remove(&key) {
                    self.expanded.insert(key);
                }
            }
            Message::WrapCode(key) => {
                if !self.wrap_overrides.remove(&key) {
                    self.wrap_overrides.insert(key);
                }
            }
            // The workbench opens image galleries over the whole window.
            Message::Inspect(_) | Message::InlineImage(_) => {}
            Message::ImageLoaded {
                source,
                request,
                result,
            } => {
                if self.images.finish(source, request, result)
                    && self.follow
                    && let Some(thread) = &self.thread
                {
                    return latest(thread);
                }
            }
            Message::RevealAttachment(file) => {
                if let Some(path) = session.and_then(|session| session.attachment_file(&file))
                    && let Some(folder) = path.parent()
                {
                    let _ = open::that_detached(folder);
                }
            }
            Message::InspectDiff(id, file) => self.preview = Some(Preview::Diff(id, file)),
            Message::ClosePreview => self.preview = None,
        }
        Task::none()
    }

    pub(super) fn rail<'a>(&self, thread: &'a Thread, cs: Colors) -> Element<'a, Message> {
        navigation::rail(thread, cs)
    }

    pub(super) fn view<'a>(
        &'a self,
        thread: Option<&'a Thread>,
        session: Option<&Session>,
        cs: Colors,
        preferences: crate::app::settings::Preferences,
        message_column: MessageColumn,
        fork: ForkButton,
    ) -> Element<'a, Message> {
        let Some(thread) = thread.filter(|thread| !thread.runs.is_empty()) else {
            return message_column
                .place(container(empty("New thread").icon(lucide::SQUARE_PEN)).center(Fill))
                .height(Fill)
                .into();
        };
        let width = message_column.width;
        let mut turns = column![]
            .spacing(preferences.typography.chat_size() * 2.4)
            .width(Fill);
        for run in &thread.runs {
            let formatted = self
                .prompts
                .get(&run.id)
                .map(markdown::Content::items)
                .filter(|items| !items.is_empty())
                .map(|items| {
                    prose::view(
                        items,
                        run.id,
                        cs,
                        preferences.typography,
                        &self.wrap_overrides,
                        &self.images,
                    )
                });
            let prompt = cards::prompt(
                &thread.id,
                cards::UserMessage {
                    id: &run.message_id,
                    text: &run.prompt,
                    time: &run.requested_at,
                    attachments: &run.attachments,
                },
                formatted,
                session,
                preferences,
                width,
                cs,
            );
            let mut content = column![prompt]
                .spacing(preferences.typography.chat_size() * 0.8)
                .width(Fill);
            let mut group = 0;
            let mut items = run.timeline().into_iter().peekable();
            while let Some(item) = items.next() {
                match item {
                    TimelineEntry::Prompt => {}
                    TimelineEntry::Reply(reply) => {
                        content =
                            content.push(self.reply(&thread.id, reply, cs, preferences.typography));
                    }
                    TimelineEntry::Steer(message) => {
                        content = content.push(cards::prompt(
                            &thread.id,
                            cards::UserMessage {
                                id: &message.id,
                                text: &message.text,
                                time: &message.created_at,
                                attachments: &message.attachments,
                            },
                            None,
                            session,
                            preferences,
                            width,
                            cs,
                        ));
                    }
                    TimelineEntry::Activity(first) => {
                        let mut actions = vec![first];
                        while let Some(TimelineEntry::Activity(action)) =
                            items.next_if(|i| matches!(i, TimelineEntry::Activity(_)))
                        {
                            actions.push(action);
                        }
                        content = content.push(cards::work(
                            run,
                            group,
                            actions,
                            &self.expanded,
                            preferences.typography.chat_size(),
                            cs,
                        ));
                        group += 1;
                    }
                }
            }
            if group == 0
                || (run.status.is_active()
                    && !run
                        .activities
                        .iter()
                        .any(|a| a.status == ActivityStatus::Running))
            {
                content = content.push(cards::work(
                    run,
                    group,
                    Vec::new(),
                    &self.expanded,
                    preferences.typography.chat_size(),
                    cs,
                ));
            }
            if let Some(changes) = self.changes.get(&run.id) {
                content = content.push(cards::changed_files(
                    run.id,
                    &changes.files,
                    &self.expanded,
                    preferences.typography.chat_size(),
                    cs,
                ));
            }
            if let Some(error) = &run.error {
                content = content.push(
                    style::surface(
                        text(error).size(13).color(cs.danger),
                        cs.danger.scale_alpha(0.10),
                        8.0,
                    )
                    .padding([8, 11])
                    .width(Fill),
                );
            }
            content = content.extend(cards::turn_footer(
                run,
                &thread.id,
                fork,
                preferences.time_format,
                cs,
            ));
            turns = turns.push(content);
        }
        let body = message_column.place(container(turns).width(Fill).padding([14, 4]));
        let timeline = scroll_area(body)
            .id(navigation::transcript_id(&thread.id))
            .on_scroll(|view| Message::Scrolled {
                thread: thread.id.clone(),
                remaining: view.content_bounds().height
                    - view.bounds().height
                    - view.absolute_offset().y,
                position: view.absolute_offset().y,
            })
            .height(Fill)
            .width(Fill);
        let mut base = Stack::new().push(timeline);
        if !self.follow {
            let latest = style::control_with(
                row![
                    lucide::ARROW_DOWN.sized(13).color(cs.text),
                    text("Jump to latest").size(style::TEXT_SIZE)
                ]
                .align_y(iced::Center)
                .spacing(5),
                ButtonStyle::Selected,
            )
            .on_press(Message::Latest);
            base = base.push(
                message_column.place(
                    container(container(latest).id("jump-to-latest"))
                        .center_x(Fill)
                        .align_bottom(Fill)
                        .padding(7),
                ),
            );
        }
        self.with_preview(base.into(), cs)
    }

    fn reply<'a>(
        &'a self,
        thread: &str,
        reply: &'a AssistantMessage,
        cs: Colors,
        typography: crate::app::settings::typography::Typography,
    ) -> Element<'a, Message> {
        let body = match self.replies.get(&reply.id) {
            Some(cached) if !cached.document.items().is_empty() => prose::view(
                cached.document.items(),
                reply.id,
                cs,
                typography,
                &self.wrap_overrides,
                &self.images,
            ),
            _ => text(&reply.text)
                .font(typography.chat_font.font())
                .size(typography.chat_size())
                .line_height(prose::LINE_HEIGHT)
                .into(),
        };
        container(body)
            .id(navigation::message_id(thread, &reply.id.to_string()))
            .width(Fill)
            .into()
    }

    fn with_preview<'a>(&'a self, base: Element<'a, Message>, cs: Colors) -> Element<'a, Message> {
        let content = match &self.preview {
            Some(Preview::Diff(id, file)) => self.changes.get(id).map(|changes| {
                let selection = file.and_then(|index| changes.files.get(index));
                let (title, contents) = selection
                    .map_or(("Turn diff", changes.source.as_str()), |file| {
                        (file.path.as_str(), file.patch.contents.as_str())
                    });
                let body = if contents.is_empty() {
                    text("No text patch for this file").color(cs.muted).into()
                } else {
                    patch::view(contents, cs)
                };
                preview_panel(
                    title,
                    container(body)
                        .max_height(560.0)
                        .height(Fill)
                        .width(Fill)
                        .into(),
                    1040.0,
                )
            }),
            None => None,
        };
        let open = content.is_some();
        Layer::new(base, content.unwrap_or_else(|| Space::new().into()), open)
            .animation(Animation::None)
            .padding(dialog::LAYER_PADDING)
            .backdrop_with(dialog::backdrop)
            .on_dismiss(Message::ClosePreview)
            .into()
    }
}

fn preview_panel<'a>(
    title: &str,
    content: Element<'a, Message>,
    width: f32,
) -> Element<'a, Message> {
    let header = row![
        dialog::title_text(title.to_owned()).width(Fill),
        dialog::close_button(Some(Message::ClosePreview)),
    ]
    .spacing(8)
    .align_y(iced::Center);
    dialog::surface(
        column![header, content].padding(14).spacing(8).width(Fill),
        width,
    )
}

fn latest(thread: &str) -> Task<Message> {
    iced::widget::operation::snap_to(
        navigation::transcript_id(thread),
        scrollable::RelativeOffset::END,
    )
}
