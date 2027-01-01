//! Compact menu, dropdown menu, and context menu built on `shadcn-iced` primitives.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::time::Duration;
use iced::widget::{Row, container, text};
use iced::{
    Alignment, Background, Color, Event, Length, Padding, Rectangle, Renderer, Size, Theme,
    Transformation, Vector, border, touch,
};
use shadcn_iced::icon::{Icon, lucide};
use shadcn_iced::menu::{self, GAP, INSET, destructive_highlight, menu_tokens, shortcut_color};
pub use shadcn_iced::menu::{Kind, highlight, panel_with, separator};
use shadcn_iced::primitive::anchored::{self, TouchOpen};
use shadcn_iced::primitive::{Align, Anchored, Side, listbox, tracked};
use shadcn_iced::theme::alpha;
use shadcn_iced::{Element, style, tokens};

const ITEM_PADDING: Padding = Padding {
    top: 5.0,
    right: 8.0,
    bottom: 5.0,
    left: 8.0,
};

// A sibling should finish closing when the next submenu opens. Anchored's
// pointer grace area already protects diagonal movement into the popup.
const SUBMENU_SWITCH_DELAY: Duration = Duration::from_millis(60);

/// An item in a compact [`Menu`].
pub struct Item<Message> {
    label: String,
    icon: Option<Icon>,
    shortcut: Option<String>,
    on_select: Option<Message>,
    destructive: bool,
    inset: bool,
}

/// Creates a menu [`Item`] with a label.
pub fn item<Message>(label: impl Into<String>) -> Item<Message> {
    Item {
        label: label.into(),
        icon: None,
        shortcut: None,
        on_select: None,
        destructive: false,
        inset: false,
    }
}

impl<Message> Item<Message> {
    /// Sets the leading icon.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Sets the trailing shortcut hint.
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// Sets the message emitted when the item is activated.
    pub fn on_select(mut self, message: Message) -> Self {
        self.on_select = Some(message);
        self
    }

    /// Styles the item as destructive.
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }

    /// Indents the item to align with items that have a leading icon.
    pub fn inset(mut self) -> Self {
        self.inset = true;
        self
    }
}

enum Entry<'a, Message> {
    Item(Item<Message>),
    Check {
        label: String,
        checked: bool,
        on_toggle: Option<Message>,
        icon: Option<Icon>,
    },
    Radio {
        label: String,
        selected: bool,
        on_select: Option<Message>,
        icon: Option<Icon>,
    },
    Label(String, bool),
    Separator,
    Sub {
        label: String,
        icon: Option<Icon>,
        menu: Menu<'a, Message>,
    },
    Custom(Element<'a, Message>),
}

/// A compact menu with configurable font size shared by dropdown and context menus.
pub struct Menu<'a, Message> {
    entries: Vec<Entry<'a, Message>>,
    min_width: Option<f32>,
    width: Option<f32>,
    text_size: Option<f32>,
    kind: Kind,
    sub: bool,
}

/// Creates an empty compact [`Menu`].
pub fn menu<'a, Message: Clone + 'a>() -> Menu<'a, Message> {
    Menu {
        entries: Vec::new(),
        min_width: None,
        width: None,
        text_size: None,
        kind: Kind::Dropdown,
        sub: false,
    }
}

impl<'a, Message: Clone + 'a> Menu<'a, Message> {
    /// Appends an action item.
    pub fn item(mut self, item: Item<Message>) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }

    /// Appends a checkbox item.
    pub fn checkbox(mut self, label: impl Into<String>, checked: bool, on_toggle: Message) -> Self {
        self.entries.push(Entry::Check {
            label: label.into(),
            checked,
            on_toggle: Some(on_toggle),
            icon: None,
        });
        self
    }

    /// Appends a checkbox item that is disabled when `on_toggle` is `None`.
    pub fn checkbox_maybe(
        mut self,
        label: impl Into<String>,
        checked: bool,
        on_toggle: Option<Message>,
    ) -> Self {
        self.entries.push(Entry::Check {
            label: label.into(),
            checked,
            on_toggle,
            icon: None,
        });
        self
    }

    /// Appends a checkbox item with a leading icon.
    pub fn checkbox_with_icon(
        mut self,
        icon: Icon,
        label: impl Into<String>,
        checked: bool,
        on_toggle: Message,
    ) -> Self {
        self.entries.push(Entry::Check {
            label: label.into(),
            checked,
            on_toggle: Some(on_toggle),
            icon: Some(icon),
        });
        self
    }

    /// Appends a radio item.
    pub fn radio(mut self, label: impl Into<String>, selected: bool, on_select: Message) -> Self {
        self.entries.push(Entry::Radio {
            label: label.into(),
            selected,
            on_select: Some(on_select),
            icon: None,
        });
        self
    }

    /// Appends a radio item with a leading icon.
    pub fn radio_with_icon(
        mut self,
        icon: Icon,
        label: impl Into<String>,
        selected: bool,
        on_select: Message,
    ) -> Self {
        self.entries.push(Entry::Radio {
            label: label.into(),
            selected,
            on_select: Some(on_select),
            icon: Some(icon),
        });
        self
    }

    /// Appends a group label.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.entries.push(Entry::Label(label.into(), false));
        self
    }

    /// Appends an indented group label.
    pub fn inset_label(mut self, label: impl Into<String>) -> Self {
        self.entries.push(Entry::Label(label.into(), true));
        self
    }

    /// Appends a separator.
    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }

    /// Appends a submenu.
    pub fn sub(mut self, label: impl Into<String>, menu: Menu<'a, Message>) -> Self {
        self.entries.push(Entry::Sub {
            label: label.into(),
            icon: None,
            menu,
        });
        self
    }

    /// Appends a submenu with a leading icon.
    pub fn sub_with_icon(
        mut self,
        icon: Icon,
        label: impl Into<String>,
        menu: Menu<'a, Message>,
    ) -> Self {
        self.entries.push(Entry::Sub {
            label: label.into(),
            icon: Some(icon),
            menu,
        });
        self
    }

    /// Appends a custom element.
    pub fn push(mut self, element: impl Into<Element<'a, Message>>) -> Self {
        self.entries.push(Entry::Custom(element.into()));
        self
    }

    /// Sets the minimum width of the menu panel.
    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = Some(width);
        self
    }

    /// Sets a fixed width for the menu panel.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Sets the logical font size for this menu and its submenus.
    pub fn text_size(mut self, text_size: f32) -> Self {
        self.text_size = Some(text_size);
        self
    }

    /// Sets the flavor of the menu.
    pub fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }

    /// The minimum width when matched to a trigger width, or `None` when fixed.
    pub fn anchor_min_width(&self) -> Option<f32> {
        self.width
            .is_none()
            .then(|| self.min_width.unwrap_or_else(|| self.default_min_width()))
    }

    fn default_min_width(&self) -> f32 {
        match (self.kind, self.sub) {
            (Kind::Dropdown, true) => 96.0,
            (Kind::Dropdown, false) | (Kind::Menubar, true) => 128.0,
            (Kind::Context, _) | (Kind::Menubar, false) => 144.0,
        }
    }
}

/// Creates a compact dropdown menu opened by clicking `trigger`.
pub fn dropdown_menu<'a, Message: Clone + 'a>(
    trigger: impl Into<Element<'a, Message>>,
    menu: Menu<'a, Message>,
) -> Anchored<'a, Message> {
    let menu = menu.kind(Kind::Dropdown);
    let anchor_width = menu.anchor_min_width();

    let anchored = Anchored::new(trigger, menu)
        .side(Side::Bottom)
        .align(Align::Start)
        .offset(4.0)
        .outset(1.0)
        .close_on_select(true)
        .modal(true)
        .menu_keys(true)
        .animate(false)
        .focus_ring(|theme| {
            let t = tokens(theme);
            style::focus_visible(&t, crate::ITEM_RADIUS)
        });

    match anchor_width {
        Some(min) => anchored.anchor_width(min),
        None => anchored,
    }
}

/// Shows a compact context `menu` at the cursor when `area` is right clicked.
pub fn context_menu<'a, Message: Clone + 'a>(
    area: impl Into<Element<'a, Message>>,
    menu: Menu<'a, Message>,
) -> Anchored<'a, Message> {
    Anchored::new(area, menu.kind(Kind::Context))
        .context_menu()
        .offset(4.0)
        .outset(1.0)
        .animate(false)
}

fn opacity(disabled: bool) -> f32 {
    if disabled {
        style::DISABLED_OPACITY
    } else {
        1.0
    }
}

fn item_color(theme: &Theme, disabled: bool, destructive: bool) -> Option<Color> {
    let t = menu_tokens(theme);
    let p = t.palette;

    if destructive {
        let color = if t.menu.translucent {
            p.accent_foreground
        } else {
            p.destructive
        };
        Some(alpha(color, opacity(disabled)))
    } else if disabled {
        Some(alpha(p.popover_foreground, opacity(disabled)))
    } else {
        None
    }
}

fn label_text<'a>(
    label: String,
    text_size: f32,
    disabled: bool,
    destructive: bool,
) -> text::Text<'a> {
    text(label)
        .size(text_size)
        .font(crate::ui_font())
        .style(move |theme: &Theme| text::Style {
            color: item_color(theme, disabled, destructive),
        })
}

fn icon_of<'a, Message: 'a>(
    icon: Icon,
    icon_size: f32,
    disabled: bool,
    destructive: bool,
) -> Element<'a, Message> {
    icon.sized(icon_size)
        .style(move |theme: &Theme| text::Style {
            color: item_color(theme, disabled, destructive),
        })
        .into()
}

fn indicator<'a, Message: 'a>(
    checked: bool,
    icon_size: f32,
    line_height: f32,
    disabled: bool,
) -> Element<'a, Message> {
    container(checked.then(|| {
        lucide::CHECK
            .sized(icon_size)
            .style(move |theme: &Theme| text::Style {
                color: item_color(theme, disabled, false),
            })
    }))
    .width(icon_size)
    .center_y(line_height)
    .into()
}

fn shortcut_hint<'a, Message: 'a>(
    shortcut: impl Into<String>,
    text_size: f32,
) -> Element<'a, Message> {
    let size = (text_size - 1.5).max(9.0);
    let leading = iced::Pixels(crate::line_height_px(size));
    tracked(shortcut, size, leading, None, size * 0.1).into()
}

fn group_label<'a, Message: 'a>(
    label: String,
    text_size: f32,
    inset: bool,
) -> Element<'a, Message> {
    let size = (text_size - 1.0).max(9.0);
    container(
        text(label)
            .size(size)
            .font(crate::ui_font_medium())
            .style(|theme: &Theme| text::Style {
                color: Some(menu_tokens(theme).palette.muted_foreground),
            }),
    )
    .padding(if inset {
        ITEM_PADDING.left(INSET)
    } else {
        ITEM_PADDING
    })
    .into()
}

fn menu_panel_style(theme: &Theme) -> container::Style {
    crate::floating_panel(theme)
}

impl<'a, Message: Clone + 'a> From<Menu<'a, Message>> for Element<'a, Message> {
    fn from(menu: Menu<'a, Message>) -> Self {
        let kind = menu.kind;
        let min_width = menu.min_width.unwrap_or_else(|| menu.default_min_width());
        let width = menu.width;
        let text_size = menu.text_size.unwrap_or_else(crate::ui_text_size);
        let line_height = crate::line_height_px(text_size);
        let icon_size = crate::icon_size(text_size);
        let mut list = listbox::Listbox::new(menu_highlight).typeahead(true);

        for entry in menu.entries {
            let typed = match &entry {
                Entry::Item(item) => item.on_select.as_ref().map(|_| item.label.clone()),
                Entry::Check {
                    label, on_toggle, ..
                } => on_toggle.as_ref().map(|_| label.clone()),
                Entry::Radio {
                    label, on_select, ..
                } => on_select.as_ref().map(|_| label.clone()),
                Entry::Sub { label, .. } => Some(label.clone()),
                Entry::Label(..) | Entry::Separator | Entry::Custom(_) => None,
            };

            list = match entry {
                Entry::Item(item) => {
                    let disabled = item.on_select.is_none();
                    let destructive = item.destructive;
                    let row = Row::new()
                        .push(
                            item.icon
                                .map(|icon| icon_of(icon, icon_size, disabled, destructive)),
                        )
                        .push(label_text(item.label, text_size, disabled, destructive))
                        .spacing(GAP)
                        .align_y(Alignment::Center);

                    let has_shortcut = item.shortcut.is_some();
                    let shortcut = item.shortcut.map(|hint| shortcut_hint(hint, text_size));
                    let padding = if item.inset {
                        ITEM_PADDING.left(INSET)
                    } else {
                        ITEM_PADDING
                    };

                    let mut row = listbox::row(row, shortcut).spacing(16.0).padding(padding);
                    if has_shortcut {
                        row = row.trailing_color(move |theme, highlighted| {
                            shortcut_color(theme, highlighted, disabled)
                        });
                    }

                    let row: Element<'a, Message> = if disabled {
                        row.into()
                    } else {
                        press_feedback(row, destructive)
                    };

                    if destructive {
                        list.styled_item(row, item.on_select, menu_destructive_highlight)
                    } else {
                        list.item(row, item.on_select)
                    }
                }
                Entry::Check {
                    label,
                    checked: on,
                    on_toggle: on_select,
                    icon,
                }
                | Entry::Radio {
                    label,
                    selected: on,
                    on_select,
                    icon,
                } => {
                    let disabled = on_select.is_none();
                    let content = Row::new()
                        .push(icon.map(|icon| icon_of(icon, icon_size, disabled, false)))
                        .push(label_text(label, text_size, disabled, false))
                        .spacing(GAP)
                        .align_y(Alignment::Center);

                    let row = if kind == Kind::Menubar {
                        listbox::row(
                            Row::new()
                                .push(indicator(on, icon_size, line_height, disabled))
                                .push(content)
                                .spacing(GAP)
                                .align_y(Alignment::Center),
                            None,
                        )
                        .padding(ITEM_PADDING)
                    } else {
                        listbox::row(
                            content,
                            Some(indicator(on, icon_size, line_height, disabled)),
                        )
                        .spacing(8.0)
                        .padding(ITEM_PADDING.right(8))
                    };

                    let row: Element<'a, Message> = if disabled {
                        row.into()
                    } else {
                        press_feedback(row, false)
                    };

                    list.item(row, on_select)
                }
                Entry::Label(label, inset) => {
                    if kind == Kind::Menubar {
                        list.push(
                            container(text(label).size(text_size).font(crate::ui_font_medium()))
                                .padding(if inset {
                                    ITEM_PADDING.left(INSET)
                                } else {
                                    ITEM_PADDING
                                }),
                        )
                    } else {
                        list.push(group_label(label, text_size, inset))
                    }
                }
                Entry::Separator => list.push(menu::separator()),
                Entry::Sub {
                    label,
                    icon,
                    mut menu,
                } => {
                    menu.kind = kind;
                    menu.sub = true;
                    if menu.text_size.is_none() {
                        menu.text_size = Some(text_size);
                    }

                    let trigger = Row::new()
                        .push(icon.map(|icon| icon_of(icon, icon_size, false, false)))
                        .push(label_text(label, text_size, false, false))
                        .spacing(GAP)
                        .align_y(Alignment::Center);

                    let (offset, align_offset) = match kind {
                        Kind::Context => (0.0, 4.0),
                        Kind::Dropdown | Kind::Menubar => (0.0, -3.0),
                    };

                    list.passive(
                        Anchored::new(
                            listbox::row(
                                trigger,
                                Some(lucide::CHEVRON_RIGHT.sized(icon_size).into()),
                            )
                            .spacing(16.0)
                            .padding(ITEM_PADDING)
                            .trailing_color(|theme, highlighted| {
                                anchored::report_highlighted(highlighted);
                                if highlighted {
                                    highlight(theme).text_color
                                } else {
                                    menu_tokens(theme).palette.popover_foreground
                                }
                            }),
                            menu,
                        )
                        .hover(SUBMENU_SWITCH_DELAY, SUBMENU_SWITCH_DELAY)
                        .touch_open(TouchOpen::Tap)
                        .menu_keys(true)
                        .side(Side::Right)
                        .align(Align::Start)
                        .offset(offset)
                        .align_offset(align_offset)
                        .close_on_select(true)
                        .outset(1.0)
                        .animate(false)
                        .open_highlight(|theme| {
                            let style = menu_highlight(theme);
                            (style.background, style.border)
                        }),
                    )
                }
                Entry::Custom(element) => list.push(element),
            };

            if let Some(typed) = typed {
                list = list.text_value(typed);
            }
        }

        let list = list.padding(5).min_width((min_width - 10.0).max(0.0));

        let panel = match width {
            Some(width) => container(list.width(Length::Fill)).width(width + 2.0),
            None => container(list),
        }
        .padding(1)
        .style(menu_panel_style);

        panel.into()
    }
}

fn menu_highlight(theme: &Theme) -> listbox::Style {
    let mut base = highlight(theme);
    base.border = border::rounded(crate::ITEM_RADIUS);
    base
}

fn menu_destructive_highlight(theme: &Theme) -> listbox::Style {
    let mut base = destructive_highlight(theme);
    base.border = border::rounded(crate::ITEM_RADIUS);
    base
}

fn press_feedback<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    destructive: bool,
) -> Element<'a, Message> {
    Element::new(PressFeedback {
        content: content.into(),
        destructive,
    })
}

/// Observes pointer press/release on an enabled menu row without capturing events,
/// so [`listbox::Listbox`] retains selection semantics while items render immediate
/// tactile press feedback.
struct PressFeedback<'a, Message> {
    content: Element<'a, Message>,
    destructive: bool,
}

#[derive(Default)]
struct PressState {
    holding: bool,
    hovered: bool,
}

impl PressState {
    fn is_pressed(&self) -> bool {
        self.holding && self.hovered
    }
}

impl<Message> Widget<Message, Theme, Renderer> for PressFeedback<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PressState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(PressState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let Some(child) = tree.children.first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        self.content.as_widget_mut().layout(child, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some(child) = tree.children.first_mut() {
            self.content
                .as_widget_mut()
                .operate(child, layout, renderer, operation);
        }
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
        if let Some(child) = tree.children.first_mut() {
            self.content.as_widget_mut().update(
                child, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }

        let bounds = layout.bounds();
        let over = bounds
            .intersection(viewport)
            .is_some_and(|visible| cursor.is_over(visible));
        let state = tree.state.downcast_mut::<PressState>();
        let was_pressed = state.is_pressed();

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if over {
                    state.holding = true;
                    state.hovered = true;
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.holding = false;
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                state.hovered = over;
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                state.hovered = false;
            }
            Event::Touch(touch::Event::FingerPressed { .. }) => {
                if over {
                    state.holding = true;
                    state.hovered = true;
                }
            }
            Event::Touch(touch::Event::FingerMoved { .. }) => {
                state.hovered = over;
            }
            Event::Touch(touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. }) => {
                state.holding = false;
                state.hovered = false;
            }
            _ => {}
        }

        if state.is_pressed() != was_pressed {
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
        let Some(child) = tree.children.first() else {
            return mouse::Interaction::None;
        };
        self.content
            .as_widget()
            .mouse_interaction(child, layout, cursor, viewport, renderer)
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
        let Some(child) = tree.children.first() else {
            return;
        };
        let pressed = tree.state.downcast_ref::<PressState>().is_pressed();
        if pressed {
            let t = menu_tokens(theme);
            let dark = crate::is_dark_theme(theme);
            let tint = if self.destructive {
                alpha(t.palette.destructive, if dark { 0.16 } else { 0.10 })
            } else {
                alpha(t.palette.foreground, if dark { 0.10 } else { 0.07 })
            };
            iced::advanced::Renderer::fill_quad(
                renderer,
                renderer::Quad {
                    bounds: layout.bounds(),
                    border: border::rounded(crate::ITEM_RADIUS),
                    ..renderer::Quad::default()
                },
                Background::Color(tint),
            );
            iced::advanced::Renderer::with_transformation(
                renderer,
                Transformation::translate(0.0, 1.0),
                |renderer| {
                    self.content
                        .as_widget()
                        .draw(child, renderer, theme, style, layout, cursor, viewport);
                },
            );
        } else {
            self.content
                .as_widget()
                .draw(child, renderer, theme, style, layout, cursor, viewport);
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
        let child = tree.children.first_mut()?;
        self.content
            .as_widget_mut()
            .overlay(child, layout, renderer, viewport, translation)
    }
}

#[cfg(test)]
mod tests {
    use iced::advanced::graphics::futures::futures::executor::block_on;
    use iced::advanced::renderer::Headless;
    use iced::advanced::widget::Tree;
    use iced::advanced::{Layout, Shell, clipboard, layout};
    use iced::{Event, Font, Pixels, Point, Rectangle, Renderer, Size, mouse};

    use super::{item, menu};

    #[test]
    fn menu_item_press_requests_redraw_and_still_activates_on_release()
    -> Result<(), Box<dyn std::error::Error>> {
        let renderer = block_on(<Renderer as Headless>::new(
            Font::DEFAULT,
            Pixels(12.0),
            Some("tiny-skia"),
        ))
        .ok_or("tiny-skia renderer")?;
        let mut element: shadcn_iced::Element<'_, &'static str> = menu()
            .width(200.0)
            .item(item("Settle thread").on_select("settle"))
            .into();
        let mut tree = Tree::new(&element);
        let viewport = Rectangle::new(Point::ORIGIN, Size::new(240.0, 120.0));
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        let layout = Layout::new(&node);
        let center = node.bounds().center();

        let mut messages = Vec::new();
        let mut press_shell = Shell::new(&mut messages);
        element.as_widget_mut().update(
            &mut tree,
            &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            layout,
            mouse::Cursor::Available(center),
            &renderer,
            &mut clipboard::Null,
            &mut press_shell,
            &viewport,
        );
        assert!(
            press_shell.redraw_request() != iced::window::RedrawRequest::Wait,
            "pressing a menu item must request a redraw for tactile feedback"
        );
        assert!(messages.is_empty());

        let mut release_shell = Shell::new(&mut messages);
        element.as_widget_mut().update(
            &mut tree,
            &Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            layout,
            mouse::Cursor::Available(center),
            &renderer,
            &mut clipboard::Null,
            &mut release_shell,
            &viewport,
        );
        assert_eq!(messages, vec!["settle"]);
        Ok(())
    }
}
