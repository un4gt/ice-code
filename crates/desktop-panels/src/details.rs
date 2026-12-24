use std::{collections::HashMap, path::PathBuf};

use ice::{
    environment::EnvironmentIdentity,
    orchestration::{Project, Subagent, Thread, Workspace},
    provider::ProviderCatalogs,
};
use ice_ui::Element;
use ice_ui::{
    button::{Button, Size as UiButtonSize, Variant, button},
    tooltip,
};
use iced::{
    Center, Fill, Task, clipboard,
    widget::{Space, column, container, mouse_area, row},
};
use shadcn_iced::{
    dialog::dialog,
    icon::lucide,
    primitive::{Pressable, Side},
};

use crate::{
    i18n,
    motion::{self, Spring, SpringParams},
    scrolling,
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel},
};

pub mod agents;
mod editors;
mod repository;
pub mod side_chats;

pub fn width(conversation_width: f32) -> f32 {
    let scale = style::ui_scale().clamp(1.0, 1.25);
    (conversation_width * 0.22)
        .min(264.0 * scale)
        .max(208.0 * scale)
}

#[derive(Clone, Debug)]
pub enum Message {
    Toggle,
    OpenDiff,
    OpenFolder,
    CopyPath,
    FolderOpened(PathBuf, Result<(), String>),
    Editors(editors::Message),
    Repository(repository::Message),
    Agents(agents::Message),
    SideChats(side_chats::Message),
}

pub struct Details {
    visibility: HashMap<String, bool>,
    target: Option<String>,
    path: Option<PathBuf>,
    folder_error: Option<String>,
    editors: editors::Pane,
    repository: repository::Pane,
    agents: agents::Pane,
    side_chats: side_chats::Pane,
    open_spring: Spring,
}

impl Default for Details {
    fn default() -> Self {
        Self {
            visibility: HashMap::new(),
            target: None,
            path: None,
            folder_error: None,
            editors: editors::Pane::default(),
            repository: repository::Pane::default(),
            agents: agents::Pane::default(),
            side_chats: side_chats::Pane::default(),
            open_spring: Spring::settled(0.0, SpringParams::SMOOTH),
        }
    }
}

impl Details {
    pub fn is_animating(&self) -> bool {
        self.open_spring.is_active() || self.agents.is_animating()
    }

    pub fn advance_motion(&mut self, dt: f32) {
        self.open_spring.step(dt);
        self.agents.advance_motion(dt);
    }

    pub fn restore(&mut self, show_details: bool) {
        self.open_spring
            .snap_to(if show_details { 1.0 } else { 0.0 });
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_progress_for_test(&mut self, visible: bool, progress: f32) {
        let clamped = progress.clamp(0.0, 1.0);
        self.open_spring.snap_to(clamped);
        let target = if visible { 1.0 } else { 0.0 };
        if (clamped - target).abs() > 0.002 {
            self.open_spring
                .animate_to_with(target, SpringParams::SMOOTH);
        }
    }

    pub fn progress(&self, default_visibility: bool) -> f32 {
        let logical = if self.visible(default_visibility) {
            1.0
        } else {
            0.0
        };
        if !motion::is_enabled() || self.open_spring.is_settled() {
            logical
        } else {
            self.open_spring.clamped()
        }
    }

    pub fn preferred_editor(&self) -> Option<&ice::editors::Editor> {
        self.editors.preferred()
    }

    pub fn visible(&self, default: bool) -> bool {
        self.target
            .as_ref()
            .and_then(|id| self.visibility.get(id))
            .copied()
            .unwrap_or(default)
    }

    pub fn use_preference(&mut self, previous_default: bool, next_default: bool) {
        let was_visible = self.visible(previous_default);
        self.visibility.clear();
        if self.open_spring.is_settled() {
            self.open_spring
                .snap_to(if was_visible { 1.0 } else { 0.0 });
        }
        self.open_spring
            .animate_to(if next_default { 1.0 } else { 0.0 });
    }

    pub fn transition_to(&mut self, from_progress: f32, visible: bool, params: SpringParams) {
        let target = if visible { 1.0 } else { 0.0 };
        if !motion::is_enabled() {
            self.open_spring.snap_to(target);
            return;
        }
        if self.open_spring.is_settled() {
            self.open_spring.snap_to(from_progress.clamp(0.0, 1.0));
        }
        self.open_spring.animate_to_with(target, params);
    }

    pub fn refresh(&mut self) -> Task<Message> {
        self.repository.refresh().map(Message::Repository)
    }

    pub fn refresh_checkout(
        &mut self,
        stats: ice_workspace::repository::CheckoutStats,
    ) -> Task<Message> {
        self.repository.read(Some(stats)).map(Message::Repository)
    }

    pub fn branch(&self) -> Option<&str> {
        self.repository.branch()
    }

    pub fn sync(
        &mut self,
        project: Option<&Project>,
        thread: Option<&Thread>,
        session: Option<&dyn ice::client::ProjectService>,
        preserve_motion: bool,
    ) -> Task<Message> {
        let next = super::conversation_directory(project, thread);
        let next_target = thread
            .map(|t| format!("thread/{}", t.id))
            .or_else(|| project.map(|p| format!("draft/{}", p.id)));
        if self.target != next_target {
            self.target = next_target;
            if !preserve_motion {
                self.open_spring.snap_to_target();
            }
        }
        if self.path.as_deref() != next {
            self.path = next.map(ToOwned::to_owned);
            self.folder_error = None;
            self.editors.clear_error();
        }
        let agents = self.agents.sync(thread, session).map(Message::Agents);
        self.side_chats.sync(thread);
        let git = self
            .repository
            .sync(next.filter(|_| session.is_some()), thread)
            .map(Message::Repository);
        let editors = if project.is_some() {
            self.editors.discover().map(Message::Editors)
        } else {
            Task::none()
        };
        Task::batch([git, editors, agents])
    }

    pub fn update(
        &mut self,
        message: Message,
        default_visibility: bool,
        session: Option<&dyn ice::client::ProjectService>,
    ) -> Task<Message> {
        match message {
            Message::OpenDiff => {}
            Message::Toggle => {
                let was_visible = self.visible(default_visibility);
                let visible = !was_visible;
                if let Some(id) = &self.target {
                    self.visibility.insert(id.clone(), visible);
                    if self.open_spring.is_settled() {
                        self.open_spring
                            .snap_to(if was_visible { 1.0 } else { 0.0 });
                    }
                    if visible {
                        self.open_spring.animate_to_with(1.0, SpringParams::SMOOTH);
                    } else {
                        self.open_spring
                            .animate_to_with(0.0, SpringParams::SMOOTH.exit());
                    }
                }
                if visible {
                    return self.repository.refresh().map(Message::Repository);
                }
            }
            Message::OpenFolder => {
                if let Some(path) = &self.path {
                    let opened = path.clone();
                    let task = path.clone();
                    return Task::perform(
                        ice_desktop_platform::blocking(move || open::that_detached(task)),
                        move |result| Message::FolderOpened(opened, result),
                    );
                }
            }
            Message::CopyPath => {
                if let Some(path) = &self.path {
                    return clipboard::write(path.to_string_lossy().into_owned());
                }
            }
            Message::FolderOpened(path, result) if self.path.as_ref() == Some(&path) => {
                self.folder_error = result.err()
            }
            Message::FolderOpened(..) => {}
            Message::Editors(message) => {
                return self
                    .editors
                    .update(message, self.path.as_deref())
                    .map(Message::Editors);
            }
            Message::Repository(message) => {
                return self
                    .repository
                    .update(message, session)
                    .map(Message::Repository);
            }
            Message::Agents(message) => {
                return self.agents.update(message, session).map(Message::Agents);
            }
            Message::SideChats(_) => {}
        }
        Task::none()
    }

    pub fn dismiss(&mut self) -> bool {
        self.side_chats.dismiss()
    }

    pub fn update_side_chat(
        &mut self,
        message: side_chats::Message,
        confirm_delete: bool,
    ) -> Option<String> {
        self.side_chats.update(message, confirm_delete)
    }

    pub fn known_agents<'a>(&self, thread: Option<&'a Thread>) -> std::borrow::Cow<'a, [Subagent]> {
        self.agents.known(thread)
    }

    pub fn view<'a>(
        &'a self,
        environment: Option<&'a EnvironmentIdentity>,
        workspace: &'a Workspace,
        providers: Option<&'a ProviderCatalogs>,
        thread: Option<&'a Thread>,
        width: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let Some(path) = self.path.as_deref() else {
            return Space::new().into();
        };
        let pt = i18n::panels();
        let folder = style::icon_control(
            lucide::FOLDER,
            ButtonStyle::Quiet,
            Some(Message::OpenFolder),
        );
        let location = container(
            style::ui_text(path.to_string_lossy().into_owned())
                .size(style::text_xs())
                .wrapping(iced::widget::text::Wrapping::Glyph),
        )
        .max_width(width - 16.0)
        .max_height(330)
        .clip(true);
        let folder = tooltip::custom(
            mouse_area(folder).on_right_press(Message::CopyPath),
            location,
        )
        .side(Side::Left);

        let name = environment.map_or(pt.local_environment, |identity| identity.name.as_str());
        let header = row![
            lucide::MONITOR.sized(15).color(cs.muted),
            label(name, 26),
            folder,
        ]
        .align_y(Center)
        .spacing(8)
        .padding([0, 8]);

        let workspace_section = column![
            header,
            self.editors.view(cs).map(Message::Editors),
            // TODO: "Add project script"（项目脚本配置）为待实现功能，待实现后在此处恢复入口。
            self.folder_error
                .as_deref()
                .map(|error| error_text(error, cs)),
        ]
        .padding([4, 6]);

        let mut body = column![workspace_section].spacing(10).width(Fill);
        if let Some(repo) = self.repository.view(cs) {
            body = body.push(repo.map(|message| match message {
                repository::Message::OpenDiff => Message::OpenDiff,
                message => Message::Repository(message),
            }));
        }
        if let Some(agents) = self.agents.view(workspace, providers, thread, cs) {
            body = body.push(agents.map(Message::Agents));
        }
        if let Some(side_chats) = self.side_chats.view(workspace, thread, cs) {
            body = body.push(side_chats.map(Message::SideChats));
        }

        // Matches `ThreadDetailsCard`'s `.dropdown-glass` surface:
        // `color-mix(popover 18%, color-mix(popover 80%, transparent))` (~83.6% over canvas)
        // with a 10% foreground hairline ring.
        let panel_fill = style::mix(cs.surface_overlay, cs.background, 0.836);
        let card = style::elevated_surface_alpha(
            scrolling::vertical(body, |scroll| scroll.width(Fill)),
            panel_fill,
            cs.text.scale_alpha(0.10),
            Radius::LG,
            ShadowLevel::Subtle,
            cs.dark,
            cs.opacity,
        )
        .padding([4, 2])
        .width(width);
        let confirming = self.side_chats.confirming_delete();
        let overlay = dialog(card, confirming.is_some())
            .on_close(Message::SideChats(side_chats::Message::CancelDelete));
        let Some((id, title)) = confirming else {
            return overlay.into();
        };
        let locale = i18n::current();
        let common = locale.common();
        let confirm_id = id.to_owned();
        overlay
            .title(pt.side_chat_delete)
            .description(locale.side_chat_delete_confirm(title))
            .footer_buttons(move |fill| {
                let cancel = style::control(common.cancel, ButtonStyle::Plain)
                    .size(UiButtonSize::Sm)
                    .on_press(Message::SideChats(side_chats::Message::CancelDelete));
                let confirm = button(common.delete)
                    .variant(Variant::Destructive)
                    .size(UiButtonSize::Sm)
                    .on_press(Message::SideChats(side_chats::Message::ConfirmDelete(
                        confirm_id.clone(),
                    )));
                if fill {
                    vec![cancel.width(Fill).into(), confirm.width(Fill).into()]
                } else {
                    vec![cancel.into(), confirm.into()]
                }
            })
            .into()
    }
}

fn label<'a, M: 'a>(value: &str, chars: usize) -> Element<'a, M> {
    container(
        style::ui_text(super::sidebar::short(value, chars))
            .size(style::text_sm())
            .wrapping(iced::widget::text::Wrapping::None),
    )
    .width(Fill)
    .clip(true)
    .into()
}

fn row_button<'a, M: Clone + 'a>(content: impl Into<Element<'a, M>>) -> Button<'a, M> {
    style::control_with(content, ButtonStyle::Plain)
        .size(UiButtonSize::Sm)
        .padding_x(8.0)
}

fn control<'a, M: Clone + 'a>(content: impl Into<Element<'a, M>>) -> Button<'a, M> {
    row_button(content).width(Fill)
}

fn menu_trigger<'a, M: Clone + 'a>(cs: Colors) -> Button<'a, M> {
    row_button(lucide::CHEVRON_DOWN.sized(13).color(cs.muted)).without_background()
}

fn split_control<'a, M: Clone + 'a>(
    primary: Button<'a, M>,
    menu: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    // A single hover transition spans both independently focusable actions.
    let actions = row![primary.without_background()]
        .push(menu)
        .align_y(Center);
    Pressable::new(actions)
        .width(Fill)
        .clip_background(true)
        .style(|theme, status| {
            let mut style = ice_ui::button::style(theme, status, Variant::Ghost);
            style.border.radius = UiButtonSize::Sm.radius(&shadcn_iced::tokens(theme)).into();
            style
        })
        .into()
}

fn error_text<'a, M: 'a>(error: &str, cs: Colors) -> Element<'a, M> {
    container(
        style::ui_text(super::sidebar::short(error, 240))
            .size(style::text_xs())
            .color(cs.danger)
            .wrapping(iced::widget::text::Wrapping::Glyph),
    )
    .padding([4, 8])
    .width(Fill)
    .clip(true)
    .into()
}
