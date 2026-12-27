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

const CARD_RADIUS: f32 = style::rem(0.5);
const CARD_PADDING: Padding = Padding {
    top: style::rem(0.5625),
    right: style::rem(0.625),
    bottom: style::rem(0.5625),
    left: style::rem(0.625),
};
const ITEM_GAP: f32 = style::rem(0.375);
const LINE_GAP: f32 = style::rem(0.1875);
const ACTION_ICON_SIZE: f32 = style::rem(0.9375);
const COMPACT_ACTION_PADDING_X: f32 = 2.5;
const COMPACT_ACTION_INSET: f32 = 3.0;
const ACTION_GAP: f32 = 1.0;
const TITLE_LINE_HEIGHT: f32 = 1.25 / 0.875;
const META_LINE_HEIGHT: f32 = 1.0 / 0.75;

type Shaped = <Renderer as TextRenderer>::Paragraph;

struct EllipsizedText {
    value: String,
    color: Color,
    size: f32,
    line_height: advanced_text::LineHeight,
    font: Font,
    // A capped label takes its natural width and leaves the rest to Fill siblings.
    max_share: Option<f32>,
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
        Size::new(
            if self.max_share.is_some() {
                Shrink
            } else {
                Fill
            },
            Shrink,
        )
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<EllipsizedState>();
        let width = limits.max().width * self.max_share.unwrap_or(1.0);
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
        let mut size = state.full.min_bounds();
        if self.max_share.is_some() {
            // Fit the displayed ellipsis too, so the right edge stays flush.
            size.width = state
                .shortened
                .as_ref()
                .unwrap_or(state.full.raw())
                .min_width();
            layout::Node::new(limits.resolve(Shrink, Shrink, size))
        } else {
            layout::Node::new(limits.resolve(Fill, Shrink, size))
        }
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

fn metadata_label(value: &str, color: Color, max_share: Option<f32>) -> Element<'static, Message> {
    Element::new(EllipsizedText {
        value: value.split_whitespace().collect::<Vec<_>>().join(" "),
        color,
        size: style::text_xs(),
        line_height: advanced_text::LineHeight::Relative(META_LINE_HEIGHT),
        font: style::ui_font(),
        max_share,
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
                style::ui_font_semibold()
            } else {
                style::ui_font()
            },
            max_share: None,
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

/// The heading keeps its full width while hover actions replace the provider
/// icon on the project line. Reserve the taller slot even while it is hidden.
struct CardContent<'a, Message> {
    drag_source: Option<(&'a std::cell::Cell<Option<String>>, &'a str)>,
    metadata: Element<'a, Message>,
    idle_trailing: Element<'a, Message>,
    heading: Element<'a, Message>,
    active_trailing: Option<Element<'a, Message>>,
    padding: Padding,
    min_meta_height: f32,
    has_environment: bool,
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
        children.push(Tree::new(&self.metadata));
        children.push(Tree::new(&self.idle_trailing));
        children.push(Tree::new(&self.heading));
        if let Some(active_trailing) = &self.active_trailing {
            children.push(Tree::new(active_trailing));
        }
        children
    }

    fn diff(&self, tree: &mut Tree) {
        if let Some(active_trailing) = &self.active_trailing {
            tree.diff_children(&[
                &self.metadata,
                &self.idle_trailing,
                &self.heading,
                active_trailing,
            ]);
        } else {
            tree.diff_children(&[&self.metadata, &self.idle_trailing, &self.heading]);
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

        let [meta_tree, idle_tree, heading_tree, active_rest @ ..] = tree.children.as_mut_slice()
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

        let idle_size = idle_node.size();
        let active_size = active_node.as_ref().map_or(idle_size, layout::Node::size);
        let (trailing_width, action_outset) = if self.has_environment {
            // Let the buttons use part of the card padding. Reserve both slots
            // regardless of hover, including drafts and rows with one action.
            let button = style::scaled(ACTION_ICON_SIZE + 2.0 * COMPACT_ACTION_PADDING_X);
            let outset = (self.padding.right - style::scaled(COMPACT_ACTION_INSET)).max(0.0);
            let pair = 2.0 * button + ACTION_GAP;
            let actions = pair.max(active_size.width) - outset;
            (actions.max(idle_size.width + ITEM_GAP), outset)
        } else {
            let visible = if show_actions { active_size } else { idle_size };
            (visible.width + ITEM_GAP, 0.0)
        };
        let left_width = (content_width - trailing_width).max(0.0);
        let left_limits = layout::Limits::new(
            Size::new(left_width, 0.0),
            Size::new(left_width, f32::INFINITY),
        );
        let mut meta_node = self
            .metadata
            .as_widget_mut()
            .layout(meta_tree, renderer, &left_limits);

        let meta_height = meta_node
            .size()
            .height
            .max(idle_size.height)
            .max(active_size.height)
            .max(self.min_meta_height);

        let mut heading_node = self.heading.as_widget_mut().layout(
            heading_tree,
            renderer,
            &trailing_limits.width(Fill),
        );
        heading_node.move_to_mut(Point::new(self.padding.left, self.padding.top));

        let meta_top = self.padding.top + heading_node.size().height + LINE_GAP;
        let center_y = |height: f32| meta_top + (meta_height - height) * 0.5;
        meta_node.move_to_mut(Point::new(
            self.padding.left,
            center_y(meta_node.size().height),
        ));

        let right_align = |node: &mut layout::Node, outset: f32| {
            let x = self.padding.left + (content_width + outset - node.size().width).max(0.0);
            node.move_to_mut(Point::new(x, center_y(node.size().height)));
        };
        right_align(&mut idle_node, 0.0);
        if let Some(node) = &mut active_node {
            right_align(node, action_outset);
        }

        let total_height = meta_top + meta_height + self.padding.bottom;
        let total = limits.resolve(
            Fill,
            Shrink,
            Size::new(content_width + self.padding.x(), total_height),
        );

        let mut nodes = Vec::with_capacity(if active_node.is_some() { 4 } else { 3 });
        nodes.push(meta_node);
        nodes.push(idle_node);
        nodes.push(heading_node);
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
            let (Some(meta_layout), Some(idle_layout), Some(heading_layout)) =
                (layouts.next(), layouts.next(), layouts.next())
            else {
                return;
            };
            let active_layout = layouts.next();
            let [meta_tree, idle_tree, heading_tree, active_rest @ ..] =
                tree.children.as_mut_slice()
            else {
                return;
            };
            self.metadata
                .as_widget_mut()
                .operate(meta_tree, meta_layout, renderer, operation);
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
            self.heading
                .as_widget_mut()
                .operate(heading_tree, heading_layout, renderer, operation);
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
        let (Some(meta_layout), Some(idle_layout), Some(heading_layout)) =
            (layouts.next(), layouts.next(), layouts.next())
        else {
            return;
        };
        let active_layout = layouts.next();
        let [meta_tree, idle_tree, heading_tree, active_rest @ ..] = tree.children.as_mut_slice()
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

        self.metadata.as_widget_mut().update(
            meta_tree,
            event,
            meta_layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        self.heading.as_widget_mut().update(
            heading_tree,
            event,
            heading_layout,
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
        let (Some(meta_layout), Some(idle_layout), Some(heading_layout)) =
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

        if let Some(meta_tree) = tree.children.first() {
            let interaction = self.metadata.as_widget().mouse_interaction(
                meta_tree,
                meta_layout,
                cursor,
                viewport,
                renderer,
            );
            if interaction != mouse::Interaction::None {
                return interaction;
            }
        }

        if let Some(heading_tree) = tree.children.get(2) {
            return self.heading.as_widget().mouse_interaction(
                heading_tree,
                heading_layout,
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
        let (Some(meta_layout), Some(idle_layout), Some(heading_layout)) =
            (layouts.next(), layouts.next(), layouts.next())
        else {
            return;
        };
        let active_layout = layouts.next();

        if let Some(meta_tree) = tree.children.first() {
            self.metadata.as_widget().draw(
                meta_tree,
                renderer,
                theme,
                style,
                meta_layout,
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

        if let Some(heading_tree) = tree.children.get(2) {
            self.heading.as_widget().draw(
                heading_tree,
                renderer,
                theme,
                style,
                heading_layout,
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
        let (Some(meta_layout), Some(idle_layout), Some(heading_layout)) =
            (layouts.next(), layouts.next(), layouts.next())
        else {
            return None;
        };
        let active_layout = layouts.next();
        let [meta_tree, idle_tree, heading_tree, active_rest @ ..] = tree.children.as_mut_slice()
        else {
            return None;
        };

        let mut overlays = Vec::new();
        if let Some(element) = self.metadata.as_widget_mut().overlay(
            meta_tree,
            meta_layout,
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
        if let Some(element) = self.heading.as_widget_mut().overlay(
            heading_tree,
            heading_layout,
            renderer,
            viewport,
            translation,
        ) {
            overlays.push(element);
        }

        (!overlays.is_empty()).then(|| overlay::Group::with_children(overlays).overlay())
    }
}

pub(super) struct Metadata {
    line: Element<'static, Message>,
    has_environment: bool,
}

impl View<'_> {
    pub(super) fn thread_metadata(
        &self,
        context: &View<'_>,
        project: &Project,
        cs: Colors,
    ) -> Metadata {
        let directory = project
            .root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&project.title);
        let environment = self.environments.as_ref().and_then(|overview| {
            let id = context.environment?.id;
            if overview.state.filter.is_some() || self.peers.is_empty() {
                return None;
            }
            // An offline peer can still have cached rows in All. Keep those identifiable.
            let item = overview.items.iter().find(|item| item.id == id)?;
            (!item.online
                || overview
                    .items
                    .iter()
                    .any(|other| other.id != id && other.online))
            .then_some(item)
        });
        let color = cs.sidebar_muted;
        let line = row![
            context.project_icon(project),
            metadata_label(directory, color, None)
        ]
        .align_y(Center)
        .spacing(ITEM_GAP)
        .width(Fill);
        let Some(item) = environment else {
            return Metadata {
                line: line.into(),
                has_environment: false,
            };
        };

        let line = line
            .push(item.glyph().sized(style::scaled(11.0)).color(color))
            .push(metadata_label(&item.name, color, Some(0.4)));
        Metadata {
            line: tooltip(line, format!("{directory} · {}", item.full_name())).into(),
            has_environment: true,
        }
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
    metadata: Metadata,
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
    let working = entry.working;
    let regenerating = context.regenerating.contains(&thread.id);
    let selected = context.thread == Some(thread.id.as_str());
    let section = entry.section;
    let settled = section == ThreadSection::Settled || thread.metadata.settled_at.is_some();
    let archived = section == ThreadSection::Archived;

    let has_shortcut = shortcut.is_some();
    let status: Element<'a, Message> = if let Some(label) = shortcut {
        shortcut_badge(label)
    } else if let Some(request) = &entry.request {
        let (label, color) = match request {
            RequestKind::Input => {
                let indigo = if cs.dark {
                    iced::color!(0xa5b4fc)
                } else {
                    iced::color!(0x4338ca)
                };
                (wt.awaiting_input, indigo.scale_alpha(cs.opacity))
            }
            request => {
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
                (label, color)
            }
        };
        let background = style::mix(color, cs.sidebar, if cs.dark { 0.18 } else { 0.10 });
        let badge = style::ui_text(label)
            .size(style::text_xs())
            .wrapping(text::Wrapping::None)
            .color(color);
        style::surface(badge, background, Radius::SM)
            .padding([1, 4])
            .into()
    } else {
        let (hint, color, dot) = if working.is_some() || regenerating {
            let hint = match working {
                Some(started) if !regenerating => {
                    let duration = locale.relative_elapsed((now - started).whole_seconds(), true);
                    locale.working_elapsed(&duration)
                }
                _ => wt.regenerating_title.to_owned(),
            };
            (
                hint,
                cs.accent,
                Some(motion::breathing_dot(cs.accent, 5.0).halo(true).into()),
            )
        } else {
            (
                locale.relative_elapsed((now - thread.activity_at(now)).whole_seconds(), false),
                cs.sidebar_muted,
                thread.metadata.unread.then(|| status_dot(cs.accent)),
            )
        };
        let stamp = style::ui_text(hint)
            .size(style::text_xs())
            .wrapping(text::Wrapping::None)
            .color(color);
        row![dot, stamp].align_y(Center).spacing(4).into()
    };

    let active_trailing = (!archived && !has_shortcut).then(|| {
        let action_icon_size = style::scaled(ACTION_ICON_SIZE);
        let padding_x = style::scaled(if metadata.has_environment {
            COMPACT_ACTION_PADDING_X
        } else {
            4.0
        });
        let snooze_blocked = active
            .is_some_and(|run| run.status == RunStatus::Starting || !run.approvals.is_empty());
        let snooze_button: Option<Element<'a, Message>> = if section == ThreadSection::Snoozed {
            Some(inline_action_button(
                lucide::ALARM_CLOCK_OFF.sized(action_icon_size).into(),
                wt.menu_wake_thread,
                false,
                padding_x,
                cs,
                Message::Menu(menu::Message::Mutate {
                    thread_id: thread.id.clone(),
                    mutation: ThreadMutation::Wake,
                }),
            ))
        } else if !snooze_blocked {
            let trigger = inline_action_button(
                lucide::ALARM_CLOCK.sized(action_icon_size).into(),
                wt.menu_snooze,
                row_state.snooze_open,
                padding_x,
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

        let (settle_icon, settle_tip, settle_mutation) = if settled {
            (
                lucide::UNDO_2,
                wt.menu_activate_thread,
                ThreadMutation::Activate,
            )
        } else {
            (lucide::CHECK, wt.menu_settle_thread, ThreadMutation::Settle)
        };
        let settle_button = inline_action_button(
            settle_icon.sized(action_icon_size).into(),
            settle_tip,
            false,
            padding_x,
            cs,
            Message::Menu(menu::Message::Mutate {
                thread_id: thread.id.clone(),
                mutation: settle_mutation,
            }),
        );

        row![
            snooze_button,
            container(settle_button).id(format!("thread-settle/{}", thread.id))
        ]
        .align_y(Center)
        .spacing(ACTION_GAP)
        .into()
    });

    let provider = active.map_or(&thread.model, |run| &run.model);
    let provider_size = (style::text_xs() * META_LINE_HEIGHT).round().max(10.0) as u32;
    let idle_trailing = brand::provider_icon_at_scale(
        brand::driver_for(&provider.instance_id, context.providers),
        cs.sidebar_foreground.scale_alpha(0.9),
        provider_size,
        context.window_scale_factor,
    );
    let title = thread_title(
        &thread.title,
        cs.sidebar_foreground,
        selected || thread.metadata.unread,
    );
    let heading = column![
        row![title, status]
            .spacing(ITEM_GAP)
            .align_y(Center)
            .width(Fill),
        entry
            .hit
            .as_ref()
            .map(|hit| metadata_label(&hit.snippet, cs.sidebar_muted, None)),
    ]
    .spacing(LINE_GAP)
    .width(Fill)
    .into();

    let content = Element::new(CardContent {
        drag_source: Some((context.pressed_thread, &thread.id)),
        metadata: metadata.line,
        has_environment: metadata.has_environment,
        idle_trailing,
        heading,
        active_trailing,
        padding: CARD_PADDING,
        min_meta_height: style::scaled(18.0),
        pin_actions: row_state.menu_open || row_state.snooze_open,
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
    metadata: Metadata,
    menu_open: bool,
    shortcut: Option<String>,
    cs: Colors,
) -> Element<'a, Message> {
    let wt = i18n::workbench();
    let status: Element<'a, Message> = match shortcut {
        Some(label) => shortcut_badge(label),
        None => style::ui_text(wt.unsent_draft)
            .size(style::text_xs())
            .color(cs.sidebar_muted)
            .wrapping(text::Wrapping::None)
            .into(),
    };

    let heading = row![
        thread_title(&draft.preview, cs.sidebar_foreground, draft.active),
        status
    ]
    .spacing(ITEM_GAP)
    .align_y(Center)
    .width(Fill)
    .into();

    let content = Element::new(CardContent {
        drag_source: None,
        metadata: metadata.line,
        has_environment: metadata.has_environment,
        idle_trailing: lucide::SQUARE_PEN
            .sized(style::scaled(style::rem(0.875)))
            .color(cs.sidebar_muted)
            .into(),
        heading,
        active_trailing: None,
        padding: CARD_PADDING,
        min_meta_height: style::scaled(18.0),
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
    padding_x: f32,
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
                .padding([style::scaled(3.0), padding_x])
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
            metadata: Space::new().width(80.0).height(14.0).into(),
            idle_trailing: Space::new().width(24.0).height(14.0).into(),
            heading: Space::new().width(160.0).height(32.0).into(),
            active_trailing: Some(Space::new().width(64.0).height(26.0).into()),
            padding: Padding::new(8.0),
            min_meta_height: 16.0,
            has_environment: false,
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
