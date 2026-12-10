use ice::orchestration::Project;
use ice_code_server::local::ProviderDriver;
use ice_ui::tooltip::tooltip;
use iced::{
    Center, Color, Element, Fill, Font, Length, Padding, Pixels, Rectangle, Renderer, Shrink, Size,
    Theme,
    advanced::{
        Layout, Widget, layout, mouse, renderer,
        text::{self as advanced_text, Paragraph, Renderer as TextRenderer, paragraph::Plain},
        widget::{Operation, Tree, tree},
    },
    border,
    widget::{Space, button, button::Status, column, container, row, text},
};
use shadcn_iced::{
    icon::lucide,
    primitive::{Pressable, focus::Ring},
    tokens,
};
use time::OffsetDateTime;
use unicode_segmentation::UnicodeSegmentation;

use super::{DraftRow, Message, View, short};
use crate::app::{
    brand, i18n, motion,
    style::{self, Colors, Radius, ShadowLevel, TypeScale},
};

type Shaped = <Renderer as TextRenderer>::Paragraph;

struct EllipsizedText {
    value: String,
    color: Color,
    size: f32,
    font: Font,
    width: Length,
}

#[derive(Default)]
struct EllipsizedState {
    full: Plain<Shaped>,
    shortened: Option<Shaped>,
    width: Option<f32>,
}

impl<M> Widget<M, Theme, Renderer> for EllipsizedText {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<EllipsizedState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(EllipsizedState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<EllipsizedState>();
        let width = limits.max().width;
        let format = advanced_text::Text {
            content: self.value.as_str(),
            bounds: Size::INFINITE,
            font: self.font,
            size: Pixels(self.size),
            line_height: Default::default(),
            align_x: Default::default(),
            align_y: iced::alignment::Vertical::Top,
            shaping: advanced_text::Shaping::Advanced,
            wrapping: advanced_text::Wrapping::None,
        };
        if state.full.update(format) || state.width != Some(width) {
            state.shortened = (state.full.min_width() > width).then(|| {
                let visible = ellipsize_to_width(format, width);
                Shaped::with_text(format.with_content(&visible))
            });
            state.width = Some(width);
        }
        layout::Node::new(limits.resolve(self.width, Shrink, state.full.min_bounds()))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<EllipsizedState>();
        if let Some(clip) = viewport.intersection(&layout.bounds()) {
            text::draw(
                renderer,
                defaults,
                layout.bounds(),
                state.shortened.as_ref().unwrap_or(state.full.raw()),
                text::Style {
                    color: Some(self.color),
                },
                &clip,
            );
        }
    }

    fn operate(
        &mut self,
        _: &mut Tree,
        layout: Layout<'_>,
        _: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.value);
    }
}

fn ellipsize_to_width(format: advanced_text::Text<&str>, width: f32) -> String {
    let ends: Vec<_> = format
        .content
        .grapheme_indices(true)
        .map(|(i, _)| i)
        .collect();
    let count = ends.partition_point(|&end| {
        let candidate = format!("{}…", &format.content[..end]);
        Shaped::with_text(format.with_content(&candidate)).min_width() <= width
    });
    count
        .checked_sub(1)
        .map_or_else(String::new, |i| format!("{}…", &format.content[..ends[i]]))
}

fn ellipsized_label(value: &str, size: f32, font: Font, color: Color) -> Element<'static, Message> {
    let clean = value.split_whitespace().collect::<Vec<_>>().join(" ");
    Element::new(EllipsizedText {
        value: clean,
        color,
        size,
        font,
        width: Fill,
    })
}

fn thread_title(value: &str, selected: bool, color: Color) -> Element<'static, Message> {
    let clean = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let weight = if selected {
        style::ui_font_medium()
    } else {
        style::ui_font()
    };
    tooltip(
        Element::new(EllipsizedText {
            value: clean.clone(),
            color,
            size: style::scaled(TypeScale::UI),
            font: weight,
            width: Fill,
        }),
        clean,
    )
    .into()
}

fn status_dot(color: Color) -> Element<'static, Message> {
    style::surface(Space::new(), color, Radius::PILL)
        .width(6)
        .height(6)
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
    let working = super::list::working_started(context.workspace, thread, now);
    let regenerating = context.regenerating.contains(&thread.id);
    let selected = context.thread == Some(thread.id.as_str());
    let is_busy = working.is_some() || regenerating;

    let hint = match working {
        _ if regenerating => wt.regenerating_title.into(),
        Some(started) => {
            let duration = locale.relative_elapsed((now - started).whole_seconds(), true);
            locale.working_elapsed(&duration)
        }
        None => locale.relative_elapsed((now - thread.activity_at(now)).whole_seconds(), false),
    };

    // Line 1: pixel-exact ellipsized title + status indicator
    let trailing: Element<'static, Message> = match shortcut {
        Some(label) => shortcut_badge(label),
        None => {
            let dot: Option<Element<'static, Message>> = if is_busy {
                Some(motion::breathing_dot(cs.accent, 6.0).halo(true).into())
            } else if thread.metadata.unread {
                Some(status_dot(cs.accent))
            } else {
                None
            };
            let stamp = style::ui_text(hint)
                .size(style::scaled(TypeScale::MICRO))
                .wrapping(text::Wrapping::None)
                .color(if is_busy { cs.accent } else { cs.faint });
            row![dot, stamp].align_y(Center).spacing(5).into()
        }
    };
    let primary_line = row![thread_title(&thread.title, selected, cs.text), trailing]
        .align_y(Center)
        .spacing(6)
        .width(Fill);

    // Line 2: compact rounded project badge + directory name + optional remote env pill + provider icon
    let directory = project
        .root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&project.title);
    // Only display the environment badge when connected to a remote workspace;
    // local sessions never render machine hostname noise (e.g. "admin").
    let remote_env = context
        .is_remote
        .then(|| {
            context
                .environment
                .map(|identity| identity.name.trim())
                .filter(|name| !name.is_empty())
        })
        .flatten();
    let env_pill = remote_env.map(|name| {
        style::bordered_surface(
            style::ui_text(short(name, 12))
                .size(style::scaled(TypeScale::MICRO))
                .color(cs.muted)
                .wrapping(text::Wrapping::None),
            cs.surface_subtle,
            cs.border_subtle,
            Radius::XS,
        )
        .padding([1, 5])
    });
    let provider = active.map_or(&thread.model, |run| &run.model);
    let secondary_line = row![
        style::project_icon_sized(&project.title, 16.0),
        ellipsized_label(
            directory,
            style::scaled(TypeScale::CAPTION),
            style::ui_font(),
            cs.muted
        ),
        env_pill,
        provider_icon(&provider.instance_id, cs),
    ]
    .align_y(Center)
    .spacing(6)
    .width(Fill);

    let body = column![
        primary_line,
        secondary_line,
        entry.hit.as_ref().map(|h| ellipsized_label(
            &h.snippet,
            style::scaled(TypeScale::CAPTION),
            style::ui_font(),
            cs.muted
        )),
    ]
    .spacing(4)
    .width(Fill);

    container(pressable(body, selected, menu_open, cs, entry.target()))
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
    let wt = i18n::workbench();
    let trailing: Element<'static, Message> = match shortcut {
        Some(label) => shortcut_badge(label),
        None => style::ui_text(wt.unsent_draft)
            .size(style::scaled(TypeScale::MICRO))
            .color(cs.faint)
            .wrapping(text::Wrapping::None)
            .into(),
    };
    let primary_line = row![
        lucide::SQUARE_PEN.sized(12).color(cs.accent),
        thread_title(&draft.preview, draft.active, cs.text),
        trailing,
    ]
    .align_y(Center)
    .spacing(6)
    .width(Fill);
    let secondary_line = row![
        style::project_icon_sized(&project.title, 16.0),
        ellipsized_label(
            &project.title,
            style::scaled(TypeScale::CAPTION),
            style::ui_font(),
            cs.muted
        ),
    ]
    .align_y(Center)
    .spacing(6)
    .width(Fill);
    pressable(
        column![primary_line, secondary_line].spacing(4).width(Fill),
        draft.active,
        menu_open,
        cs,
        Message::Project(project.id.clone()),
    )
}

fn shortcut_badge(label: String) -> Element<'static, Message> {
    container(
        style::ui_text(label)
            .size(style::scaled(TypeScale::MICRO))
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
    let indicator = selected.then(|| {
        style::surface(Space::new(), cs.accent, Radius::PILL)
            .width(2.5)
            .height(26)
    });
    // 16px single-edge grid: list outer padding is 8px, so content inset inside each row is 8px.
    // Selected: left 2.0 + bar 2.5 + gap 3.5 = 8.0px. Unselected: left 8.0px.
    let inner = row![indicator, container(content).width(Fill)]
        .align_y(Center)
        .spacing(if selected { 3.5 } else { 0.0 })
        .width(Fill);

    Pressable::new(inner)
        .width(Fill)
        .padding(Padding {
            top: 7.0,
            right: 8.0,
            bottom: 7.0,
            left: if selected { 2.0 } else { 8.0 },
        })
        .focusable(true)
        .style(move |_theme, status| {
            let mut base = button::Style {
                text_color: cs.text,
                border: border::rounded(Radius::MD),
                ..Default::default()
            };
            if selected {
                if cs.dark {
                    base.background = Some(cs.selected.into());
                    base.border = border::rounded(Radius::MD)
                        .width(1)
                        .color(cs.accent.scale_alpha(0.24));
                } else {
                    base.background = Some(cs.surface.into());
                    base.border = border::rounded(Radius::MD).width(1).color(cs.border_subtle);
                    base.shadow = style::shadow(ShadowLevel::Subtle, false);
                }
            } else if matches!(status, Status::Hovered) {
                base.background = Some(cs.hover.into());
            } else if matches!(status, Status::Pressed) {
                base.background = Some(cs.selected.into());
            }
            if menu_open || status == Status::Pressed {
                let opacity = if status == Status::Pressed {
                    0.65
                } else {
                    0.45
                };
                base.border = border::rounded(Radius::MD)
                    .width(1)
                    .color(cs.accent.scale_alpha(opacity));
            }
            base
        })
        .ring(|theme, _, focused| {
            let theme = tokens(theme);
            focused.then(|| Ring {
                color: theme.palette.sidebar_ring.scale_alpha(0.5),
                width: 2.0,
                radius: Radius::MD.into(),
            })
        })
        .on_press(message)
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
    brand::provider_icon(driver, cs.faint, 13)
}
