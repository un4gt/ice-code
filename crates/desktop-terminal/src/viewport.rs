use std::cell::RefCell;

use alacritty_terminal::{index::Side, term::TermMode};
use ice::terminal::Size as GridSize;
use ice_ui::Element;
use iced::{
    Event, Length, Point, Rectangle, Renderer, Size, Task, Theme,
    advanced::{
        Clipboard, InputMethod, Layout, Shell, Widget, clipboard, input_method, layout, renderer,
        widget::{self, Tree, operation::Focusable, tree},
    },
    keyboard::{self, Key, Modifiers, key::Named},
    mouse, window,
};

use ice_ui::shortcuts::Shortcut;

use super::{
    grid::Grid,
    input,
    paint::{self, Cache, Metrics, Palette},
};

const ID: &str = "terminal-viewport";

#[derive(Clone, Debug)]
pub enum Message {
    Resize(GridSize),
    Input(Vec<u8>),
    Select { cell: Cell, start: bool },
    ClearSelection,
    Scroll(i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub(super) col: usize,
    pub(super) row: usize,
    pub(super) side: Side,
}

pub(super) fn focus<T>() -> Task<T> {
    iced::widget::operation::focus(ID)
}

pub(super) fn view(
    grid: Option<&Grid>,
    palette: Palette,
    metrics: Metrics,
    running: bool,
    resize_from: Option<GridSize>,
) -> Element<'_, Message> {
    Element::new(Viewport {
        grid,
        palette,
        running,
        resize_from,
        metrics,
    })
}

struct Viewport<'a> {
    grid: Option<&'a Grid>,
    palette: Palette,
    running: bool,
    resize_from: Option<GridSize>,
    metrics: Metrics,
}

struct State {
    cache: RefCell<Cache>,
    focused: bool,
    window_focused: bool,
    selecting: bool,
    modifiers: Modifiers,
    preedit: input_method::Preedit,
    wheel: f32,
    pressed: Option<u8>,
    reported: Option<(usize, usize)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            cache: RefCell::default(),
            focused: false,
            window_focused: true,
            selecting: false,
            modifiers: Modifiers::default(),
            preedit: input_method::Preedit::default(),
            wheel: 0.0,
            pressed: None,
            reported: None,
        }
    }
}

impl Focusable for State {
    fn is_focused(&self) -> bool {
        self.focused
    }

    fn focus(&mut self) {
        self.focused = true;
    }

    fn unfocus(&mut self) {
        self.focused = false;
        self.preedit = input_method::Preedit::default();
    }
}

impl Widget<Message, Theme, Renderer> for Viewport<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fill, Length::Fill, Size::ZERO))
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        operation.focusable(
            Some(&widget::Id::new(ID)),
            layout.bounds(),
            tree.state.downcast_mut::<State>(),
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let state = tree.state.downcast_ref::<State>();
        if let Some(grid) = self.grid {
            state.cache.borrow_mut().draw(
                renderer,
                grid,
                paint::View {
                    bounds,
                    clip,
                    palette: self.palette,
                    metrics: self.metrics,
                    focused: state.focused && state.window_focused && self.running,
                },
            );
        } else {
            paint::quad(renderer, clip, self.palette.background);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Window(window::Event::RedrawRequested(_)) => {
                // A transient pane can be just one column wide. Resizing the PTY
                // to that width would reflow its history even after it reopens.
                if let Some(previous) = self.resize_from {
                    let size = self.metrics.grid(bounds);
                    if size != previous {
                        shell.publish(Message::Resize(size));
                    }
                }
                if self.running && state.focused && state.window_focused {
                    let caret = self
                        .grid
                        .and_then(|grid| paint::cursor_bounds(grid, bounds, self.metrics))
                        .unwrap_or(Rectangle::new(
                            Point::new(bounds.x + paint::INSET, bounds.y + paint::INSET),
                            Size::new(1.0, self.metrics.height),
                        ));
                    shell.request_input_method(&InputMethod::Enabled {
                        cursor: caret,
                        purpose: input_method::Purpose::Terminal,
                        preedit: (!state.preedit.content.is_empty())
                            .then(|| state.preedit.as_ref()),
                    });
                }
            }
            Event::Window(window::Event::Focused) => state.window_focused = true,
            Event::Window(window::Event::Unfocused) => {
                state.window_focused = false;
                state.selecting = false;
                state.pressed = None;
                state.preedit = input_method::Preedit::default();
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                text,
                modifiers,
                ..
            }) if state.focused && state.window_focused && !shell.is_event_captured() => {
                self.key_press(state, key, text.as_deref(), *modifiers, clipboard, shell);
            }
            Event::InputMethod(event) if state.focused && state.window_focused && self.running => {
                match event {
                    input_method::Event::Opened | input_method::Event::Closed => {
                        state.preedit = input_method::Preedit::default()
                    }
                    input_method::Event::Preedit(content, selection) => {
                        state.preedit = input_method::Preedit {
                            content: content.clone(),
                            selection: selection.clone(),
                            text_size: Some(iced::Pixels(paint::FONT_SIZE)),
                        };
                    }
                    input_method::Event::Commit(text) => {
                        state.preedit = input_method::Preedit::default();
                        if !text.is_empty() {
                            shell.publish(Message::Input(text.as_bytes().to_vec()));
                        }
                    }
                }
                shell.request_redraw();
                shell.capture_event();
            }
            Event::Mouse(event) => {
                let over = cursor.is_over(bounds) && cursor.is_over(*viewport);
                self.mouse_event(state, *event, cursor.position(), bounds, over, shell);
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) && cursor.is_over(*viewport) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::None
        }
    }
}

impl Viewport<'_> {
    fn key_press(
        &self,
        state: &State,
        key: &Key,
        typed: Option<&str>,
        modifiers: Modifiers,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        if matches!(
            Shortcut::from_key(key, modifiers),
            Some(
                Shortcut::Terminal
                    | Shortcut::Sidebar
                    | Shortcut::RightPanel
                    | Shortcut::RightPanelExpand
                    | Shortcut::Details
                    | Shortcut::PreviousThread
                    | Shortcut::NextThread
            )
        ) {
            return;
        }
        if !state.preedit.content.is_empty() {
            shell.capture_event();
            return;
        }
        let Some(grid) = self.grid else { return };
        let key_ref = key.as_ref();
        let shift = modifiers.shift();
        let ctrl = modifiers.control();
        let letter =
            |lower, upper| key_ref == Key::Character(lower) || key_ref == Key::Character(upper);
        let copy_shortcut = ctrl
            && !modifiers.alt()
            && ((shift && letter("c", "C")) || key_ref == Key::Named(Named::Insert));
        // A click alone starts an empty selection. Let Ctrl+C reach the shell
        // unless the Windows user has actually selected a range.
        let copy_on_ctrl_c = cfg!(windows)
            && modifiers == Modifiers::CTRL
            && letter("c", "C")
            && grid.selected_rows().is_some();
        if copy_shortcut || copy_on_ctrl_c {
            if let Some(selected) = grid.selection() {
                clipboard.write(clipboard::Kind::Standard, selected);
            }
            if copy_on_ctrl_c {
                shell.publish(Message::ClearSelection);
            }
        } else if !modifiers.alt()
            && ((ctrl && (shift || cfg!(windows)) && letter("v", "V"))
                || (shift && key_ref == Key::Named(Named::Insert)))
        {
            if self.running
                && let Some(text) = clipboard.read(clipboard::Kind::Standard)
            {
                shell.publish(Message::Input(input::paste(&text, grid.mode())));
            }
        } else if shift
            && !ctrl
            && !modifiers.alt()
            && matches!(key_ref, Key::Named(Named::PageUp | Named::PageDown))
        {
            let page = i32::from(grid.size.rows);
            let lines = if key_ref == Key::Named(Named::PageUp) {
                page
            } else {
                -page
            };
            shell.publish(Message::Scroll(lines));
        } else if self.running
            && let Some(bytes) = input::encode(key, typed, modifiers, grid.mode())
        {
            shell.publish(Message::Input(bytes));
        } else {
            return;
        }
        shell.capture_event();
    }

    fn mouse_event(
        &self,
        state: &mut State,
        event: mouse::Event,
        position: Option<Point>,
        bounds: Rectangle,
        over: bool,
        shell: &mut Shell<'_, Message>,
    ) {
        if let mouse::Event::ButtonPressed(_) = event {
            if !over {
                if state.focused {
                    state.unfocus();
                    shell.request_redraw();
                }
                return;
            }
            if shell.is_event_captured() {
                return;
            }
            state.focus();
            shell.request_redraw();
        }
        let Some(grid) = self.grid else { return };
        let mode = grid.mode();
        let reports_mouse =
            self.running && !state.modifiers.shift() && mode.intersects(TermMode::MOUSE_MODE);
        let cell = position.map(|point| self.cell(point, bounds, grid.size));
        match event {
            mouse::Event::ButtonPressed(button) if over && reports_mouse => {
                if let (Some(button), Some(cell)) = (mouse_button(button), cell) {
                    state.pressed = Some(button);
                    state.reported = Some((cell.col, cell.row));
                    report_mouse(shell, state, mode, cell, button, false);
                }
            }
            mouse::Event::ButtonReleased(button)
                if state.pressed == mouse_button(button) && state.pressed.is_some() =>
            {
                let button = state.pressed.take().expect("reported mouse button");
                if let Some(cell) = cell
                    && self.running
                    && mode.intersects(TermMode::MOUSE_MODE)
                {
                    report_mouse(shell, state, mode, cell, button, true);
                }
            }
            mouse::Event::ButtonPressed(mouse::Button::Left) if over => {
                state.selecting = true;
                if let Some(cell) = cell {
                    shell.publish(Message::Select { cell, start: true });
                    shell.capture_event();
                }
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) if state.selecting => {
                state.selecting = false;
                shell.capture_event();
            }
            mouse::Event::CursorMoved { .. } if state.selecting => {
                if let Some(cell) = cell {
                    shell.publish(Message::Select { cell, start: false });
                    shell.capture_event();
                }
            }
            mouse::Event::CursorMoved { .. }
                if over
                    && reports_mouse
                    && (mode.contains(TermMode::MOUSE_MOTION)
                        || (mode.contains(TermMode::MOUSE_DRAG) && state.pressed.is_some())) =>
            {
                if let Some(cell) = cell
                    && state.reported != Some((cell.col, cell.row))
                {
                    state.reported = Some((cell.col, cell.row));
                    report_mouse(
                        shell,
                        state,
                        mode,
                        cell,
                        32 + state.pressed.unwrap_or(3),
                        false,
                    );
                }
            }
            mouse::Event::WheelScrolled { delta } if over && !shell.is_event_captured() => {
                state.wheel += match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * 3.0,
                    mouse::ScrollDelta::Pixels { y, .. } => y / self.metrics.height,
                };
                let lines = state.wheel.trunc() as i32;
                state.wheel -= lines as f32;
                if lines != 0 {
                    if reports_mouse && let Some(cell) = cell {
                        let button = if lines > 0 { 64 } else { 65 };
                        let bytes =
                            input::mouse(mode, cell.col, cell.row, button, state.modifiers, false);
                        if !bytes.is_empty() {
                            shell.publish(Message::Input(
                                bytes.repeat(lines.unsigned_abs().min(30) as usize),
                            ));
                        }
                    } else if self.running
                        && !state.modifiers.shift()
                        && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
                    {
                        let bytes: &[u8] = if lines > 0 { b"\x1bOA" } else { b"\x1bOB" };
                        shell.publish(Message::Input(
                            bytes.repeat(lines.unsigned_abs().min(30) as usize),
                        ));
                    } else {
                        shell.publish(Message::Scroll(lines));
                    }
                }
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn cell(&self, point: Point, bounds: Rectangle, size: GridSize) -> Cell {
        let x = ((point.x - bounds.x - paint::INSET) / self.metrics.width)
            .clamp(0.0, f32::from(size.cols) - 0.001);
        let y = (point.y - bounds.y - paint::INSET) / self.metrics.height;
        Cell {
            col: x as usize,
            row: (y as usize).min(usize::from(size.rows) - 1),
            side: if x.fract() < 0.5 {
                Side::Left
            } else {
                Side::Right
            },
        }
    }
}

fn mouse_button(button: mouse::Button) -> Option<u8> {
    match button {
        mouse::Button::Left => Some(0),
        mouse::Button::Middle => Some(1),
        mouse::Button::Right => Some(2),
        _ => None,
    }
}

fn report_mouse(
    shell: &mut Shell<'_, Message>,
    state: &State,
    mode: TermMode,
    cell: Cell,
    button: u8,
    release: bool,
) {
    let bytes = input::mouse(mode, cell.col, cell.row, button, state.modifiers, release);
    if !bytes.is_empty() {
        shell.publish(Message::Input(bytes));
    }
    shell.capture_event();
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use ice_ui::style::Appearance;

    #[derive(Default)]
    struct TestClipboard(Option<String>);

    impl Clipboard for TestClipboard {
        fn read(&self, _: clipboard::Kind) -> Option<String> {
            self.0.clone()
        }

        fn write(&mut self, kind: clipboard::Kind, text: String) {
            assert_eq!(kind, clipboard::Kind::Standard);
            self.0 = Some(text);
        }
    }

    #[test]
    fn ctrl_c_copies_a_range_but_interrupts_after_a_plain_click() {
        let press = |grid: &Grid, running: bool, key: Key, modifiers| {
            let viewport = Viewport {
                grid: Some(grid),
                running,
                resize_from: None,
                palette: Palette::new(Appearance::Light, Appearance::Light.colors()),
                metrics: Metrics {
                    font: None,
                    width: 8.0,
                    height: 20.0,
                },
            };
            let mut clipboard = TestClipboard::default();
            let mut messages = Vec::new();
            let mut shell = Shell::new(&mut messages);
            viewport.key_press(
                &State::default(),
                &key,
                None,
                modifiers,
                &mut clipboard,
                &mut shell,
            );
            assert!(shell.is_event_captured());
            (clipboard.0, messages)
        };
        let c = Key::Character("c".into());
        let mut grid = Grid::new(GridSize::default());
        grid.replay("你好\r\nworld");
        grid.select(0, 0, Side::Left, true);
        let (text, messages) = press(&grid, true, c.clone(), Modifiers::CTRL);
        assert!(text.is_none());
        assert!(matches!(messages.as_slice(), [Message::Input(bytes)] if bytes == &[3]));

        grid.select(4, 1, Side::Right, false);
        for running in [true, false] {
            let (text, messages) = press(&grid, running, c.clone(), Modifiers::CTRL);
            assert_eq!(text.as_deref(), Some("你好\nworld"));
            assert!(matches!(messages.as_slice(), [Message::ClearSelection]));
        }
        for (key, modifiers) in [
            (
                Key::Character("C".into()),
                Modifiers::CTRL | Modifiers::SHIFT,
            ),
            (Key::Named(Named::Insert), Modifiers::CTRL),
        ] {
            let (text, messages) = press(&grid, true, key, modifiers);
            assert_eq!(text.as_deref(), Some("你好\nworld"));
            assert!(messages.is_empty());
        }
        grid.clear_selection();
        let (text, messages) = press(&grid, true, c, Modifiers::CTRL);
        assert!(text.is_none());
        assert!(matches!(messages.as_slice(), [Message::Input(bytes)] if bytes == &[3]));
    }
}
