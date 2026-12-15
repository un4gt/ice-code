use super::*;
use crate::style::Colors;
use ice::visualization::Reference;
use ice_ui::Element;
use ice_ui::shortcuts::Shortcut;
use iced::{
    Event, Length, Point, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, InputMethod, Layout, Shell, Widget, clipboard, image, input_method, layout,
        renderer,
        widget::{Operation, Tree, operation::Focusable, tree},
    },
    keyboard::{self, Key, Modifiers, key::Named},
    mouse, window,
};
use std::time::Instant;

pub fn view<'a>(
    card: &'a Arc<Card>,
    reference: &'a Reference,
    colors: Colors,
    zoom: f32,
    dialog: bool,
) -> Element<'a, Action> {
    Element::new(Html {
        card,
        reference,
        colors,
        zoom,
        dialog,
    })
}

struct Html<'a> {
    card: &'a Arc<Card>,
    reference: &'a Reference,
    colors: Colors,
    zoom: f32,
    dialog: bool,
}

struct State {
    id: Uuid,
    modifiers: Modifiers,
    focused: bool,
    away: bool,
    buttons: u8,
    click: Option<(mouse::Button, Point, Instant, u8)>,
    entered: Option<Instant>,
    requested: bool,
    geometry: Option<(u32, Colors, f32, f32)>,
    resize: Option<Instant>,
    last_move: Option<Instant>,
    moving: Option<Point>,
    composing: bool,
}
impl State {
    fn new(id: Uuid) -> Self {
        Self {
            id,
            modifiers: Modifiers::empty(),
            focused: false,
            away: true,
            buttons: 0,
            click: None,
            entered: None,
            requested: false,
            geometry: None,
            resize: None,
            last_move: None,
            moving: None,
            composing: false,
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        send(Command::Remove(self.id));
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
        self.composing = false;
    }
}
impl Widget<Action, Theme, Renderer> for Html<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State::new(self.card.id))
    }
    fn diff(&self, tree: &mut Tree) {
        if tree.state.downcast_ref::<State>().id != self.card.id {
            tree.state = self.state();
        }
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let width = limits.max().width;
        let css = (width / self.zoom).round().max(1.) as u32;
        let height = self.card.frame().height;
        let height = if height > 0 {
            height
        } else {
            self.reference.frame_height(css)
        };
        // A scrollable may impose its own minimum height. Stretching the
        // texture to that height would also offset all pointer hit tests.
        layout::Node::new(Size::new(width, height as f32 * self.zoom))
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _: &Renderer,
        op: &mut dyn Operation,
    ) {
        op.focusable(
            Some(&iced::advanced::widget::Id::from(self.card.id.to_string())),
            layout.bounds(),
            tree.state.downcast_mut::<State>(),
        );
    }
    fn draw(
        &self,
        _: &Tree,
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

        // The renderer may upload asynchronously. Keep drawing the last
        // resident image until its replacement is ready, even if Chromium
        // produces several more frames during the upload.
        let next = self.card.frame().begin_upload();
        if let Some(handle) = next {
            let card = Arc::downgrade(self.card);
            let id = handle.id();
            // Software renderers may invoke the callback synchronously.
            renderer::Renderer::allocate_image(renderer, &handle, move |result| {
                if let Some(card) = card.upgrade() {
                    card.finish_upload(id, result);
                }
            });
        }
        let presented = self.card.frame().presented.clone();
        if let Some(allocation) = presented {
            image::Renderer::draw_image(
                renderer,
                image::Image::new(allocation.handle().clone()).snap(true),
                bounds,
                clip,
            );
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
        use mouse::Interaction::*;
        if !cursor.is_over(layout.bounds()) || !cursor.is_over(*viewport) {
            return None;
        }
        match self.card.frame().pointer["cursor"]
            .as_str()
            .unwrap_or_default()
        {
            "pointer" => Pointer,
            "text" | "vertical-text" => Text,
            "grab" => Grab,
            "grabbing" => Grabbing,
            "crosshair" => Crosshair,
            "ew-resize" | "e-resize" | "w-resize" => ResizingHorizontally,
            "ns-resize" | "n-resize" | "s-resize" => ResizingVertically,
            "not-allowed" => NotAllowed,
            "move" => Move,
            "wait" => Wait,
            "help" => Help,
            "none" => Hidden,
            "zoom-in" => ZoomIn,
            _ => Idle,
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
        shell: &mut Shell<'_, Action>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let visible = bounds.intersects(viewport);
        let over = cursor.is_over(bounds) && cursor.is_over(*viewport);
        let pos = cursor
            .position()
            .map(|p| Point::new((p.x - bounds.x) / self.zoom, (p.y - bounds.y) / self.zoom));
        let now = Instant::now();
        let width = (bounds.width / self.zoom).round().max(1.) as u32;
        let signature = (
            width,
            self.colors,
            self.zoom,
            f32::from_bits(SCALE.load(Ordering::Relaxed)),
        );
        let (hot, busy, blank, pointer) = {
            let mut frame = self.card.frame();
            if !visible {
                // Keep the CPU snapshot for scrolling back, but release GPU memory.
                frame.presented = None;
                frame.uploading = None;
            }
            if frame.failed {
                return;
            }
            for action in frame.actions.drain(..) {
                if let Action::Copy(text) = action {
                    clipboard.write(clipboard::Kind::Standard, text);
                } else {
                    shell.publish(action);
                }
            }
            (
                frame.hot,
                frame.busy,
                frame.image.is_none(),
                frame.pointer.clone(),
            )
        };
        if !hot && !busy {
            state.requested = false;
        }
        if matches!(event, Event::Window(window::Event::Unfocused)) || !visible {
            state.unfocus();
            state.buttons = 0;
        }
        if matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_))) && !over {
            state.unfocus();
        }
        if !over && state.entered.is_some() && state.buttons == 0 && (hot || state.requested) {
            state.moving = None;
            state.last_move = None;
            self.mouse(state, Point::new(-1., -1.), "mouseMoved", "none", 0);
        }
        if !over {
            state.entered = None;
        } else if state.entered.is_none() {
            state.entered = Some(now);
        }
        // Opening a dialog warms its own page once. After the first frame,
        // the same pointer/focus rules govern both dialog and inline cards.
        let opening = self.dialog && !hot && (blank || state.requested);
        let away = !(over || state.focused || state.buttons != 0 || opening);
        if state.away != away {
            state.away = away;
            send(Command::Away(state.id, away));
        }
        if !visible {
            return;
        }
        let hovered = state
            .entered
            .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(60));
        if over
            && !hovered
            && let Some(t) = state.entered
        {
            shell.request_redraw_at(t + Duration::from_millis(60));
        }
        if state.geometry != Some(signature) {
            state.geometry = Some(signature);
            state.resize = Some(now + Duration::from_millis(120));
        }
        let activate = opening
            || hovered
            || state.focused
            || over && matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_)));
        if activate && !hot && !state.requested {
            self.card
                .request(theme::viewport(self.colors, width, self.zoom), true);
            state.requested = true;
            state.resize = None;
            state.moving = pos;
        } else if !busy && (blank || state.resize.is_some()) {
            let due = state.resize.unwrap_or(now);
            if blank || now >= due {
                let view = theme::viewport(self.colors, width, self.zoom);
                if blank || self.card.frame().viewport.as_ref() != Some(&view) {
                    self.card.request(view, hot);
                }
                state.resize = None;
            } else {
                shell.request_redraw_at(due);
            }
        }
        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. }) if hot || state.requested => {
                if over || state.buttons != 0 {
                    state.moving = pos;
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(button))
                if over && !shell.is_event_captured() =>
            {
                state.focus();
                if let Some(p) = pos {
                    let count = state
                        .click
                        .filter(|(b, q, t, _)| {
                            b == button
                                && now.duration_since(*t) < Duration::from_millis(500)
                                && q.distance(p) < 5.
                        })
                        .map_or(1, |(_, _, _, n)| n % 3 + 1);
                    state.click = Some((*button, p, now, count));
                    let (name, mask) = button_info(*button);
                    if let Some(point) = state.moving.take() {
                        self.mouse(state, point, "mouseMoved", "none", 0);
                    }
                    state.buttons |= mask;
                    self.mouse(state, p, "mousePressed", name, count);
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(button))
                if state.buttons & button_info(*button).1 != 0 =>
            {
                let (name, mask) = button_info(*button);
                state.buttons &= !mask;
                self.mouse(
                    state,
                    pos.unwrap_or(Point::new(-1., -1.)),
                    "mouseReleased",
                    name,
                    state.click.map_or(1, |c| c.3),
                );
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if over && hot => {
                let (x, y) = match delta {
                    mouse::ScrollDelta::Lines { x, y } => (x * 40., y * 40.),
                    mouse::ScrollDelta::Pixels { x, y } => (*x, *y),
                };
                if can_scroll(pointer["mask"].as_u64().unwrap_or_default() as u8, x, y)
                    && let Some(p) = pos
                {
                    self.card.input(
                        "Input.dispatchMouseEvent",
                        json!({
                            "type": "mouseWheel", "x": p.x, "y": p.y,
                            "deltaX": -x / self.zoom, "deltaY": -y / self.zoom,
                            "modifiers": modifiers(state.modifiers)
                        }),
                    );
                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => state.modifiers = *m,
            Event::Keyboard(key) if state.focused && !shell.is_event_captured() => {
                if self.keyboard(state, key, clipboard) {
                    shell.capture_event();
                }
            }
            Event::InputMethod(ime) if state.focused && pointer["caret"].is_array() => {
                match ime {
                    input_method::Event::Preedit(text, range) => {
                        state.composing = !text.is_empty();
                        let offset = |i| text.get(..i).unwrap_or(text).encode_utf16().count();
                        let (start, end) = range
                            .as_ref()
                            .map_or((text.len(), text.len()), |r| (r.start, r.end));
                        self.card.input(
                            "Input.imeSetComposition",
                            json!({
                                "text": text,
                                "selectionStart": offset(start),
                                "selectionEnd": offset(end),
                            }),
                        );
                    }
                    input_method::Event::Commit(text) => {
                        state.composing = false;
                        self.card.input("Input.insertText", json!({"text":text}));
                    }
                    input_method::Event::Closed => state.composing = false,
                    _ => {}
                }
                shell.capture_event();
            }
            Event::Window(window::Event::RedrawRequested(_))
                if state.focused && pointer["caret"].is_array() =>
            {
                let at = |i: usize| pointer["caret"][i].as_f64().unwrap_or(0.) as f32 * self.zoom;
                shell.request_input_method(&InputMethod::<&str>::Enabled {
                    cursor: Rectangle::new(
                        Point::new(bounds.x + at(0), bounds.y + at(1)),
                        Size::new(1., at(2)),
                    ),
                    purpose: input_method::Purpose::Normal,
                    preedit: None,
                });
            }
            _ => {}
        }
        if let Some(p) = state.moving {
            let due = state
                .last_move
                .map_or(now, |t| t + Duration::from_millis(8));
            if now >= due {
                self.mouse(state, p, "mouseMoved", "none", 0);
                state.last_move = if p.x < 0. { None } else { Some(now) };
                state.moving = None;
            } else {
                shell.request_redraw_at(due);
            }
        }
    }
}
impl Card {
    fn finish_upload(&self, id: image::Id, result: Result<image::Allocation, image::Error>) {
        let mut frame = self.frame();
        if frame.uploading != Some(id) {
            return;
        }
        frame.uploading = None;
        match result {
            Ok(allocation) => {
                frame.presented = Some(allocation);
                drop(frame);
                REDRAW.send_replace(());
            }
            Err(error) => {
                drop(frame);
                self.fail(io::Error::other(error));
            }
        }
    }
}

impl Frame {
    fn begin_upload(&mut self) -> Option<Handle> {
        let latest = self.image.as_ref()?;
        if self.uploading.is_some()
            || self
                .presented
                .as_ref()
                .is_some_and(|ready| ready.handle().id() == latest.id())
        {
            return None;
        }
        self.uploading = Some(latest.id());
        Some(latest.clone())
    }
}

fn button_info(button: mouse::Button) -> (&'static str, u8) {
    match button {
        mouse::Button::Left => ("left", 1),
        mouse::Button::Right => ("right", 2),
        mouse::Button::Middle => ("middle", 4),
        mouse::Button::Back => ("back", 8),
        mouse::Button::Forward => ("forward", 16),
        _ => ("none", 0),
    }
}
fn modifiers(m: Modifiers) -> u8 {
    u8::from(m.alt())
        | u8::from(m.control()) << 1
        | u8::from(m.logo()) << 2
        | u8::from(m.shift()) << 3
}
fn can_scroll(mask: u8, x: f32, y: f32) -> bool {
    let bit = if y.abs() >= x.abs() {
        if y > 0. { 1 } else { 2 }
    } else if x > 0. {
        4
    } else {
        8
    };
    mask & bit != 0
}
impl Html<'_> {
    fn mouse(&self, state: &State, p: Point, kind: &str, button: &str, count: u8) {
        self.card.input(
            "Input.dispatchMouseEvent",
            json!({
                "type": kind, "x": p.x, "y": p.y,
                "buttons": state.buttons, "button": button,
                "clickCount": count, "modifiers": modifiers(state.modifiers)
            }),
        );
    }
    fn keyboard(
        &self,
        state: &State,
        event: &keyboard::Event,
        clipboard: &mut dyn Clipboard,
    ) -> bool {
        let (key, mods, text, down, repeat) = match event {
            keyboard::Event::KeyPressed {
                key,
                modifiers,
                text,
                repeat,
                ..
            } => (key, *modifiers, text.as_deref(), true, *repeat),
            keyboard::Event::KeyReleased { key, modifiers, .. } => {
                (key, *modifiers, None, false, false)
            }
            _ => return false,
        };
        if Shortcut::from_key(key, mods).is_some()
            || key == &Key::Named(Named::Escape) && self.dialog
        {
            return false;
        }
        if state.composing {
            return true;
        }
        if mods.command()
            && !mods.alt()
            && let Key::Character(letter) = key.as_ref()
        {
            match letter.to_ascii_lowercase().as_str() {
                "c" | "x" => {
                    if down {
                        send(Command::Input(
                            state.id,
                            Input::Copy(letter.eq_ignore_ascii_case("x")),
                        ));
                    }
                    return true;
                }
                "v" => {
                    if down && let Some(text) = clipboard.read(clipboard::Kind::Standard) {
                        self.card.input("Input.insertText", json!({"text":text}));
                    }
                    return true;
                }
                _ => {}
            }
        }
        let (key, code, vk) = match key.as_ref() {
            Key::Character(c) => {
                let first = c.chars().next().unwrap_or(' ').to_ascii_uppercase();
                let code = if first.is_ascii_digit() {
                    format!("Digit{first}")
                } else {
                    format!("Key{first}")
                };
                (text.unwrap_or(c).to_string(), code, first as u32)
            }
            Key::Named(n) => {
                let vk = match n {
                    Named::Backspace => 8,
                    Named::Tab => 9,
                    Named::Enter => 13,
                    Named::Shift => 16,
                    Named::Control => 17,
                    Named::Alt => 18,
                    Named::Escape => 27,
                    Named::Space => 32,
                    Named::PageUp => 33,
                    Named::PageDown => 34,
                    Named::End => 35,
                    Named::Home => 36,
                    Named::ArrowLeft => 37,
                    Named::ArrowUp => 38,
                    Named::ArrowRight => 39,
                    Named::ArrowDown => 40,
                    Named::Delete => 46,
                    _ => 0,
                };
                let code = format!("{n:?}");
                (
                    if n == Named::Space {
                        " ".to_string()
                    } else {
                        code.clone()
                    },
                    code,
                    vk,
                )
            }
            _ => return false,
        };
        let typed = if down && !mods.command() && !mods.alt() {
            text.unwrap_or("")
        } else {
            ""
        };
        self.card.input(
            "Input.dispatchKeyEvent",
            json!({
                "type": if down { "keyDown" } else { "keyUp" },
                "key": key, "code": code, "windowsVirtualKeyCode": vk,
                "text": typed, "autoRepeat": repeat, "modifiers": modifiers(mods)
            }),
        );
        true
    }
}

#[tokio::test]
async fn pending_upload_keeps_last_image_and_skips_intermediate_frames() -> Result<(), &'static str>
{
    use iced::advanced::renderer::Headless;

    let renderer =
        <Renderer as Headless>::new(iced::Font::DEFAULT, iced::Pixels(16.), Some("tiny-skia"))
            .await
            .ok_or("renderer")?;
    let card = Card::new("".into());
    let enqueue = |shade| {
        card.frame().image = Some(Handle::from_rgba(1, 1, vec![shade, shade, shade, 255]));
    };
    let presented = || card.frame().presented.as_ref().map(|a| a.handle().id());
    let finish = |image: &Handle| {
        card.finish_upload(image.id(), image::Renderer::load_image(&renderer, image));
    };

    enqueue(1);
    let first = card.frame().begin_upload().ok_or("first image")?;
    finish(&first);
    assert_eq!(presented(), Some(first.id()));
    assert!(card.frame().begin_upload().is_none());

    enqueue(2);
    let second = card.frame().begin_upload().ok_or("second image")?;
    enqueue(3);
    enqueue(4);
    assert!(card.frame().begin_upload().is_none());
    assert_eq!(presented(), Some(first.id()));
    finish(&second);
    let latest = card.frame().begin_upload().ok_or("latest image")?;
    assert_eq!(presented(), Some(second.id()));
    assert_eq!(
        Some(latest.id()),
        card.frame().image.as_ref().map(Handle::id)
    );
    finish(&latest);
    assert_eq!(presented(), Some(latest.id()));
    Ok(())
}

#[test]
fn wheel_only_captures_available_directions() {
    assert!(can_scroll(2, 0., -20.));
    assert!(!can_scroll(2, 0., 20.));
    assert!(can_scroll(4, 10., 0.));
    assert!(!can_scroll(0, 0., -10.));
    assert!(Shortcut::from_key(&Key::Character("b".into()), Modifiers::COMMAND).is_some());
}
