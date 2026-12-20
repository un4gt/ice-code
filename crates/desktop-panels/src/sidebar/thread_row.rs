use ice::orchestration::{Project, RunStatus, ThreadMutation, ThreadSection};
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
    active_overlay_open: bool,
    showing_actions: bool,
}

/// Three-line sidebar thread card content that swaps the top-right metadata slot
/// between idle timestamp/status and inline quick actions (`Snooze`, `Settle`)
/// on hover or when pinned, with zero vertical layout shift.
struct CardContent<'a, Message> {
    drag_source: Option<(&'a std::cell::Cell<Option<String>>, &'a str)>,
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
        self.active_trailing.is_some()
            && (self.pin_actions || state.hovered || state.active_overlay_open)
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
        tree.state.downcast_mut::<CardState>().showing_actions = show_actions;
        let inner = limits.width(Fill).shrink(self.padding);
        let content_width = inner.max().width.max(0.0);

        let [header_tree, idle_tree, body_tree, active_rest @ ..] = tree.children.as_mut_slice()
        else {
            return layout::Node::new(Size::ZERO);
        };

        let trailing_limits =
            layout::Limits::new(Size::ZERO, Size::new(content_width, f32::INFINITY));

        let mut idle_node =
            self.idle_trailing
                .as_widget_mut()
                .layout(idle_tree, renderer, &trailing_limits);
        let mut active_node = self
            .active_trailing
            .as_mut()
            .zip(active_rest.first_mut())
            .map(|(active, active_tree)| {
                active
                    .as_widget_mut()
                    .layout(active_tree, renderer, &trailing_limits)
            });

        let active_height = active_node.as_ref().map_or(0.0, |node| node.size().height);
        let trailing_size = if show_actions {
            active_node
                .as_ref()
                .map_or_else(|| idle_node.size(), layout::Node::size)
        } else {
            idle_node.size()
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
            .max(idle_node.size().height)
            .max(active_height)
            .max(self.min_header_height);

        let header_y = self.padding.top + (header_height - header_node.size().height) * 0.5;
        header_node.move_to_mut(Point::new(self.padding.left, header_y));

        let idle_x = self.padding.left + (content_width - idle_node.size().width).max(0.0);
        let idle_y = self.padding.top + (header_height - idle_node.size().height) * 0.5;
        idle_node.move_to_mut(Point::new(idle_x, idle_y));

        if let Some(node) = &mut active_node {
            let active_x = self.padding.left + (content_width - node.size().width).max(0.0);
            let active_y = self.padding.top + (header_height - node.size().height) * 0.5;
            node.move_to_mut(Point::new(active_x, active_y));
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

        // Test the row after its quick actions, in the scrollable's coordinates.
        if hovered
            && !shell.is_event_captured()
            && matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            )
            && let Some((pressed, id)) = self.drag_source
        {
            pressed.set(Some(id.to_owned()));
        }
        let state = tree.state.downcast_mut::<CardState>();
        state.hovered = hovered;
        let now_showing = self.show_actions(state);
        if state.showing_actions != now_showing {
            state.showing_actions = now_showing;
            shell.invalidate_layout();
            shell.request_redraw();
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
        let mut active_overlay_open = false;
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
            active_overlay_open = true;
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
        tree.state.downcast_mut::<CardState>().active_overlay_open = active_overlay_open;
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

    // Line 1: project badge + project directory + trailing timestamp/actions
    let directory = project
        .root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&project.title);

    let header_left = row![
        context.project_icon(project),
        ellipsized_label(
            directory,
            style::text_xs(),
            style::ui_font(),
            cs.sidebar_muted
        ),
    ]
    .align_y(Center)
    .spacing(HEADER_GAP)
    .width(Fill)
    .into();

    let has_shortcut = shortcut.is_some();
    let idle_trailing: Element<'a, Message> = match shortcut {
        Some(label) => shortcut_badge(label),
        None => {
            let (hint, color, dot) = match &entry.request {
                Some(RequestKind::Input) => {
                    let indigo = if cs.dark {
                        iced::color!(0xa5b4fc)
                    } else {
                        iced::color!(0x4338ca)
                    };
                    let color = indigo.scale_alpha(cs.opacity);
                    (wt.awaiting_input.to_owned(), color, Some(status_dot(color)))
                }
                Some(request) => {
                    let color = if cs.dark {
                        cs.warning
                    } else {
                        iced::color!(0x92400e).scale_alpha(cs.opacity)
                    };
                    let label = match request {
                        RequestKind::SubagentApproval(_) => wt.subagent_approval,
                        RequestKind::SideChatApproval => wt.side_chat_approval,
                        _ => wt.pending_approval,
                    };
                    (label.to_owned(), color, Some(status_dot(cs.warning)))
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
                    cs.sidebar_muted,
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
                lucide::ALARM_CLOCK_OFF
                    .sized(style::scaled(style::rem(0.75)))
                    .into(),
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
                lucide::ALARM_CLOCK
                    .sized(style::scaled(style::rem(0.75)))
                    .into(),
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
                lucide::UNDO_2.sized(action_icon_size),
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
    let title = thread_title(&thread.title, cs.sidebar_foreground, thread.metadata.unread);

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
    // Use the existing metadata line height without growing the thread card.
    let provider_size = (style::text_xs() * META_LINE_HEIGHT).round().max(10.0) as u32;
    let footer_line = row![
        environment_icon
            .sized(style::scaled(style::rem(0.875)))
            .color(cs.sidebar_muted),
        ellipsized_label(
            environment_name,
            style::text_xs(),
            style::ui_font(),
            cs.sidebar_muted
        ),
        brand::provider_icon_at_scale(
            brand::driver_for(&provider.instance_id, context.providers),
            cs.sidebar_foreground.scale_alpha(0.9),
            provider_size,
            context.window_scale_factor,
        ),
    ]
    .align_y(Center)
    .spacing(HEADER_GAP)
    .width(Fill);

    let body = column![
        title,
        entry.hit.as_ref().map(|h| {
            ellipsized_label(
                &h.snippet,
                style::text_xs(),
                style::ui_font(),
                cs.sidebar_muted,
            )
        }),
        footer_line,
    ]
    .spacing(META_TOP_GAP)
    .width(Fill)
    .into();

    let content = Element::new(CardContent {
        drag_source: Some((context.pressed_thread, &thread.id)),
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
        context.project_icon(project),
        ellipsized_label(
            directory,
            style::text_xs(),
            style::ui_font(),
            cs.sidebar_muted
        ),
    ]
    .align_y(Center)
    .spacing(HEADER_GAP)
    .width(Fill)
    .into();

    let idle_trailing: Element<'a, Message> = match shortcut {
        Some(label) => shortcut_badge(label),
        None => style::ui_text(wt.unsent_draft)
            .size(style::text_xs())
            .color(cs.sidebar_muted)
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
            .color(cs.sidebar_muted),
        ellipsized_label(
            environment_name,
            style::text_xs(),
            style::ui_font(),
            cs.sidebar_muted
        ),
    ]
    .align_y(Center)
    .spacing(HEADER_GAP)
    .width(Fill);

    let body = column![
        thread_title(&draft.preview, cs.sidebar_foreground, false),
        footer_line
    ]
    .spacing(META_TOP_GAP)
    .width(Fill)
    .into();

    let content = Element::new(CardContent {
        drag_source: None,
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
                let dark = style::is_dark(cs.sidebar);
                let mut base = button::Style {
                    text_color: cs.sidebar_foreground,
                    border: border::rounded(CARD_RADIUS),
                    ..Default::default()
                };
                if selected {
                    base.background = Some(cs.sidebar_row_active.into());
                    if !dark {
                        base.border = border::rounded(CARD_RADIUS)
                            .width(1)
                            .color(cs.sidebar_border.scale_alpha(0.70));
                        let active_luma = cs.sidebar_row_active.r * 0.2126
                            + cs.sidebar_row_active.g * 0.7152
                            + cs.sidebar_row_active.b * 0.0722;
                        let sidebar_luma =
                            cs.sidebar.r * 0.2126 + cs.sidebar.g * 0.7152 + cs.sidebar.b * 0.0722;
                        if active_luma > sidebar_luma + 0.01 {
                            base.shadow =
                                style::shadow_alpha(style::ShadowLevel::Subtle, false, cs.opacity);
                        }
                    }
                } else if matches!(status, Status::Hovered) {
                    base.background = Some(cs.sidebar_row_hover.into());
                } else if matches!(status, Status::Pressed) {
                    base.background = Some(cs.sidebar_row_selected.into());
                }
                if menu_open || status == Status::Pressed {
                    base.background = Some(if selected {
                        cs.sidebar_row_active.into()
                    } else {
                        cs.sidebar_row_selected.into()
                    });
                    let opacity = if status == Status::Pressed {
                        0.75
                    } else {
                        0.48
                    };
                    base.border = border::rounded(CARD_RADIUS)
                        .width(1)
                        .color(cs.focus.scale_alpha(opacity));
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

#[cfg(test)]
mod tests {
    use iced::{
        Event, Font, Padding, Pixels, Point, Rectangle, Renderer, Size,
        advanced::{
            Shell, clipboard,
            layout::{Layout, Limits},
            mouse,
            renderer::Headless,
            widget::Tree,
        },
        widget::Space,
    };

    use super::{CardContent, CardState, Element};

    fn make_card() -> Element<'static, ()> {
        Element::new(CardContent {
            drag_source: None,
            header_left: Space::new().width(80.0).height(14.0).into(),
            idle_trailing: Space::new().width(24.0).height(14.0).into(),
            body: Space::new().width(160.0).height(32.0).into(),
            active_trailing: Some(Space::new().width(64.0).height(26.0).into()),
            padding: Padding::new(8.0),
            min_header_height: 16.0,
            pin_actions: false,
        })
    }

    fn layout_card(
        card: &mut Element<'_, ()>,
        tree: &mut Tree,
        renderer: &Renderer,
        viewport: Size,
    ) -> iced::advanced::layout::Node {
        tree.diff(card.as_widget());
        card.as_widget_mut()
            .layout(tree, renderer, &Limits::new(Size::ZERO, viewport))
    }

    fn update_card(
        card: &mut Element<'_, ()>,
        tree: &mut Tree,
        node: &iced::advanced::layout::Node,
        renderer: &Renderer,
        viewport: Size,
        event: Event,
        cursor: mouse::Cursor,
    ) -> bool {
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        card.as_widget_mut().update(
            tree,
            &event,
            Layout::new(node),
            cursor,
            renderer,
            &mut clipboard::Null,
            &mut shell,
            &Rectangle::with_size(viewport),
        );
        shell.is_layout_invalid()
    }

    #[tokio::test]
    async fn card_content_preserves_height_and_keeps_actions_while_overlay_open()
    -> Result<(), Box<dyn std::error::Error>> {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(14.0), Some("tiny-skia"))
            .await
            .ok_or("tiny-skia renderer")?;
        let viewport = Size::new(260.0, 120.0);
        let mut card = make_card();
        let mut tree = Tree::empty();

        // Idle layout reserves space for the taller active_trailing slot.
        let mut node = layout_card(&mut card, &mut tree, &renderer, viewport);
        let idle_size = node.size();
        let outside = Point::new(250.0, 110.0);
        assert!(!update_card(
            &mut card,
            &mut tree,
            &node,
            &renderer,
            viewport,
            Event::Mouse(mouse::Event::CursorMoved { position: outside }),
            mouse::Cursor::Available(outside),
        ));

        // Hovering switches to active_trailing without changing card height.
        let inside = Point::new(40.0, 20.0);
        assert!(update_card(
            &mut card,
            &mut tree,
            &node,
            &renderer,
            viewport,
            Event::Mouse(mouse::Event::CursorMoved { position: inside }),
            mouse::Cursor::Available(inside),
        ));
        node = layout_card(&mut card, &mut tree, &renderer, viewport);
        let hovered_size = node.size();
        assert!(
            (hovered_size.height - idle_size.height).abs() < 1e-3,
            "card height shifted on hover: idle={} hovered={}",
            idle_size.height,
            hovered_size.height
        );
        assert!(!update_card(
            &mut card,
            &mut tree,
            &node,
            &renderer,
            viewport,
            Event::Mouse(mouse::Event::CursorMoved { position: inside }),
            mouse::Cursor::Available(inside),
        ));

        // While an active_trailing overlay (e.g. tooltip) intercepts the cursor
        // and hides base_cursor, actions stay visible without bouncing layout.
        tree.state.downcast_mut::<CardState>().active_overlay_open = true;
        assert!(
            !update_card(
                &mut card,
                &mut tree,
                &node,
                &renderer,
                viewport,
                Event::Mouse(mouse::Event::CursorMoved { position: inside }),
                mouse::Cursor::Unavailable,
            ),
            "open active overlay must not trigger layout invalidation bounce"
        );

        // Once the overlay closes while cursor is outside, layout invalidates once and settles.
        tree.state.downcast_mut::<CardState>().active_overlay_open = false;
        assert!(update_card(
            &mut card,
            &mut tree,
            &node,
            &renderer,
            viewport,
            Event::Mouse(mouse::Event::CursorMoved { position: outside }),
            mouse::Cursor::Available(outside),
        ));
        node = layout_card(&mut card, &mut tree, &renderer, viewport);
        assert!(!update_card(
            &mut card,
            &mut tree,
            &node,
            &renderer,
            viewport,
            Event::Mouse(mouse::Event::CursorMoved { position: outside }),
            mouse::Cursor::Available(outside),
        ));
        Ok(())
    }
}
