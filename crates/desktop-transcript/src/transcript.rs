use std::{
    collections::{HashMap, HashSet, VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    rc::Rc,
};

use ice::prompt_context::Citation;
use ice::provider::ProviderCatalogs;
use ice::{
    orchestration::{
        Activity, ActivityKind, ActivityStatus, AssistantMessage, Attachment, AttachmentKind,
        DelegatedTask, MessagePhase, Run, SteerReceipt, SteeredMessage, Thread, TimelineEntry,
        WaitStage, Workspace,
    },
    provider::inventory::Skill,
};
use ice_ui::Element;
use ice_workspace::{
    attachments::{Storage, ThreadStorage},
    diff::{self, PatchKind},
};
use iced::{
    Fill, Padding, Task, clipboard,
    widget::{Container, Space, Stack, column, container, image, row, scrollable, text},
};
use shadcn_iced::{
    dialog,
    icon::lucide,
    primitive::{Layer, layer::Animation},
    scroll_area::scroll_area,
};
use std::sync::Arc;
use uuid::Uuid;

use super::gallery;
use crate::{
    i18n, motion,
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel},
};
use ice_desktop_client::{PendingMessage, patch};

mod cards;
mod code;
mod hover_reveal;
mod link_menu;
mod math;
pub mod media;
mod mermaid;
pub mod navigation;
mod prose;
mod selection;
mod table;
mod visualization;
mod windowing;

pub const RAIL_WIDTH: f32 = navigation::WIDTH;

pub struct Conversation<'a> {
    pub workspace: &'a Workspace,
    pub providers: Option<&'a ProviderCatalogs>,
    pub thread: Option<&'a Thread>,
    pub pending: Option<&'a PendingMessage>,
    pub citation: Option<ice_desktop_client::CitationSource<'a>>,
    pub cached_skills: Vec<&'a Skill>,
    pub side_chat_embedded: bool,
}

#[derive(Clone, Copy)]
pub struct MessageColumn {
    pub left: f32,
    pub width: f32,
}

impl MessageColumn {
    pub fn place<'a, M: 'a>(self, content: impl Into<Element<'a, M>>) -> Container<'a, M> {
        container(container(content).width(self.width))
            .padding(Padding::ZERO.left(self.left))
            .width(Fill)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Disclosure {
    Prompt(String),
    ProviderFailure(Uuid),
    TurnWork(Uuid),
    Work(Uuid, usize),
    Activity(Uuid, String),
    Folder(Uuid, String),
}

#[derive(Clone, Debug)]
pub enum Message {
    RailWindow {
        thread: String,
        window: iced_virtual_list::Window,
    },
    TurnWindow {
        thread: String,
        window: iced_virtual_list::Window,
    },
    BlockWindow(windowing::BlockId, iced_virtual_list::Window),
    Scrolled {
        thread: String,
        remaining: f32,
        position: f32,
        content_height: f32,
        viewport_height: f32,
    },
    Jump(String),
    JumpQuote(Arc<Citation>),
    Selection(Option<Arc<Citation>>),
    UseSelection,
    Quote(Arc<Citation>),
    ReadingAnchor {
        thread: String,
        request: Uuid,
        anchor: Option<(iced::widget::Id, f32)>,
    },
    Located {
        thread: String,
        message: String,
        position: Option<f32>,
    },
    Latest,
    Copy(String),
    CopyTable(table::Key, table::Format, String),
    TableCopied(table::Key),
    ClearTableCopy(table::Key, Uuid),
    TableCopyFailed(String),
    CopyTurn(Uuid),
    RetryUnsent {
        thread_id: String,
        run_id: Uuid,
    },
    StopWaiting {
        thread_id: String,
        run_id: Uuid,
    },
    RestoreFollowUp {
        thread_id: String,
        run_id: Uuid,
        message_id: String,
    },
    Fork {
        thread_id: String,
        point: ice::client::ForkPoint,
    },
    OpenLink(String),
    OpenExternalLink(String),
    OpenThread(String),
    OpenFileInEditor(super::file_actions::Link),
    OpenInBrowser {
        path: PathBuf,
        remote_thread: Option<String>,
    },
    RevealFile(std::path::PathBuf),
    Toggle(Disclosure),
    WrapCode(prose::CodeKey),
    HighlightCode(code::Key, String),
    CodeHidden,
    CodeHighlighted {
        request: Uuid,
        spans: Option<code::Spans>,
    },
    ToggleDiagram(prose::CodeKey),
    LoadDiagram(mermaid::Key, String),
    DiagramLoaded {
        request: Uuid,
        image: Option<image::Handle>,
    },
    LoadFormula(math::Key),
    FormulaHidden,
    FormulaLoaded {
        request: Uuid,
        image: Option<math::Rendered>,
    },
    Inspect(gallery::Selection),
    InlineImage(usize),
    Html(crate::html_render::dialog::Event),
    LoadChart(Uuid, String),
    ChartLoaded {
        reply: Uuid,
        path: String,
        request: Uuid,
        result: Result<std::sync::Arc<visualization::Document>, String>,
    },
    SelectChart(Uuid, usize, usize),
    OpenVisualization(std::sync::Arc<visualization::Document>),
    ImageLoaded {
        source: String,
        request: Uuid,
        result: Result<media::Preview, String>,
    },
    AttachmentLoaded {
        id: Uuid,
        request: Uuid,
        result: Option<ResolvedAttachment>,
    },
    RevealAttachment(Attachment),
    InspectDiff(Uuid, Option<usize>),
    ClosePreview,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ForkButton {
    Hidden,
    Ready,
    ReadyWithEdit,
    Pending,
}

const ATTACHMENT_BYTE_BUDGET: usize = 32 * 1024 * 1024;
const MAX_ATTACHMENT_ENTRIES: usize = 64;
const INITIAL_VISIBLE_TURNS: usize = 3;

#[derive(Clone, Debug)]
pub struct ResolvedAttachment {
    pub original: PathBuf,
    pub thumbnail: image::Handle,
}

pub enum AttachmentPreview {
    Loading(Uuid),
    Ready(ResolvedAttachment),
    Unavailable,
}

#[derive(Default)]
struct AttachmentCache {
    entries: HashMap<Uuid, AttachmentPreview>,
    order: VecDeque<Uuid>,
    cached_bytes: usize,
}

impl AttachmentCache {
    fn load(&mut self, attachment: &Attachment, session: Storage<'_>) -> Task<Message> {
        if attachment.kind != AttachmentKind::Image {
            return Task::none();
        }
        match self.entries.get(&attachment.id) {
            Some(AttachmentPreview::Ready(_)) => {
                self.touch(attachment.id);
                return Task::none();
            }
            Some(AttachmentPreview::Loading(_) | AttachmentPreview::Unavailable) => {
                return Task::none();
            }
            None => {}
        }
        let preview = session.attachment_preview(attachment);
        let original = session.attachment_file(attachment);
        if preview.is_none() && original.is_none() {
            self.entries
                .insert(attachment.id, AttachmentPreview::Unavailable);
            self.touch(attachment.id);
            self.evict_over_budget(attachment.id);
            return Task::none();
        }
        let id = attachment.id;
        let request = Uuid::new_v4();
        self.entries.insert(id, AttachmentPreview::Loading(request));
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let preview = preview.filter(|path| path.is_file());
                    let original = original.filter(|path| path.is_file());
                    let gallery = original.or_else(|| preview.clone())?;
                    let source = preview.unwrap_or_else(|| gallery.clone());
                    let thumbnail = media::decode_thumbnail(&source, 480, 288, false).ok()?;
                    Some(ResolvedAttachment {
                        original: gallery,
                        thumbnail,
                    })
                })
                .await
                .ok()
                .flatten()
            },
            move |result| Message::AttachmentLoaded {
                id,
                request,
                result,
            },
        )
    }

    fn finish(&mut self, id: Uuid, request: Uuid, result: Option<ResolvedAttachment>) -> bool {
        if !matches!(self.entries.get(&id), Some(AttachmentPreview::Loading(expected)) if *expected == request)
        {
            return false;
        }
        let state = match result {
            Some(resolved) => {
                self.cached_bytes = self
                    .cached_bytes
                    .saturating_add(media::rgba_bytes(&resolved.thumbnail));
                AttachmentPreview::Ready(resolved)
            }
            None => AttachmentPreview::Unavailable,
        };
        self.entries.insert(id, state);
        self.touch(id);
        self.evict_over_budget(id);
        true
    }

    fn touch(&mut self, id: Uuid) {
        if let Some(pos) = self.order.iter().position(|item| *item == id) {
            self.order.remove(pos);
        }
        self.order.push_back(id);
    }

    fn evict_over_budget(&mut self, pinned: Uuid) {
        while (self.cached_bytes > ATTACHMENT_BYTE_BUDGET
            || self.entries.len() > MAX_ATTACHMENT_ENTRIES)
            && self.order.len() > 1
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if oldest == pinned {
                self.order.push_back(oldest);
                break;
            }
            if let Some(AttachmentPreview::Ready(resolved)) = self.entries.remove(&oldest) {
                self.cached_bytes = self
                    .cached_bytes
                    .saturating_sub(media::rgba_bytes(&resolved.thumbnail));
            }
        }
    }
}

enum Preview {
    Diff {
        run_id: Uuid,
        title: String,
        contents: Option<String>,
    },
}

use visualization::{Block, Reply};

pub struct ChangedFileSummary {
    pub path: String,
    pub added: usize,
    pub removed: usize,
}

struct Changes {
    fingerprint: (usize, u64),
    files: Vec<ChangedFileSummary>,
}

fn diff_fingerprint(source: &str) -> (usize, u64) {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    (source.len(), hasher.finish())
}

/// The currently displayed conversation. Byte counts use the individual cache budgets.
pub struct CacheStats {
    pub turns: usize,
    pub window_turns: usize,
    pub prompts: usize,
    pub replies: usize,
    pub chart_entries: usize,
    pub chart_source_bytes: usize,
    pub image_bytes: usize,
    pub attachment_bytes: usize,
}

pub struct Transcript {
    selection: Option<Arc<Citation>>,
    highlight: Option<Arc<Citation>>,
    thread: Option<String>,
    follow: bool,
    position: f32,
    content_height: f32,
    viewport_height: f32,
    anchor: Option<(iced::widget::Id, f32)>,
    anchor_request: Option<Uuid>,
    pending_jump: Option<String>,
    rows: windowing::Turns,
    prompts: HashMap<String, (Uuid, math::Document)>,
    steering_keys: HashMap<String, Uuid>,
    replies: HashMap<Uuid, Reply>,
    charts: visualization::Charts,
    pub images: media::Images,
    attachments: AttachmentCache,
    changes: HashMap<Uuid, Changes>,
    expanded: HashSet<Disclosure>,
    disclosure_springs: motion::SpringMap<Disclosure>,
    jump_latest: motion::Presence,
    wrap_overrides: HashSet<prose::CodeKey>,
    copied_table: Option<(table::Key, Uuid)>,
    preview: Option<Preview>,
    closing_preview: Option<Preview>,
    preview_presence: motion::Presence,
}

impl Default for Transcript {
    fn default() -> Self {
        Self {
            selection: None,
            highlight: None,
            thread: None,
            follow: true,
            position: 0.0,
            content_height: 0.0,
            viewport_height: 0.0,
            anchor: None,
            anchor_request: None,
            pending_jump: None,
            rows: Default::default(),
            prompts: HashMap::new(),
            steering_keys: HashMap::new(),
            replies: HashMap::new(),
            charts: Default::default(),
            images: media::Images::default(),
            attachments: AttachmentCache::default(),
            changes: HashMap::new(),
            expanded: HashSet::new(),
            disclosure_springs: motion::SpringMap::new(motion::SpringParams::SNAPPY),
            jump_latest: motion::Presence::closed(motion::SpringParams::MICRO),
            wrap_overrides: HashSet::new(),
            copied_table: None,
            preview: None,
            closing_preview: None,
            preview_presence: motion::Presence::closed(motion::SpringParams::SNAPPY),
        }
    }
}

impl Transcript {
    pub fn cache_stats(&self) -> CacheStats {
        let (chart_entries, chart_source_bytes) = self.charts.cache.stats();
        CacheStats {
            turns: self.rows.indices.len(),
            window_turns: self.rows.window.visible().len(),
            prompts: self.prompts.len(),
            replies: self.replies.len(),
            chart_entries,
            chart_source_bytes,
            image_bytes: self.images.cached_bytes(),
            attachment_bytes: self.attachments.cached_bytes,
        }
    }

    pub fn is_animating(&self) -> bool {
        self.disclosure_springs.is_animating()
            || self.jump_latest.is_animating()
            || self.preview_presence.is_animating()
    }

    pub fn advance_motion(&mut self, dt: f32) {
        self.disclosure_springs.advance(dt, true);
        self.jump_latest.step(dt);
        self.preview_presence.step(dt);
        if self.preview_presence.is_dismissed() {
            self.closing_preview = None;
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn dismiss(&mut self) -> bool {
        let Some(previous) = self.preview.take() else {
            return false;
        };
        if motion::is_enabled() {
            self.closing_preview = Some(previous);
            self.preview_presence.hide();
        } else {
            self.closing_preview = None;
            self.preview_presence.snap(false);
        }
        true
    }

    fn set_follow(&mut self, follow: bool) {
        self.follow = follow;
        if follow {
            self.anchor = None;
            self.anchor_request = None;
        }
        self.jump_latest.set_open(!follow);
    }

    pub fn sync(
        &mut self,
        thread: Option<&Thread>,
        directory: Option<&Path>,
        session: Option<ThreadStorage<'_>>,
    ) -> Task<Message> {
        self.sync_conversation(thread, directory, session, None)
    }

    pub fn sync_remote(
        &mut self,
        thread: Option<&Thread>,
        remote: Option<&ice_desktop_client::remote::Remote>,
    ) -> Task<Message> {
        self.sync_conversation(thread, None, None, remote)
    }

    fn sync_conversation(
        &mut self,
        thread: Option<&Thread>,
        directory: Option<&Path>,
        session: Option<ThreadStorage<'_>>,
        remote: Option<&ice_desktop_client::remote::Remote>,
    ) -> Task<Message> {
        if self.thread.as_deref() != thread.map(|thread| thread.id.as_str()) {
            self.reset();
            self.thread = thread.map(|thread| thread.id.clone());
        }
        let Some(thread) = thread else {
            return Task::none();
        };
        let (session, image_directories) = match session {
            Some(storage) => (Some(storage.attachments), storage.image_directories),
            None => (None, Vec::new()),
        };
        let userdata = session.map(|storage| storage.userdata);
        if self
            .images
            .set_directories(directory, userdata, image_directories)
        {
            self.charts = Default::default();
        }
        self.images.set_remote(remote, &thread.id);
        let published = userdata
            .map(|root| ice_workspace::visualization::published_directory(root, &thread.id));
        self.charts
            .configure(directory, published, remote, &thread.id);
        self.rows.sync(&thread.runs);
        let media = self.sync_mounted(thread, session);
        let scroll = if self.follow {
            latest(&thread.id)
        } else {
            Task::none()
        };
        Task::batch([media, scroll])
    }

    fn sync_mounted(&mut self, thread: &Thread, session: Option<Storage<'_>>) -> Task<Message> {
        let mut documents = HashSet::new();
        let mut media = Vec::new();
        for run in self.rows.mounted(&thread.runs) {
            documents.insert(run.id);
            if !run.is_system_delivery() {
                self.prompts
                    .entry(run.message_id.clone())
                    .or_insert_with(|| (run.id, math::Document::prompt(&run.prompt)));
            }
            for steer in &run.steering {
                // Keep the identity used by wrap and diagram toggles even when
                // the heavier parsed prompt leaves the viewport.
                let key = *self
                    .steering_keys
                    .entry(steer.id.clone())
                    .or_insert_with(Uuid::new_v4);
                documents.insert(key);
                self.prompts
                    .entry(steer.id.clone())
                    .or_insert_with(|| (key, math::Document::prompt(&steer.text)));
            }
            // Providers can replace the patch several times before the turn settles.
            if let Some(source) = run.diff.as_ref().filter(|_| !run.status.is_active()) {
                let fingerprint = diff_fingerprint(source);
                if self
                    .changes
                    .get(&run.id)
                    .is_none_or(|changes| changes.fingerprint != fingerprint)
                {
                    let files = diff::turn_files(source)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|file| {
                            let (added, removed) = match file.patch.kind {
                                PatchKind::Text { added, removed } => (added, removed),
                                _ => (0, 0),
                            };
                            ChangedFileSummary {
                                path: file.path,
                                added,
                                removed,
                            }
                        })
                        .collect();
                    self.changes.insert(run.id, Changes { fingerprint, files });
                }
            } else {
                self.changes.remove(&run.id);
            }
            let streaming = run.status.is_active();
            for reply in &run.replies {
                documents.insert(reply.id);
                let cached = self.replies.entry(reply.id).or_default();
                cached.sync(&reply.text, streaming);
                self.charts.restore_selection(reply.id, cached);
            }
            media.push(self.load_media(run, session));
        }
        self.prompts.retain(|_, (key, _)| documents.contains(key));
        self.changes.retain(|key, _| documents.contains(key));
        self.charts.cache.sync(&documents, &self.replies);
        self.images.windows.retain(|key, _| match key {
            windowing::BlockId::Table(id, _) | windowing::BlockId::Code(id, _) => {
                documents.contains(id)
            }
        });
        self.replies.retain(|id, reply| {
            if documents.contains(id) {
                return true;
            }
            self.charts.save_selection(*id, reply);
            false
        });
        Task::batch(media)
    }

    fn load_media(&mut self, run: &Run, session: Option<Storage<'_>>) -> Task<Message> {
        let prompts = std::iter::once(&run.message_id)
            .chain(run.steering.iter().map(|message| &message.id))
            .filter_map(|id| self.prompts.get(id))
            .map(|(_, document)| &document.content);
        let replies = run
            .replies
            .iter()
            .filter_map(|reply| self.replies.get(&reply.id))
            .flat_map(Reply::documents);
        let images = prompts
            .chain(replies)
            .flat_map(|document| document.images())
            .map(|source| self.images.load(source, false));
        let Some(session) = session else {
            return Task::batch(images);
        };
        let attachments = run
            .attachments
            .iter()
            .map(|file| self.attachments.load(file, session));
        Task::batch(images.chain(attachments))
    }

    fn reading_anchor(&self) -> Option<&(iced::widget::Id, f32)> {
        // Keep the previous marker highlighted while measuring a new position,
        // but never use it to scroll the reader back to the old position.
        self.anchor
            .as_ref()
            .filter(|_| self.anchor_request.is_none())
    }

    pub fn resume(&self) -> Task<Message> {
        self.thread.as_deref().map_or_else(Task::none, |thread| {
            if self.follow {
                latest(thread)
            } else if let Some((id, offset)) = self.reading_anchor() {
                let thread = thread.to_owned();
                let fallback = self.position;
                let offset = *offset;
                crate::scrolling::locate(navigation::transcript_id(&thread), id.clone()).then(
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

    pub fn follow_latest(&mut self, thread: &str) -> Task<Message> {
        self.pending_jump = None;
        self.set_follow(true);
        latest(thread)
    }

    pub fn update(
        &mut self,
        message: Message,
        thread: Option<&Thread>,
        session: Option<Storage<'_>>,
    ) -> Task<Message> {
        match message {
            Message::RailWindow { thread, window } => {
                if self.thread.as_ref() == Some(&thread) {
                    self.rows.rail.update(window);
                }
            }
            Message::BlockWindow(key, window) => {
                self.images.windows.insert(key, window);
            }
            Message::TurnWindow { thread: id, window } => {
                if self.thread.as_ref() != Some(&id) {
                    return Task::none();
                }
                let previous = self.rows.window.visible();
                let visible = window.visible();
                let changed = self.rows.window.geometry_changed(&window);
                self.rows.window = window;
                let mut tasks = Vec::new();
                if previous != visible
                    && let Some(thread) = thread
                {
                    tasks.push(self.sync_mounted(thread, session));
                }
                if changed
                    && self.pending_jump.is_none()
                    && (self.follow || self.reading_anchor().is_some())
                {
                    tasks.push(self.resume());
                }
                return Task::batch(tasks);
            }
            Message::Scrolled {
                thread: id,
                remaining,
                position,
                content_height,
                viewport_height,
            } => {
                if self.thread.as_ref() == Some(&id) && self.pending_jump.is_none() {
                    let initial_layout = self.content_height == 0.0 && position <= 0.5;
                    let layout_grew = (self.content_height > 0.0
                        && content_height > self.content_height + 0.5)
                        || (self.viewport_height > 0.0
                            && viewport_height < self.viewport_height - 0.5);
                    let scrolled_up = position < self.position - 1.0;
                    self.content_height = content_height;
                    self.viewport_height = viewport_height;
                    if self.follow
                        && remaining > 28.0
                        && (initial_layout || layout_grew)
                        && !scrolled_up
                    {
                        return latest(&id);
                    }
                    self.set_follow(remaining <= 28.0);
                    // Iced also emits Scrolled when only the content height changes.
                    // Sampling that layout would replace a jump anchor before reflow settles.
                    let moved = position != self.position;
                    self.position = position;
                    if moved {
                        self.anchor_request = None;
                    }
                    if !self.follow
                        && (moved || (self.anchor.is_none() && self.anchor_request.is_none()))
                        && let Some(thread) = thread
                    {
                        let request = Uuid::new_v4();
                        self.anchor_request = Some(request);
                        let anchors =
                            self.rows
                                .window
                                .visible()
                                .filter_map(|i| {
                                    self.rows.indices.get(i).and_then(|j| thread.runs.get(*j))
                                })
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
                        return crate::scrolling::reading_anchor(
                            navigation::transcript_id(&id),
                            anchors,
                            position,
                        )
                        .map(move |anchor| Message::ReadingAnchor {
                            thread: id.clone(),
                            request,
                            anchor,
                        });
                    }
                }
            }
            Message::ReadingAnchor {
                thread,
                request,
                anchor,
            } => {
                if self.thread.as_ref() == Some(&thread)
                    && self.anchor_request == Some(request)
                    && !self.follow
                {
                    self.anchor_request = None;
                    self.anchor = anchor;
                }
            }
            Message::Selection(value) => {
                self.selection = value;
                self.highlight = None;
            }
            Message::UseSelection => {
                if let Some(citation) = self.selection.take() {
                    return Task::done(Message::Quote(citation));
                }
            }
            Message::Quote(_) => {}
            Message::JumpQuote(citation) => {
                if self.thread.as_deref() == Some(&citation.thread) {
                    let task =
                        self.update(Message::Jump(citation.message.clone()), thread, session);
                    self.highlight = Some(citation);
                    return task;
                }
            }
            Message::Jump(message) => {
                self.highlight = None;
                self.selection = None;
                if let Some(thread_id) = self.thread.clone() {
                    let mut media = Task::none();
                    if let Some(thread) = thread
                        && let Some(run) = thread.runs.iter().find(|run| {
                            run.message_id == message
                                || run
                                    .replies
                                    .iter()
                                    .any(|reply| reply.id.to_string() == message)
                                || run.steering.iter().any(|steer| steer.id == message)
                        })
                    {
                        self.rows.pin(&thread.runs, run.id);
                        media = self.sync_mounted(thread, session);
                        if run.message_id != message {
                            self.expanded.insert(Disclosure::TurnWork(run.id));
                        }
                    }
                    if self.prompts.contains_key(&message) {
                        self.expanded.insert(Disclosure::Prompt(message.clone()));
                    }
                    let task = navigation::jump(&thread_id, &message);
                    self.set_follow(false);
                    self.anchor_request = None;
                    self.pending_jump = Some(message);
                    return Task::batch([media, task]);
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
                self.rows.jump = None;
                if let Some(position) = position {
                    self.position = position;
                    self.anchor = Some((navigation::message_id(&thread, &message), 0.0));
                    return navigation::scroll_to(&thread, position);
                }
            }
            Message::Located { .. } => {}
            Message::Latest => {
                self.pending_jump = None;
                self.set_follow(true);
                if let Some(thread) = &self.thread {
                    return latest(thread);
                }
            }
            Message::Copy(text) => return clipboard::write(text),
            Message::CopyTable(key, format, source) => return table::copy(key, format, source),
            Message::TableCopied(key) => {
                let request = Uuid::new_v4();
                self.copied_table = Some((key, request));
                return Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_millis(1200)).await },
                    move |()| Message::ClearTableCopy(key, request),
                );
            }
            Message::ClearTableCopy(key, request) => {
                if self.copied_table == Some((key, request)) {
                    self.copied_table = None;
                }
            }
            Message::TableCopyFailed(_) => {}
            Message::CopyTurn(id) => {
                if let Some(run) = thread.and_then(|thread| {
                    thread
                        .runs
                        .iter()
                        .find(|run| run.id == id && !run.status.is_active())
                }) {
                    let reply = turn_reply_text(run);
                    if !reply.is_empty() {
                        return clipboard::write(reply);
                    }
                }
            }
            Message::OpenFileInEditor(_)
            | Message::OpenInBrowser { .. }
            | Message::OpenVisualization(_)
            | Message::RevealFile(_)
            | Message::OpenLink(_)
            | Message::OpenExternalLink(_)
            | Message::OpenThread(_)
            | Message::RetryUnsent { .. }
            | Message::StopWaiting { .. }
            | Message::RestoreFollowUp { .. }
            | Message::Fork { .. } => {}
            Message::Toggle(key @ Disclosure::Prompt(_)) => {
                if !self.expanded.remove(&key) {
                    self.expanded.insert(key);
                }
            }
            Message::Toggle(key) => {
                if self.expanded.remove(&key) {
                    self.disclosure_springs.animate_to(key, 1.0, 0.0);
                } else {
                    self.expanded.insert(key.clone());
                    self.disclosure_springs.animate_to(key, 0.0, 1.0);
                }
            }
            Message::WrapCode(key) => {
                if !self.wrap_overrides.remove(&key) {
                    self.wrap_overrides.insert(key);
                }
            }
            Message::HighlightCode(key, source) => {
                return self
                    .images
                    .highlights
                    .load(key, source, self.images.userdata.as_deref());
            }
            // Sensor needs an on_hide event to re-arm on the next scroll into view.
            Message::CodeHidden | Message::FormulaHidden => {}
            Message::LoadFormula(key) => return self.images.formulas.load(key),
            Message::FormulaLoaded { request, image } => {
                if self.images.finish_formula(request, image)
                    && self.follow
                    && let Some(thread) = &self.thread
                {
                    return latest(thread);
                }
            }
            Message::CodeHighlighted { request, spans } => {
                self.images.highlights.finish(request, spans);
            }
            Message::ToggleDiagram(key) => self.images.diagrams.toggle(key),
            Message::LoadDiagram(key, source) => return self.images.diagrams.load(key, source),
            Message::DiagramLoaded { request, image } => {
                if self.images.finish_diagram(request, image)
                    && self.follow
                    && let Some(thread) = &self.thread
                {
                    return latest(thread);
                }
            }
            // The workbench opens image galleries over the whole window.
            Message::Inspect(_) | Message::InlineImage(_) => {}
            Message::Html(_) => {}
            Message::LoadChart(reply, path) => {
                if !self
                    .replies
                    .get(&reply)
                    .is_some_and(|r| r.paths().any(|p| p == path))
                {
                    return Task::none();
                }
                return self.charts.load(reply, &path).unwrap_or_else(Task::none);
            }
            Message::ChartLoaded {
                reply,
                path,
                request,
                result,
            } => {
                if self.charts.cache.finish(reply, &path, request, result)
                    && self.follow
                    && let Some(thread) = &self.thread
                {
                    return latest(thread);
                }
            }
            Message::SelectChart(reply, block, index) => {
                if let Some(Block::Chart { selected, .. }) = self
                    .replies
                    .get_mut(&reply)
                    .and_then(|reply| reply.blocks.get_mut(block))
                {
                    *selected = index;
                }
            }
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
            Message::AttachmentLoaded {
                id,
                request,
                result,
            } => {
                if self.attachments.finish(id, request, result)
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
            Message::InspectDiff(id, file) => {
                if !self.changes.contains_key(&id) {
                    return Task::none();
                }
                let opening = self.preview.is_none();
                let (title, contents) = if let Some(index) = file
                    && let Some(source) = thread
                        .and_then(|t| t.runs.iter().find(|r| r.id == id))
                        .and_then(|r| r.diff.as_deref())
                    && let Some(selected) = diff::turn_files(source).ok().and_then(|mut files| {
                        (index < files.len()).then(|| files.swap_remove(index))
                    }) {
                    (selected.path, Some(selected.patch.contents))
                } else {
                    (i18n::transcript().turn_diff.to_owned(), None)
                };
                self.preview = Some(Preview::Diff {
                    run_id: id,
                    title,
                    contents,
                });
                self.closing_preview = None;
                if opening {
                    self.preview_presence.restart_open();
                } else {
                    self.preview_presence.show();
                }
            }
            Message::ClosePreview => {
                let _ = self.dismiss();
            }
        }
        Task::none()
    }

    /// The accessible document follows the same rows as the rendered transcript,
    /// including any pinned jump target and an active turn outside the viewport.
    pub fn mounted_runs<'a>(&self, thread: &'a Thread) -> Vec<&'a Run> {
        if self.thread.as_ref() == Some(&thread.id) && self.rows.matches(&thread.runs) {
            self.rows.mounted(&thread.runs)
        } else {
            thread
                .runs
                .iter()
                .filter(|run| run.chat_message_id().is_some())
                .collect()
        }
    }

    pub fn rail<'a>(&'a self, thread: &'a Thread, cs: Colors) -> Element<'a, Message> {
        let active = self.active_run_message_id(thread);
        let synced = self.thread.as_ref() == Some(&thread.id) && self.rows.matches(&thread.runs);
        navigation::rail(thread, synced.then_some(&self.rows), active, cs)
    }

    fn active_run_message_id<'a>(&self, thread: &'a Thread) -> Option<&'a str> {
        if self.follow {
            return thread.runs.iter().rev().find_map(Run::chat_message_id);
        }
        let (anchor_id, _) = self.anchor.as_ref()?;
        thread
            .runs
            .iter()
            .find(|run| {
                navigation::message_id(&thread.id, &run.message_id) == *anchor_id
                    || run.replies.iter().any(|reply| {
                        navigation::message_id(&thread.id, &reply.id.to_string()) == *anchor_id
                    })
                    || run
                        .steering
                        .iter()
                        .any(|steer| navigation::message_id(&thread.id, &steer.id) == *anchor_id)
            })
            .and_then(Run::chat_message_id)
    }

    pub fn view<'a>(
        &'a self,
        conversation: Conversation<'a>,
        session: Option<Storage<'_>>,
        cs: Colors,
        preferences: ice_desktop_client::preferences::Preferences,
        message_column: MessageColumn,
        fork: ForkButton,
    ) -> Element<'a, Message> {
        let tt = i18n::transcript();
        let Conversation {
            workspace,
            providers,
            thread,
            pending,
            citation,
            cached_skills,
            side_chat_embedded,
        } = conversation;
        let is_side_chat = thread.is_some_and(Thread::is_side_chat);
        let runs = thread.map_or(&[][..], |thread| thread.runs.as_slice());
        let pending =
            pending.filter(|pending| !runs.iter().rev().any(|run| run.message_id == pending.id));
        let thread_id = thread
            .filter(|_| !runs.is_empty() || is_side_chat)
            .map(|thread| thread.id.as_str())
            .or_else(|| pending.map(|message| message.thread.as_str()));
        let Some(thread_id) = thread_id else {
            let badge = style::bordered_surface(
                lucide::SQUARE_PEN.sized(18).color(cs.muted),
                cs.surface_subtle,
                cs.border_subtle,
                Radius::PILL,
            )
            .center(46);
            let empty_state = column![
                badge,
                text(tt.new_thread)
                    .size(style::text_base())
                    .font(style::ui_font_semibold())
                    .color(cs.text),
            ]
            .spacing(10)
            .align_x(iced::Center);
            return message_column
                .place(container(empty_state).center(Fill))
                .height(Fill)
                .into();
        };
        let width = message_column.width;
        let mut turns = column![]
            .spacing(preferences.typography.chat_size() * 2.4)
            .width(Fill);
        if let Some(side) = thread.and_then(|thread| thread.side_chat.as_ref()) {
            turns = turns.push(side_chat_context_divider(
                workspace,
                &side.parent_id,
                side_chat_embedded,
                cs,
            ));
        }
        let selection = selection::Document::default();
        let cards = cards::Cards {
            selection: &selection,
            expanded: &self.expanded,
            disclosures: &self.disclosure_springs,
            attachments: &self.attachments.entries,
            preferences,
            width,
            colors: cs,
        };
        let environment_id = session.map(|session| session.environment_id);
        let preferred_instance = thread.map(|thread| thread.model.instance_id.as_str());
        let prompt_skills = Rc::new(build_prompt_skills(
            providers,
            &cached_skills,
            preferred_instance,
        ));
        let copied = self.copied_table.map(|(key, _)| key);
        let formatted = |id: &str, source: &'a str| {
            let (key, document) = self.prompts.get(id)?;
            let items = document.content.items();
            (!items.is_empty()).then(|| {
                prose::view(
                    items,
                    *key,
                    prose::Context {
                        colors: cs,
                        typography: preferences.typography,
                        wrap_overrides: &self.wrap_overrides,
                        images: &self.images,
                        selection: &selection,
                        workspace,
                        environment_id,
                        prompt_skills: Some(prompt_skills.clone()),
                        formulas: &document.formulas,
                        streaming_source: None,
                        tables: table::Controls::new(source, copied),
                    },
                )
            })
        };
        let standalone;
        let synced = self.thread.as_deref() == Some(thread_id) && self.rows.matches(runs);
        let rows = if synced {
            &self.rows
        } else {
            standalone = windowing::Turns::from_runs(runs);
            &standalone
        };
        let plan = rows.plan(width, preferences.typography, synced);
        let mut children = Vec::new();
        for i in plan.indices() {
            let run = &runs[rows.indices[i]];
            let previous = i
                .checked_sub(1)
                .map(|previous| &runs[rows.indices[previous]]);
            let gap = preferences.typography.chat_size() * 0.8;
            let mut content = column![].spacing(gap).width(Fill);
            if let Some(previous) = previous
                && let Some(divider) = cards.model_change(previous, run, providers)
            {
                content = content.push(divider);
            }
            if !run.is_system_delivery() {
                content = content.push(
                    cards.prompt(
                        thread_id,
                        cards::UserMessage {
                            id: &run.message_id,
                            text: &run.prompt,
                            time: &run.requested_at,
                            attachments: &run.attachments,
                            edit_run: (fork == ForkButton::ReadyWithEdit
                                && run.has_editable_prompt())
                            .then_some(run.id),
                            show_steer_marker: false,
                            receipt: None,
                            restore_run: None,
                        },
                        formatted(&run.message_id, &run.prompt),
                        session,
                    ),
                );
            }

            let entries = build_run_items(run, workspace);
            // A trailing steer leaves the assistant segment empty until a new reply arrives.
            let assistant_start = entries
                .iter()
                .rposition(|entry| matches!(entry, RunItemView::Steer(_, _)))
                .map_or(0, |idx| idx + 1);
            let last_reply =
                entries[assistant_start..]
                    .iter()
                    .rev()
                    .find_map(|entry| match entry {
                        RunItemView::Reply(reply) if !reply.text.trim().is_empty() => Some(*reply),
                        _ => None,
                    });
            let mut assistant = column![].spacing(gap).width(Fill);
            let mut assistant_has_items = false;
            let has_active_subagent = entries.iter().any(|entry| {
                matches!(entry, RunItemView::Subagent(_, child) if child.local_runs().last().is_some_and(|r| r.status.is_active()))
            });
            let final_reply_index = find_final_reply(&entries);
            let can_collapse_turn = !run.status.is_active()
                && !has_active_subagent
                && assistant_start == 0
                && final_reply_index.is_some_and(|idx| {
                    idx > 0
                        && entries[..idx].iter().any(|entry| {
                            matches!(
                                entry,
                                RunItemView::ActivityGroup(_)
                                    | RunItemView::Subagent(_, _)
                                    | RunItemView::Reply(AssistantMessage {
                                        phase: Some(MessagePhase::Commentary),
                                        ..
                                    })
                            )
                        })
                });

            let mut group = 0;
            let mut has_live_group = false;
            let total_entries = entries.len();
            let mut render_entry = |idx: usize, entry: RunItemView<'a>| -> Element<'a, Message> {
                let is_last = idx + 1 == total_entries;
                match entry {
                    RunItemView::Reply(reply) => self.reply(
                        thread_id,
                        reply,
                        cs,
                        preferences.typography,
                        &selection,
                        workspace,
                        environment_id,
                    ),
                    RunItemView::Steer(message, show_steer_marker) => cards.prompt(
                        thread_id,
                        cards::UserMessage {
                            id: &message.id,
                            text: &message.text,
                            time: &message.created_at,
                            attachments: &message.attachments,
                            edit_run: None,
                            show_steer_marker,
                            receipt: message.receipt,
                            restore_run: (!side_chat_embedded
                                && message.receipt == Some(SteerReceipt::Submitted)
                                && thread.is_some_and(|t| {
                                    t.recoverable_follow_up(run.id, &message.id).is_some()
                                }))
                            .then_some(run.id),
                        },
                        formatted(&message.id, &message.text),
                        session,
                    ),
                    RunItemView::ActivityGroup(actions) => {
                        let live = if run.status.is_active() && is_last {
                            actions
                                .iter()
                                .rev()
                                .copied()
                                .find(|item| item.status == ActivityStatus::Running)
                                .or_else(|| {
                                    actions.last().copied().filter(|item| {
                                        item.status == ActivityStatus::Completed
                                            && run.approvals.is_empty()
                                            && run.questions.iter().all(|q| q.message_response)
                                    })
                                })
                        } else {
                            None
                        };
                        has_live_group |= live.is_some();
                        let current_group = group;
                        group += 1;
                        cards.work(run, current_group, actions, live, &self.expanded)
                    }
                    RunItemView::Notice(activity) => cards.notice(run.id, activity, &self.expanded),
                    RunItemView::Subagent(task, child) => cards.subagent_card(task, child),
                }
            };

            // No work or stop footer belongs to a legacy wake with only a user follow-up.
            if run.is_system_delivery()
                && entries
                    .iter()
                    .all(|entry| matches!(entry, RunItemView::Steer(..)))
            {
                for (index, entry) in entries.into_iter().enumerate() {
                    content = content.push(render_entry(index, entry));
                }
                children.push(content.into());
                continue;
            }
            if can_collapse_turn && let Some(split) = final_reply_index {
                let turn_key = Disclosure::TurnWork(run.id);
                let opened = self.expanded.contains(&turn_key);
                let turn_progress = self.disclosure_springs.progress(&turn_key, opened);
                assistant = assistant.push(cards.turn_work_header(run, opened));
                assistant_has_items = true;
                let mut iter = entries.into_iter().enumerate();
                let mut before = Vec::with_capacity(split);
                for _ in 0..split {
                    if let Some(pair) = iter.next() {
                        before.push(pair);
                    }
                }
                // Published documents are part of the answer even when work is collapsed.
                let mut published = Vec::new();
                before.retain(|(idx, entry)| {
                    if let RunItemView::Reply(reply) = entry
                        && self
                            .replies
                            .get(&reply.id)
                            .is_some_and(visualization::Reply::published)
                    {
                        published.push((*idx, RunItemView::Reply(reply)));
                        return false;
                    }
                    true
                });
                if opened || turn_progress > 0.001 {
                    let mut collapsed_segment = Vec::new();
                    for (idx, entry) in before {
                        if matches!(entry, RunItemView::Notice(_)) {
                            if !collapsed_segment.is_empty() {
                                assistant = assistant.push(
                                    motion::collapse(
                                        turn_progress,
                                        opened,
                                        iced::widget::Column::with_children(std::mem::take(
                                            &mut collapsed_segment,
                                        ))
                                        .spacing(gap)
                                        .width(Fill),
                                    )
                                    .fade(true),
                                );
                            }
                            assistant = assistant.push(render_entry(idx, entry));
                        } else {
                            collapsed_segment.push(render_entry(idx, entry));
                        }
                    }
                    if !collapsed_segment.is_empty() {
                        assistant = assistant.push(
                            motion::collapse(
                                turn_progress,
                                opened,
                                iced::widget::Column::with_children(collapsed_segment)
                                    .spacing(gap)
                                    .width(Fill),
                            )
                            .fade(true),
                        );
                    }
                } else {
                    for (idx, entry) in before {
                        if matches!(entry, RunItemView::Notice(_)) {
                            assistant = assistant.push(render_entry(idx, entry));
                        }
                    }
                }
                for (idx, entry) in published.into_iter().chain(iter) {
                    assistant = assistant.push(render_entry(idx, entry));
                }
            } else {
                let had_subagents = entries
                    .iter()
                    .any(|entry| matches!(entry, RunItemView::Subagent(_, _)));
                let had_notice = entries
                    .iter()
                    .any(|entry| matches!(entry, RunItemView::Notice(_)));
                let has_live_notice = entries.iter().any(|entry| {
                    matches!(
                        entry,
                        RunItemView::Notice(item) if item.status == ActivityStatus::Running
                    )
                });
                for (idx, entry) in entries.into_iter().enumerate() {
                    let rendered = render_entry(idx, entry);
                    if idx < assistant_start {
                        content = content.push(rendered);
                    } else {
                        assistant = assistant.push(rendered);
                        assistant_has_items = true;
                    }
                }
                if (group == 0 && !had_subagents && !had_notice)
                    || (run.status.is_active() && !has_live_group && !has_live_notice)
                {
                    assistant =
                        assistant.push(cards.work(run, group, Vec::new(), None, &self.expanded));
                    assistant_has_items = true;
                }
            }
            if let Some(changes) = self.changes.get(&run.id).filter(|c| !c.files.is_empty()) {
                assistant = assistant.push(cards::changed_files(
                    run.id,
                    &changes.files,
                    &self.expanded,
                    &self.disclosure_springs,
                    preferences.typography.chat_size(),
                    cs,
                ));
                assistant_has_items = true;
            }
            if let Some(wait) = run.provider_wait.filter(|_| run.status.is_active()) {
                let label = match wait.stage {
                    WaitStage::Starting => tt.wait_starting,
                    WaitStage::Response => tt.wait_response,
                    WaitStage::Tool => tt.wait_tool,
                }
                .replace("{minutes}", &(wait.idle_seconds / 60).to_string());
                let mut notice = row![text(label).size(13).color(cs.text).width(Fill)]
                    .spacing(8)
                    .align_y(iced::Center);
                if !side_chat_embedded
                    && thread.is_some_and(|t| !t.is_subagent() && !t.is_side_chat())
                {
                    notice = notice.push(
                        style::control(tt.stop_waiting, ButtonStyle::Quiet)
                            .text_size(12.0)
                            .on_press(Message::StopWaiting {
                                thread_id: thread_id.to_owned(),
                                run_id: run.id,
                            }),
                    );
                }
                assistant = assistant.push(
                    style::surface(notice, cs.muted.scale_alpha(0.10), 8.0)
                        .padding([8, 11])
                        .width(Fill),
                );
                assistant_has_items = true;
            }
            if let Some(error) = &run.error {
                let body = if let Some(failure) = run.provider_failure {
                    let (title, hint) = i18n::current().provider_failure(failure);
                    let key = Disclosure::ProviderFailure(run.id);
                    let details = style::control(tt.details, ButtonStyle::Quiet)
                        .text_size(12.0)
                        .on_press(Message::Toggle(key.clone()));
                    let mut actions = row![details].spacing(6);
                    if !side_chat_embedded
                        && thread.is_some_and(|t| {
                            !t.is_subagent()
                                && t.retryable_unsent().is_some_and(|last| last.id == run.id)
                        })
                    {
                        actions = actions.push(
                            style::control(i18n::common().retry, ButtonStyle::Quiet)
                                .text_size(12.0)
                                .on_press(Message::RetryUnsent {
                                    thread_id: thread_id.to_owned(),
                                    run_id: run.id,
                                }),
                        );
                    }
                    let mut body = column![
                        selection.plain(&title, 13.0, style::ui_font_semibold(), Some(cs.danger)),
                        selection.plain(&hint, 13.0, iced::Font::DEFAULT, Some(cs.text)),
                        actions,
                    ]
                    .spacing(4);
                    if self.expanded.contains(&key) {
                        let diagnostic = format!(
                            "{error}\n{} · {}\nrun_id={}",
                            run.model.instance_id, run.model.model, run.id
                        );
                        body = body.push(selection.plain(
                            &diagnostic,
                            12.0,
                            iced::Font::DEFAULT,
                            Some(cs.muted),
                        ));
                    }
                    body.into()
                } else {
                    selection.plain(error, 13.0, iced::Font::DEFAULT, Some(cs.danger))
                };
                assistant = assistant.push(
                    style::surface(body, cs.danger.scale_alpha(0.10), 8.0)
                        .padding([8, 11])
                        .width(Fill),
                );
                assistant_has_items = true;
            }
            if !run.status.is_active()
                && let Some(reply) = last_reply
            {
                let footer =
                    cards::turn_footer(run, reply, thread_id, fork, preferences.time_format, cs);
                content = content.push(
                    hover_reveal::HoverReveal::new(assistant, footer)
                        .width(Fill)
                        .align(iced::alignment::Horizontal::Left)
                        .spacing(gap)
                        .always_visible(fork == ForkButton::Pending),
                );
            } else if assistant_has_items {
                content = content.push(assistant);
            }
            children.push(content.into());
        }
        if !rows.indices.is_empty() {
            if synced {
                turns = turns.push(plan.finish(children, move |window| Message::TurnWindow {
                    thread: thread_id.to_owned(),
                    window,
                }));
            } else {
                turns = turns.extend(children);
            }
        }
        if let Some(pending) = pending {
            let needs_chips = pending.prompt.contains("](t3-citation://")
                || pending.prompt.contains("](t3-context://")
                || pending.prompt.contains("](ice-thread://")
                || pending.prompt.contains("](t3-thread://")
                || (!prompt_skills.is_empty()
                    && prose::has_skill_mention(&pending.prompt, &prompt_skills));
            let pending_formatted = needs_chips.then(|| {
                let items = pending
                    .document
                    .get_or_init(|| math::prompt_content(&pending.prompt))
                    .items();
                prose::view(
                    items,
                    pending.key,
                    prose::Context {
                        colors: cs,
                        typography: preferences.typography,
                        wrap_overrides: &self.wrap_overrides,
                        images: &self.images,
                        selection: &selection,
                        workspace,
                        environment_id,
                        prompt_skills: Some(prompt_skills.clone()),
                        formulas: &[],
                        streaming_source: None,
                        tables: table::Controls::new(&pending.prompt, copied),
                    },
                )
            });
            turns = turns.push(cards.pending(pending, pending_formatted));
        }
        let body = message_column.place(container(turns).width(Fill).padding([14, 4]));
        let action =
            if let Some(source) = citation.filter(|source| source.citation.thread == thread_id) {
                Some(selection::Action::Comment(source))
            } else if let Some(citation) = &self.selection {
                Some(selection::Action::Cite(
                    citation.clone(),
                    selection::cite_button(cs),
                ))
            } else {
                self.highlight.as_deref().map(selection::Action::Highlight)
            };
        let mut timeline = scroll_area(selection.with_selection(thread_id, body.into(), action))
            .id(navigation::transcript_id(thread_id))
            .height(Fill)
            .width(Fill);
        // Pinning the target changes the old viewport before locate finishes.
        // Its notification can arrive after Located and undo the jump.
        if self.pending_jump.is_none() {
            timeline = timeline.on_scroll(move |view| Message::Scrolled {
                thread: thread_id.to_owned(),
                remaining: view.content_bounds().height
                    - view.bounds().height
                    - view.absolute_offset().y,
                position: view.absolute_offset().y,
                content_height: view.content_bounds().height,
                viewport_height: view.bounds().height,
            });
        }
        let timeline = crate::scrolling::smooth(timeline);
        let mut base = Stack::new().push(timeline);
        let jump_visible = !self.follow;
        let jump_progress = self.jump_latest.progress();
        if self.jump_latest.is_mounted() {
            let pill_cs = cs.with_alpha(jump_progress);
            let latest = style::elevated_surface_alpha(
                style::control_with(
                    row![
                        lucide::ARROW_DOWN.sized(13).color(pill_cs.text),
                        text(tt.jump_to_latest)
                            .size(style::text_xs())
                            .font(style::ui_font_medium())
                            .color(pill_cs.text),
                    ]
                    .align_y(iced::Center)
                    .spacing(5),
                    ButtonStyle::Plain,
                )
                .size(shadcn_iced::button::Size::Xs)
                .padding_x(10.0)
                .on_press(Message::Latest),
                pill_cs.elevated,
                pill_cs.border,
                Radius::PILL,
                ShadowLevel::Subtle,
                pill_cs.dark,
                pill_cs.opacity,
            );
            let jump_id = if is_side_chat {
                iced::widget::Id::from(format!("jump-to-latest/{thread_id}"))
            } else {
                iced::widget::Id::from("jump-to-latest")
            };
            let pill = motion::reveal(
                iced::Vector::new(0.0, motion::lerp(5.0, 0.0, jump_progress)),
                1.0,
                jump_progress,
                container(latest).id(jump_id),
            )
            .interactive(jump_visible);
            base = base.push(
                message_column.place(
                    container(pill)
                        .center_x(Fill)
                        .align_bottom(Fill)
                        .padding(10),
                ),
            );
        }
        self.with_preview(base.into(), thread, cs)
    }

    #[allow(clippy::too_many_arguments)]
    fn reply<'a>(
        &'a self,
        thread: &str,
        reply: &'a AssistantMessage,
        cs: Colors,
        typography: ice_desktop_client::typography::Typography,
        selection: &selection::Document,
        workspace: &'a Workspace,
        environment_id: Option<Uuid>,
    ) -> Element<'a, Message> {
        let tables = table::Controls::new(&reply.text, self.copied_table.map(|(key, _)| key));
        let gallery = Rc::new(prose::MessageGallery::default());
        let body = match self.replies.get(&reply.id) {
            Some(cached) if !cached.blocks.is_empty() => column(
                cached
                    .blocks
                    .iter()
                    .enumerate()
                    .map(|(i, block)| match block {
                        Block::Markdown(document) => prose::block(
                            document.content.items(),
                            reply.id,
                            prose::Context {
                                colors: cs,
                                typography,
                                wrap_overrides: &self.wrap_overrides,
                                images: &self.images,
                                selection,
                                workspace,
                                environment_id,
                                prompt_skills: None,
                                formulas: &document.formulas,
                                streaming_source: cached.streaming_source.as_deref(),
                                tables: tables.clone(),
                            },
                            &gallery,
                        ),
                        Block::Chart {
                            reference,
                            selected,
                        } => self.charts.view(
                            reference,
                            *selected,
                            reply.id,
                            i,
                            typography.chat_size(),
                            cs,
                        ),
                    }),
            )
            .spacing(typography.chat_size() * 0.75)
            .width(Fill)
            .into(),
            _ => selection::body_text(
                cs,
                selection.plain(
                    &reply.text,
                    typography.chat_size(),
                    typography.chat_font.font(),
                    None,
                ),
            ),
        };
        container(gallery.wrap(body))
            .id(selection.reply_id(thread, reply.id))
            .width(Fill)
            .into()
    }

    fn with_preview<'a>(
        &'a self,
        base: Element<'a, Message>,
        thread: Option<&'a Thread>,
        cs: Colors,
    ) -> Element<'a, Message> {
        let tt = i18n::transcript();
        let active_preview = self.preview.as_ref().or(self.closing_preview.as_ref());
        let progress = self.preview_presence.progress();
        let open = self.preview.is_some();
        let modal_cs = cs.with_alpha(motion::modal_opacity(progress, open));
        let content = match active_preview {
            Some(Preview::Diff {
                run_id,
                title,
                contents,
            }) => self.changes.contains_key(run_id).then(|| {
                let contents = contents
                    .as_deref()
                    .or_else(|| {
                        thread
                            .and_then(|t| t.runs.iter().find(|r| r.id == *run_id))
                            .and_then(|r| r.diff.as_deref())
                    })
                    .unwrap_or("");
                let body = if contents.is_empty() {
                    text(tt.no_text_patch).color(modal_cs.muted).into()
                } else {
                    patch::view(contents, modal_cs)
                };
                preview_panel(
                    title.as_str(),
                    container(body)
                        .max_height(560.0)
                        .height(Fill)
                        .width(Fill)
                        .into(),
                    1040.0,
                    modal_cs,
                )
            }),
            None => None,
        };
        let open = open && content.is_some();
        let mounted = self.preview_presence.is_mounted() && content.is_some();
        let backdrop_alpha = motion::backdrop_alpha(progress, cs.dark);
        let content: Option<Element<'a, Message>> =
            content.map(|panel| motion::modal_reveal(progress, open, panel).into());
        Layer::new(
            base,
            content.unwrap_or_else(|| Space::new().into()),
            mounted,
        )
        .animation(Animation::None)
        .padding(dialog::LAYER_PADDING)
        .backdrop_with(move |_| iced::Color::BLACK.scale_alpha(backdrop_alpha))
        .on_dismiss(Message::ClosePreview)
        .into()
    }
}

fn preview_panel<'a>(
    title: &str,
    content: Element<'a, Message>,
    width: f32,
    cs: Colors,
) -> Element<'a, Message> {
    let header = row![
        text(title.to_owned())
            .size(style::text_base())
            .font(style::ui_font_semibold())
            .color(cs.text)
            .width(Fill),
        dialog::close_button(Some(Message::ClosePreview)),
    ]
    .spacing(8)
    .align_y(iced::Center);
    style::elevated_surface_alpha(
        column![header, style::hairline_h(cs.border_subtle, 0.0), content]
            .padding(16)
            .spacing(10)
            .width(Fill),
        cs.elevated,
        cs.border,
        Radius::XL,
        ShadowLevel::Modal,
        cs.dark,
        cs.opacity,
    )
    .max_width(width)
    .width(Fill)
    .into()
}

fn latest(thread: &str) -> Task<Message> {
    iced::widget::operation::snap_to(
        navigation::transcript_id(thread),
        scrollable::RelativeOffset::END,
    )
}

fn turn_reply_text(run: &Run) -> String {
    let mut replies = Vec::new();
    for entry in run.chat_timeline() {
        match entry {
            TimelineEntry::Steer(_) => replies.clear(),
            TimelineEntry::Reply(reply) if !reply.text.trim().is_empty() => {
                replies.push(reply.text.as_str());
            }
            _ => {}
        }
    }
    replies.join("\n\n")
}

enum RunItemView<'a> {
    Reply(&'a AssistantMessage),
    Steer(&'a SteeredMessage, bool),
    ActivityGroup(Vec<&'a Activity>),
    Notice(&'a Activity),
    Subagent(&'a DelegatedTask, &'a Thread),
}

fn build_run_items<'a>(run: &'a Run, workspace: &'a Workspace) -> Vec<RunItemView<'a>> {
    let mut run_tasks: Vec<(&'a DelegatedTask, &'a Thread)> = workspace
        .delegated_tasks
        .values()
        .filter(|task| task.parent_run == run.id)
        .filter_map(|task| {
            workspace
                .threads
                .get(&task.child_thread)
                .map(|child| (task, child.as_ref()))
        })
        .collect();
    run_tasks.sort_by(|(_, a), (_, b)| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));

    let mut entries = Vec::new();
    let mut placed = HashSet::new();
    let mut pending_activities: Vec<&'a Activity> = Vec::new();
    let mut previous_was_steer = false;

    let flush_activities = |pending: &mut Vec<&'a Activity>, entries: &mut Vec<RunItemView<'a>>| {
        if !pending.is_empty() {
            entries.push(RunItemView::ActivityGroup(std::mem::take(pending)));
        }
    };

    for item in run.chat_timeline().into_iter().filter(|entry| {
        !matches!(entry, TimelineEntry::Activity(item) if
            item.kind == ice::orchestration::ActivityKind::Reasoning &&
            item.status == ActivityStatus::Completed &&
            item.detail.as_deref().is_none_or(|s| s.trim().is_empty()))
    }) {
        let is_steer = matches!(item, TimelineEntry::Steer(_));
        let show_steer_marker =
            is_steer && !previous_was_steer && !(run.is_system_delivery() && entries.is_empty());
        previous_was_steer = is_steer;

        match item {
            TimelineEntry::Prompt => {}
            TimelineEntry::Reply(reply) => {
                flush_activities(&mut pending_activities, &mut entries);
                entries.push(RunItemView::Reply(reply));
            }
            TimelineEntry::Steer(message) => {
                flush_activities(&mut pending_activities, &mut entries);
                entries.push(RunItemView::Steer(message, show_steer_marker));
            }
            TimelineEntry::Subagent(task_id) => {
                if placed.insert(task_id)
                    && let Some(task) = workspace.delegated_tasks.get(&task_id)
                    && let Some(child) = workspace.threads.get(&task.child_thread)
                {
                    flush_activities(&mut pending_activities, &mut entries);
                    entries.push(RunItemView::Subagent(task, child));
                }
            }
            TimelineEntry::Activity(activity) => {
                if matches!(
                    activity.kind,
                    ActivityKind::Compaction | ActivityKind::ProviderRetry(_)
                ) {
                    flush_activities(&mut pending_activities, &mut entries);
                    entries.push(RunItemView::Notice(activity));
                    continue;
                }
                if cards::mcp_presentation::is_delegate_task(activity)
                    && activity.status != ActivityStatus::Failed
                    && !run_tasks.is_empty()
                {
                    let matched = activity
                        .detail
                        .as_deref()
                        .and_then(|detail| {
                            run_tasks.iter().find(|(task, child)| {
                                detail.contains(&task.id.to_string()) || detail.contains(&child.id)
                            })
                        })
                        .or_else(|| {
                            run_tasks
                                .iter()
                                .find(|(task, _)| !placed.contains(&task.id))
                        });
                    if let Some(&(task, child)) = matched {
                        if placed.insert(task.id) {
                            flush_activities(&mut pending_activities, &mut entries);
                            entries.push(RunItemView::Subagent(task, child));
                        }
                        continue;
                    }
                }
                pending_activities.push(activity);
            }
        }
    }
    flush_activities(&mut pending_activities, &mut entries);

    let remaining: Vec<_> = run_tasks
        .into_iter()
        .filter(|(task, _)| !placed.contains(&task.id))
        .collect();
    if !remaining.is_empty() {
        let insert_at = find_final_reply(&entries).unwrap_or(entries.len());
        for (offset, (task, child)) in remaining.into_iter().enumerate() {
            entries.insert(insert_at + offset, RunItemView::Subagent(task, child));
        }
    }
    entries
}

fn find_final_reply(entries: &[RunItemView<'_>]) -> Option<usize> {
    let is_final_position = |idx: usize| {
        !entries[idx + 1..].iter().any(|entry| {
            matches!(
                entry,
                RunItemView::ActivityGroup(_)
                    | RunItemView::Notice(_)
                    | RunItemView::Subagent(_, _)
            )
        })
    };
    entries
        .iter()
        .enumerate()
        .rev()
        .find_map(|(idx, entry)| {
            matches!(
                entry,
                RunItemView::Reply(reply)
                    if reply.phase == Some(MessagePhase::FinalAnswer)
                        && !reply.text.trim().is_empty()
            )
            .then_some(idx)
        })
        .or_else(|| {
            entries.iter().enumerate().rev().find_map(|(idx, entry)| {
                (is_final_position(idx)
                    && matches!(
                        entry,
                        RunItemView::Reply(reply)
                            if reply.phase != Some(MessagePhase::Commentary)
                                && !reply.text.trim().is_empty()
                    ))
                .then_some(idx)
            })
        })
        .or_else(|| {
            entries.iter().enumerate().rev().find_map(|(idx, entry)| {
                (is_final_position(idx)
                    && matches!(
                        entry,
                        RunItemView::Reply(reply) if !reply.text.trim().is_empty()
                    ))
                .then_some(idx)
            })
        })
}

fn build_prompt_skills<'a>(
    providers: Option<&'a ProviderCatalogs>,
    cached_skills: &[&'a Skill],
    preferred_instance: Option<&str>,
) -> HashMap<&'a str, &'a Skill> {
    let mut map = HashMap::new();
    let mut register = |skill: &'a Skill| {
        if skill.enabled && skill.user_invocable != Some(false) {
            map.entry(skill.name.as_str()).or_insert(skill);
        }
    };
    for &skill in cached_skills {
        register(skill);
    }
    if let Some(catalogs) = providers {
        if let Some(instance) = preferred_instance
            && let Some(catalog) = catalogs.get(instance)
        {
            for skill in &catalog.runtime.inventory.skills {
                register(skill);
            }
        }
        for catalog in catalogs.values() {
            for skill in &catalog.runtime.inventory.skills {
                register(skill);
            }
        }
    }
    map
}

fn side_chat_context_divider<'a>(
    workspace: &'a Workspace,
    parent_id: &str,
    embedded: bool,
    cs: Colors,
) -> Element<'a, Message> {
    let pt = i18n::panels();
    let parent_title = workspace
        .threads
        .get(parent_id)
        .map(|thread| thread.title.as_str())
        .filter(|title| !title.trim().is_empty())
        .unwrap_or(pt.side_chat_parent_thread);
    let label_row = row![
        lucide::MESSAGES_SQUARE.sized(12).color(cs.muted),
        style::ui_text(pt.side_chat_context_from)
            .size(style::text_xs())
            .color(cs.muted),
        style::ui_text("·").size(style::text_xs()).color(cs.muted),
        style::ui_text(ice_desktop_client::short(parent_title, 42))
            .size(style::text_xs())
            .font(if embedded {
                style::ui_font()
            } else {
                style::ui_font_medium()
            })
            .color(if embedded { cs.muted } else { cs.text }),
    ]
    .spacing(5)
    .align_y(iced::Center);
    let badge: Element<'a, Message> = if embedded {
        container(label_row).padding([2, 6]).into()
    } else {
        ice_ui::tooltip::tooltip(
            style::bordered_surface(
                style::control_with(label_row, ButtonStyle::Quiet)
                    .size(shadcn_iced::button::Size::Xs)
                    .padding_x(8.0)
                    .on_press(Message::OpenThread(parent_id.to_owned())),
                cs.surface_subtle,
                cs.border_subtle,
                Radius::PILL,
            ),
            pt.side_chat_open_parent,
        )
        .into()
    };
    let line = || container(style::hairline_h(cs.border_subtle, 0.0)).width(Fill);
    container(
        row![line(), badge, line()]
            .spacing(10)
            .align_y(iced::Center),
    )
    .padding([2, 0])
    .width(Fill)
    .into()
}
