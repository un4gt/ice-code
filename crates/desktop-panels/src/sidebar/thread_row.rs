use ice::orchestration::{Project, RunStatus, ThreadMutation, ThreadSection};
use ice::provider::ProviderDriver;
use ice_desktop_platform::notifications::RequestKind;
use ice_ui::Element;
use ice_ui::tooltip::tooltip;
use iced::{
    Center, Color, Event, Fill, Font, Length, Padding, Pixels, Point, Rectangle, Renderer, Shrink,
    Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        text::{self as advanced_text, Paragraph, Renderer as TextRenderer, paragraph::Plain},
        widget::{Operation, Tree, tree},
    },
    border,
    widget::{Space, button, button::Status, column, container, row, text},
};
use shadcn_iced::{
    icon::lucide,
    primitive::{Pressable, Side, focus::Ring},
    tokens,
};
use time::OffsetDateTime;
use unicode_segmentation::UnicodeSegmentation;

use super::{DraftRow, Message, View, menu};
use crate::{
    brand, i18n, motion,
    style::{self, Colors, Radius},
};

// Matches T3 Code's `SidebarThreadRow.tsx` (`sidebarCardHeightRem` = 4.875rem)
// mapped through `ice-code`'s `rem(1.0) = 12.8px` logical pixel scale.
const CARD_RADIUS: f32 = style::rem(0.375);
const CARD_PADDING: Padding = Padding {
    top: style::rem(0.5),
    right: style::rem(0.625),
    bottom: style::rem(0.5),
    left: style::rem(0.625),
};
const HEADER_GAP: f32 = style::rem(0.375);
const TITLE_TOP_GAP: f32 = style::rem(0.25);
const META_TOP_GAP: f32 = style::rem(0.125);
const TITLE_LINE_HEIGHT: f32 = 1.25 / 0.875;
const META_LINE_HEIGHT: f32 = 1.0 / 0.75;

type Shaped = <Renderer as TextRenderer>::Paragraph;

struct EllipsizedText {
    value: String,
    color: Color,
    size: f32,
    line_height: advanced_text::LineHeight,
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
            line_height: self.line_height,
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
        line_height: advanced_text::LineHeight::Relative(META_LINE_HEIGHT),
        font,
        width: Fill,
    })
}

fn thread_title(value: &str, color: Color, emphasized: bool) -> Element<'static, Message> {
    let clean = value.split_whitespace().collect::<Vec<_>>().join(" ");
    tooltip(
        Element::new(EllipsizedText {
            value: clean.clone(),
            color,
            size: style::text_sm(),
            line_height: advanced_text::LineHeight::Relative(TITLE_LINE_HEIGHT),
            font: if emphasized {
                style::ui_font_medium()
            } else {
                style::ui_font()
            },
            width: Fill,
        }),
        clean,
    )
    .into()
}

fn status_dot(color: Color) -> Element<'static, Message> {
    style::surface(Space::new(), color, Radius::PILL)
        .width(5)
        .height(5)
        .into()
}

#[derive(Default)]
struct CardState {
    hovered: bool,
}

/// Three-line sidebar thread card content that swaps the top-right metadata slot
/// between idle timestamp/status and inline quick actions (`Snooze`, `Settle`)
/// on hover or when pinned, with zero vertical layout shift.
struct CardContent<'a, Message> {
    header_left: Element<'a, Message>,
    idle_trailing: Element<'a, Message>,
    body: Element<'a, Message>,
    active_trailing: Option<Element<'a, Message>>,
    padding: Padding,
    min_header_height: f32,
    pin_actions: bool,
}

impl<'a, Message> CardContent<'a, Message> {
    fn show_actions(&self, state: &CardState) -> bool {
        self.active_trailing.is_some() && (self.pin_actions || state.hovered)
    }
}

impl<Message> Widget<Message, Theme, Renderer> for CardContent<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<CardState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(CardState::default())
    }

    fn children(&self) -> Vec<Tree> {
        let mut children = Vec::with_capacity(if self.active_trailing.is_some() { 4 } else { 3 });
        children.push(Tree::new(&self.header_left));
        children.push(Tree::new(&self.idle_trailing));
        children.push(Tree::new(&self.body));
        if let Some(active_trailing) = &self.active_trailing {
            children.push(Tree::new(active_trailing));
        }
        children
    }

    fn diff(&self, tree: &mut Tree) {
        if let Some(active_trailing) = &self.active_trailing {
            tree.diff_children(&[
                &self.header_left,
                &self.idle_trailing,
                &self.body,
                active_trailing,
            ]);
        } else {
            tree.diff_children(&[&self.header_left, &self.idle_trailing, &self.body]);
        }
    }

    fn size(&self) -> Size<Length> {
        Size::new(Fill, Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let show_actions = self.show_actions(tree.state.downcast_ref::<CardState>());
        let inner = limits.width(Fill).shrink(self.padding);
        let content_width = inner.max().width.max(0.0);

        let [header_tree, idle_tree, body_tree, active_rest @ ..] = tree.children.as_mut_slice()
        else {
            return layout::Node::new(Size::ZERO);
        };

        let trailing_limits =
            layout::Limits::new(Size::ZERO, Size::new(content_width, f32::INFINITY));

        let (mut idle_node, mut active_node, trailing_size) = if show_actions
            && let (Some(active), Some(active_tree)) =
                (&mut self.active_trailing, active_rest.first_mut())
        {
            let node = active
                .as_widget_mut()
                .layout(active_tree, renderer, &trailing_limits);
            let size = node.size();
            (layout::Node::new(Size::ZERO), Some(node), size)
        } else {
            let node =
                self.idle_trailing
                    .as_widget_mut()
                    .layout(idle_tree, renderer, &trailing_limits);
            let size = node.size();
            let inactive = self
                .active_trailing
                .as_ref()
                .map(|_| layout::Node::new(Size::ZERO));
            (node, inactive, size)
        };

        let left_width = (content_width - trailing_size.width - HEADER_GAP).max(0.0);
        let left_limits = layout::Limits::new(
            Size::new(left_width, 0.0),
            Size::new(left_width, f32::INFINITY),
        );
        let mut header_node =
            self.header_left
                .as_widget_mut()
                .layout(header_tree, renderer, &left_limits);

        let header_height = header_node
            .size()
            .height
            .max(trailing_size.height)
            .max(self.min_header_height);

        let header_y = self.padding.top + (header_height - header_node.size().height) * 0.5;
        header_node.move_to_mut(Point::new(self.padding.left, header_y));

        let trailing_x = self.padding.left + (content_width - trailing_size.width).max(0.0);
        let trailing_y = self.padding.top + (header_height - trailing_size.height) * 0.5;
        if show_actions {
            if let Some(node) = &mut active_node {
                node.move_to_mut(Point::new(trailing_x, trailing_y));
            }
        } else {
            idle_node.move_to_mut(Point::new(trailing_x, trailing_y));
        }

        let body_limits = layout::Limits::new(
            Size::new(content_width, 0.0),
            Size::new(content_width, f32::INFINITY),
        );
        let mut body_node = self
            .body
            .as_widget_mut()
            .layout(body_tree, renderer, &body_limits);
        body_node.move_to_mut(Point::new(
            self.padding.left,
            self.padding.top + header_height + TITLE_TOP_GAP,
        ));

        let total_height = self.padding.top
            + header_height
            + TITLE_TOP_GAP
            + body_node.size().height
            + self.padding.bottom;
        let total = limits.resolve(
            Fill,
            Shrink,
            Size::new(content_width + self.padding.x(), total_height),
        );

        let mut nodes = Vec::with_capacity(if active_node.is_some() { 4 } else { 3 });
        nodes.push(header_node);
        nodes.push(idle_node);
        nodes.push(body_node);
        if let Some(node) = active_node {
            nodes.push(node);
        }

        layout::Node::with_children(total, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let show_actions = self.show_actions(tree.state.downcast_ref::<CardState>());
        operation.traverse(&mut |operation| {
            let mut layouts = layout.children();
            let (Some(header_layout), Some(idle_layout), Some(body_layout)) =
                (layouts.next(), layouts.next(), layouts.next())
            else {
                return;
            };
            let active_layout = layouts.next();
            let [header_tree, idle_tree, body_tree, active_rest @ ..] =
                tree.children.as_mut_slice()
            else {
                return;
            };
            self.header_left.as_widget_mut().operate(
                header_tree,
                header_layout,
                renderer,
                operation,
            );
            if show_actions
                && let (Some(active), Some(active_layout), Some(active_tree)) = (
                    &mut self.active_trailing,
                    active_layout,
                    active_rest.first_mut(),
                )
            {
                active
                    .as_widget_mut()
                    .operate(active_tree, active_layout, renderer, operation);
            } else {
                self.idle_trailing.as_widget_mut().operate(
                    idle_tree,
                    idle_layout,
                    renderer,
                    operation,
                );
            }
            self.body
                .as_widget_mut()
                .operate(body_tree, body_layout, renderer, operation);
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let show_actions = self.show_actions(tree.state.downcast_ref::<CardState>());
        let mut layouts = layout.children();
        let (Some(header_layout), Some(idle_layout), Some(body_layout)) =
            (layouts.next(), layouts.next(), layouts.next())
        else {
            return;
        };
        let active_layout = layouts.next();
        let [header_tree, idle_tree, body_tree, active_rest @ ..] = tree.children.as_mut_slice()
        else {
            return;
        };

        if show_actions
            && let (Some(active), Some(active_layout), Some(active_tree)) = (
                &mut self.active_trailing,
                active_layout,
                active_rest.first_mut(),
            )
        {
            active.as_widget_mut().update(
                active_tree,
                event,
                active_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        } else {
            self.idle_trailing.as_widget_mut().update(
                idle_tree,
                event,
                idle_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }

        self.header_left.as_widget_mut().update(
            header_tree,
            event,
            header_layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        self.body.as_widget_mut().update(
            body_tree,
            event,
            body_layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );

        let hovered = match event {
            Event::Mouse(mouse::Event::CursorLeft) => false,
            _ => layout
                .bounds()
                .intersection(viewport)
                .is_some_and(|visible| cursor.is_over(visible)),
        };

        let state = tree.state.downcast_mut::<CardState>();
        if state.hovered != hovered {
            let was_showing = self.show_actions(state);
            state.hovered = hovered;
            if self.show_actions(state) != was_showing {
                shell.invalidate_layout();
                shell.request_redraw();
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let show_actions = self.show_actions(tree.state.downcast_ref::<CardState>());
        let mut layouts = layout.children();
        let (Some(header_layout), Some(idle_layout), Some(body_layout)) =
            (layouts.next(), layouts.next(), layouts.next())
        else {
            return mouse::Interaction::None;
        };
        let active_layout = layouts.next();

        if show_actions
            && let (Some(active), Some(active_layout), Some(active_tree)) =
                (&self.active_trailing, active_layout, tree.children.get(3))
        {
            let interaction = active.as_widget().mouse_interaction(
                active_tree,
                active_layout,
                cursor,
                viewport,
                renderer,
            );
            if interaction != mouse::Interaction::None {
                return interaction;
            }
        } else if let Some(idle_tree) = tree.children.get(1) {
            let interaction = self.idle_trailing.as_widget().mouse_interaction(
                idle_tree,
                idle_layout,
                cursor,
                viewport,
                renderer,
            );
            if interaction != mouse::Interaction::None {
                return interaction;
            }
        }

        if let Some(header_tree) = tree.children.first() {
            let interaction = self.header_left.as_widget().mouse_interaction(
                header_tree,
                header_layout,
                cursor,
                viewport,
                renderer,
            );
            if interaction != mouse::Interaction::None {
                return interaction;
            }
        }

        if let Some(body_tree) = tree.children.get(2) {
            return self.body.as_widget().mouse_interaction(
                body_tree,
                body_layout,
                cursor,
                viewport,
                renderer,
            );
        }
        mouse::Interaction::None
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let show_actions = self.show_actions(tree.state.downcast_ref::<CardState>());
        let mut layouts = layout.children();
        let (Some(header_layout), Some(idle_layout), Some(body_layout)) =
            (layouts.next(), layouts.next(), layouts.next())
        else {
            return;
        };
        let active_layout = layouts.next();

        if let Some(header_tree) = tree.children.first() {
            self.header_left.as_widget().draw(
                header_tree,
                renderer,
                theme,
                style,
                header_layout,
                cursor,
                viewport,
            );
        }

        if show_actions
            && let (Some(active), Some(active_layout), Some(active_tree)) =
                (&self.active_trailing, active_layout, tree.children.get(3))
            && active_layout.bounds().width > 0.0
        {
            active.as_widget().draw(
                active_tree,
                renderer,
                theme,
                style,
                active_layout,
                cursor,
                viewport,
            );
        } else if let Some(idle_tree) = tree.children.get(1)
            && idle_layout.bounds().width > 0.0
        {
            self.idle_trailing.as_widget().draw(
                idle_tree,
                renderer,
                theme,
                style,
                idle_layout,
                cursor,
                viewport,
            );
        }

        if let Some(body_tree) = tree.children.get(2) {
            self.body.as_widget().draw(
                body_tree,
                renderer,
                theme,
                style,
                body_layout,
                cursor,
                viewport,
            );
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let show_actions = self.show_actions(tree.state.downcast_ref::<CardState>());
        let mut layouts = layout.children();
        let (Some(header_layout), Some(idle_layout), Some(body_layout)) =
            (layouts.next(), layouts.next(), layouts.next())
        else {
            return None;
        };
        let active_layout = layouts.next();
        let [header_tree, idle_tree, body_tree, active_rest @ ..] = tree.children.as_mut_slice()
        else {
            return None;
        };

        let mut overlays = Vec::new();
        if let Some(element) = self.header_left.as_widget_mut().overlay(
            header_tree,
            header_layout,
            renderer,
            viewport,
            translation,
        ) {
            overlays.push(element);
        }
        if show_actions
            && let (Some(active), Some(active_layout), Some(active_tree)) = (
                &mut self.active_trailing,
                active_layout,
                active_rest.first_mut(),
            )
            && let Some(element) = active.as_widget_mut().overlay(
                active_tree,
                active_layout,
                renderer,
                viewport,
                translation,
            )
        {
            overlays.push(element);
        } else if !show_actions
            && let Some(element) = self.idle_trailing.as_widget_mut().overlay(
                idle_tree,
                idle_layout,
                renderer,
                viewport,
                translation,
            )
        {
            overlays.push(element);
        }
        if let Some(element) = self.body.as_widget_mut().overlay(
            body_tree,
            body_layout,
            renderer,
            viewport,
            translation,
        ) {
            overlays.push(element);
        }

        (!overlays.is_empty()).then(|| overlay::Group::with_children(overlays).overlay())
    }
}

pub(super) struct RowState {
    pub(super) menu_open: bool,
    pub(super) snooze_open: bool,
    pub(super) menu_progress: f32,
}

pub(super) fn view<'a>(
    entry: &super::list::Entry<'a>,
    context: &View<'a>,
    now: OffsetDateTime,
    row_state: RowState,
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
    let is_busy = working.is_some() || regenerating || entry.request.is_some();
    let section = entry.section;
    let settled = section == ThreadSection::Settled || thread.metadata.settled_at.is_some();
    let archived = section == ThreadSection::Archived;

    // Line 1: deterministic colored project badge + project directory + trailing timestamp/actions
    let directory = project
        .root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&project.title);

    let header_left = row![
        style::project_icon(&project.title),
        ellipsized_label(directory, style::text_xs(), style::ui_font(), cs.muted),
    ]
    .align_y(Center)
    .spacing(HEADER_GAP)
    .width(Fill)
    .into();

    let has_shortcut = shortcut.is_some();
    let idle_trailing: Element<'a, Message> = match shortcut {
        Some(label) => shortcut_badge(label),
        None => {
            let (hint, color, dot) = match entry.request {
                Some(RequestKind::Approval) => {
                    let color = if cs.dark {
                        cs.warning
                    } else {
                        iced::color!(0x92400e).scale_alpha(cs.opacity)
                    };
                    (
                        wt.pending_approval.to_owned(),
                        color,
                        Some(status_dot(cs.warning)),
                    )
                }
                Some(RequestKind::Input) => {
                    let indigo = if cs.dark {
                        iced::color!(0xa5b4fc)
                    } else {
                        iced::color!(0x4338ca)
                    };
                    let color = indigo.scale_alpha(cs.opacity);
                    (wt.awaiting_input.to_owned(), color, Some(status_dot(color)))
                }
                None if is_busy => {
                    let hint = match working {
                        Some(started) if !regenerating => {
                            let duration =
                                locale.relative_elapsed((now - started).whole_seconds(), true);
                            locale.working_elapsed(&duration)
                        }
                        _ => wt.regenerating_title.to_owned(),
                    };
                    (
                        hint,
                        cs.accent,
                        Some(motion::breathing_dot(cs.accent, 5.0).halo(true).into()),
                    )
                }
                None => (
                    locale.relative_elapsed((now - thread.activity_at(now)).whole_seconds(), false),
                    cs.muted,
                    thread.metadata.unread.then(|| status_dot(cs.accent)),
                ),
            };
            let stamp = style::ui_text(hint)
                .size(style::text_xs())
                .wrapping(text::Wrapping::None)
                .color(color);
            row![dot, stamp].align_y(Center).spacing(4).into()
        }
    };

    let active_trailing = (!archived && !has_shortcut).then(|| {
        let snooze_blocked = active
            .is_some_and(|run| run.status == RunStatus::Starting || !run.approvals.is_empty());
        let snooze_button: Option<Element<'a, Message>> = if section == ThreadSection::Snoozed {
            Some(inline_action_button(
                lucide::CLOCK.sized(style::scaled(style::rem(0.75))).into(),
                wt.menu_wake_thread,
                false,
                cs,
                Message::Menu(menu::Message::Mutate {
                    thread_id: thread.id.clone(),
                    mutation: ThreadMutation::Wake,
                }),
            ))
        } else if !snooze_blocked {
            let trigger = inline_action_button(
                lucide::CLOCK.sized(style::scaled(style::rem(0.75))).into(),
                wt.menu_snooze,
                row_state.snooze_open,
                cs,
                menu::open(&thread.id, &project.id, menu::Origin::Snooze),
            );
            let snooze_menu = row_state
                .snooze_open
                .then(|| menu::snooze_actions(&thread.id, now));
            Some(menu::dropdown(
                trigger,
                &thread.id,
                snooze_menu,
                menu::Origin::Snooze,
                row_state.menu_progress,
            ))
        } else {
            None
        };

        let action_icon_size = style::scaled(style::rem(0.875));
        let (settle_icon, settle_text, settle_tip, settle_mutation) = if settled {
            (
                lucide::ROTATE_CCW.sized(action_icon_size),
                wt.quick_activate,
                wt.menu_activate_thread,
                ThreadMutation::Activate,
            )
        } else {
            (
                lucide::CHECK.sized(action_icon_size),
                wt.quick_settle,
                wt.menu_settle_thread,
                ThreadMutation::Settle,
            )
        };
        let settle_button = inline_action_button(
            row![
                settle_icon,
                style::ui_text(settle_text)
                    .size(style::text_xs())
                    .wrapping(text::Wrapping::None),
            ]
            .align_y(Center)
            .spacing(style::rem(0.25))
            .into(),
            settle_tip,
            false,
            cs,
            Message::Menu(menu::Message::Mutate {
                thread_id: thread.id.clone(),
                mutation: settle_mutation,
            }),
        );

        row![snooze_button, settle_button]
            .align_y(Center)
            .spacing(1)
            .into()
    });

    // Line 2: full-width ellipsized thread title (+ optional full-width search snippet)
    let title = thread_title(&thread.title, cs.text, thread.metadata.unread);

    // Line 3: hostname / environment + provider icon
    let environment_name = context
        .environment
        .map(|identity| identity.name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or(wt.local);
    let environment_icon = if context.is_remote {
        lucide::SERVER
    } else {
        lucide::MONITOR
    };
    let provider = active.map_or(&thread.model, |run| &run.model);
    let footer_line = row![
        environment_icon
            .sized(style::scaled(style::rem(0.875)))
            .color(cs.muted),
        ellipsized_label(
            environment_name,
            style::text_xs(),
            style::ui_font(),
            cs.muted
        ),
        provider_icon(&provider.instance_id, cs),
    ]
    .align_y(Center)
    .spacing(HEADER_GAP)
    .width(Fill);

    let body = column![
        title,
        entry.hit.as_ref().map(|h| {
            ellipsized_label(&h.snippet, style::text_xs(), style::ui_font(), cs.muted)
        }),
        footer_line,
    ]
    .spacing(META_TOP_GAP)
    .width(Fill)
    .into();

    let content = Element::new(CardContent {
        header_left,
        idle_trailing,
        body,
        active_trailing,
        padding: CARD_PADDING,
        min_header_height: style::scaled(style::rem(1.25)),
        pin_actions: (selected && !is_busy) || row_state.menu_open || row_state.snooze_open,
    });

    container(pressable(
        content,
        selected,
        row_state.menu_open,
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
    context: &View<'a>,
    menu_open: bool,
    shortcut: Option<String>,
    cs: Colors,
) -> Element<'a, Message> {
    let wt = i18n::workbench();
    let directory = project
        .root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&project.title);
    let header_left = row![
        style::project_icon(&project.title),
        ellipsized_label(directory, style::text_xs(), style::ui_font(), cs.muted),
    ]
    .align_y(Center)
    .spacing(HEADER_GAP)
    .width(Fill)
    .into();

    let idle_trailing: Element<'a, Message> = match shortcut {
        Some(label) => shortcut_badge(label),
        None => style::ui_text(wt.unsent_draft)
            .size(style::text_xs())
            .color(cs.muted)
            .wrapping(text::Wrapping::None)
            .into(),
    };

    let environment_name = context
        .environment
        .map(|identity| identity.name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or(wt.local);
    let footer_line = row![
        lucide::SQUARE_PEN
            .sized(style::scaled(style::rem(0.875)))
            .color(cs.muted),
        ellipsized_label(
            environment_name,
            style::text_xs(),
            style::ui_font(),
            cs.muted
        ),
    ]
    .align_y(Center)
    .spacing(HEADER_GAP)
    .width(Fill);

    let body = column![thread_title(&draft.preview, cs.text, false), footer_line]
        .spacing(META_TOP_GAP)
        .width(Fill)
        .into();

    let content = Element::new(CardContent {
        header_left,
        idle_trailing,
        body,
        active_trailing: None,
        padding: CARD_PADDING,
        min_header_height: style::scaled(style::rem(1.25)),
        pin_actions: false,
    });

    pressable(
        content,
        draft.active,
        menu_open,
        cs,
        Message::Project(project.id.clone()),
    )
}

fn inline_action_button<'a>(
    content: Element<'a, Message>,
    label: &'a str,
    active: bool,
    cs: Colors,
    message: Message,
) -> Element<'a, Message> {
    let dark = style::is_dark(cs.sidebar);
    let hover_bg = if dark {
        cs.text.scale_alpha(0.09)
    } else {
        cs.text.scale_alpha(0.06)
    };
    let pressed_bg = if dark {
        cs.text.scale_alpha(0.15)
    } else {
        cs.text.scale_alpha(0.11)
    };
    tooltip(
        ice_ui::blur_pointer_focus(
            Pressable::new(content)
                .padding([1.0, style::rem(0.375)])
                .focusable(false)
                .style(move |_theme, status| {
                    let (background, text_color) = match status {
                        Status::Pressed => (Some(pressed_bg), cs.text),
                        Status::Hovered => (Some(hover_bg), cs.text),
                        _ if active => (Some(hover_bg), cs.text),
                        _ => (None, cs.muted),
                    };
                    button::Style {
                        background: background.map(Into::into),
                        text_color,
                        border: border::rounded(Radius::SM),
                        ..Default::default()
                    }
                })
                .on_press(message),
        ),
        label,
    )
    .side(Side::Top)
    .into()
}

fn shortcut_badge(label: String) -> Element<'static, Message> {
    container(
        style::ui_text(label)
            .size(style::text_xs())
            .wrapping(text::Wrapping::None),
    )
    .center_y(style::scaled(style::rem(1.0)))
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
    ice_ui::blur_pointer_focus(
        Pressable::new(content)
            .width(Fill)
            .padding(0)
            .focusable(true)
            .style(move |_theme, status| {
                let mut base = button::Style {
                    text_color: cs.text,
                    border: border::rounded(CARD_RADIUS),
                    ..Default::default()
                };
                if selected {
                    base.background = Some(cs.selected.into());
                } else if matches!(status, Status::Hovered) {
                    base.background = Some(cs.hover.into());
                } else if matches!(status, Status::Pressed) {
                    base.background = Some(cs.selected.into());
                }
                if menu_open || status == Status::Pressed {
                    base.background = Some(cs.selected.into());
                    let opacity = if status == Status::Pressed {
                        0.75
                    } else {
                        0.48
                    };
                    base.border = border::rounded(CARD_RADIUS)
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
                    radius: CARD_RADIUS.into(),
                })
            })
            .on_press(message),
    )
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
    let size = style::scaled(style::rem(0.875)).round().max(10.0) as u32;
    brand::provider_icon(driver, cs.muted, size)
}
