use std::path::Path;

use ice_ui::Element;
use ice_ui::{
    context_menu,
    menu::{item, menu},
};
use iced::{
    Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    widget::Space,
};
use shadcn_iced::icon::lucide;
use uuid::Uuid;

use super::{
    super::file_actions::{self, Link},
    Message,
};
use crate::i18n;

pub(super) fn wrap<'a>(
    paragraph: Element<'a, String>,
    root: Option<&'a Path>,
    remote_thread: Option<&'a str>,
    message: Uuid,
    activate: fn(String) -> Message,
) -> Element<'a, Message> {
    Element::new(Links {
        paragraph,
        root,
        remote_thread,
        message,
        activate,
        menu: None,
    })
}

struct Links<'a> {
    paragraph: Element<'a, String>,
    root: Option<&'a Path>,
    remote_thread: Option<&'a str>,
    message: Uuid,
    activate: fn(String) -> Message,
    menu: Option<Element<'static, Message>>,
}

#[derive(Default)]
struct State {
    message: Uuid,
    target: Option<Target>,
}

enum Target {
    Web(String),
    Local(Link),
    RemoteHtml {
        path: std::path::PathBuf,
        thread: String,
    },
}

fn actions(target: &Target) -> Element<'static, Message> {
    let tt = i18n::transcript();
    let browser = |path, remote_thread| {
        item(tt.open_in_browser)
            .icon(lucide::GLOBE)
            .on_select(Message::OpenInBrowser {
                path,
                remote_thread,
            })
    };
    let target = match target {
        Target::Web(href) => {
            let options = menu()
                .item(
                    item(tt.open_in_system_browser)
                        .icon(lucide::GLOBE)
                        .on_select(Message::OpenExternalLink(href.clone())),
                )
                .item(
                    item(i18n::settings().copy_link)
                        .icon(lucide::COPY)
                        .on_select(Message::Copy(href.clone())),
                );
            return context_menu(Space::new(), options).into();
        }
        Target::RemoteHtml { path, thread } => {
            let options = menu().item(browser(path.clone(), Some(thread.clone())));
            return context_menu(Space::new(), options).into();
        }
        Target::Local(target) => target,
    };
    let mut options = menu()
        .item(
            item(tt.open_in_editor)
                .icon(lucide::PENCIL)
                .on_select(Message::OpenFileInEditor(target.clone())),
        )
        .item(
            item(i18n::workbench().reveal_in_file_manager)
                .icon(lucide::FOLDER_TREE)
                .on_select(Message::RevealFile(target.absolute.clone())),
        );
    if file_actions::is_html(&target.absolute) {
        options = options.item(browser(target.absolute.clone(), None));
    }
    if let Some(path) = &target.relative {
        let path = path
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        options = options.item(
            item(tt.copy_relative_path)
                .on_select(Message::Copy(format!("{path}{}", target.position))),
        );
    }
    let full = format!("{}{}", target.absolute.display(), target.position);
    context_menu(
        Space::new(),
        options.item(item(tt.copy_full_path).on_select(Message::Copy(full))),
    )
    .into()
}

impl Widget<Message, Theme, Renderer> for Links<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State {
            message: self.message,
            target: None,
        })
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.paragraph), Tree::empty()]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.children[0].diff(&self.paragraph);
        let state = tree.state.downcast_mut::<State>();
        if state.message != self.message {
            state.message = self.message;
            state.target = None;
            tree.children[1] = Tree::empty();
        }
    }
    fn size(&self) -> Size<Length> {
        self.paragraph.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.menu = tree
            .state
            .downcast_ref::<State>()
            .target
            .as_ref()
            .map(actions);
        if let Some(menu) = &mut self.menu {
            tree.children[1].diff(&*menu);
        }
        self.paragraph
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.paragraph
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
        if let Some(menu) = &mut self.menu {
            menu.as_widget_mut()
                .operate(&mut tree.children[1], layout, renderer, operation);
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
        let paragraph = self.paragraph.as_widget_mut();
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
        ) {
            if !cursor.is_over(layout.bounds()) || !cursor.is_over(*viewport) {
                return;
            }
            // Let the shaped rich text hit-test its own spans, including wrapped links.
            // Use a private shell so probing the target never activates the link.
            let mut links = Vec::new();
            for probe in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                paragraph.update(
                    &mut tree.children[0],
                    &Event::Mouse(probe),
                    layout,
                    cursor,
                    renderer,
                    clipboard,
                    &mut Shell::new(&mut links),
                    viewport,
                );
            }
            let Some(mut href) = links.into_iter().next() else {
                return;
            };
            if href.starts_with("//") {
                href.insert_str(0, "https:");
            }
            // Keep the written URL intact for copying, including escapes and fragments.
            let target = if super::media::remote_url(&href).is_some() {
                Target::Web(href)
            } else if let Some(thread) = self.remote_thread {
                // A POSIX file URL from WSL is not a local Windows file URL.
                let path = href
                    .strip_prefix("file://")
                    .filter(|value| value.starts_with('/'))
                    .unwrap_or(&href);
                let Some((path, _)) =
                    file_actions::parse_link(path).filter(|(path, _)| file_actions::is_html(path))
                else {
                    return;
                };
                Target::RemoteHtml {
                    path,
                    thread: thread.to_owned(),
                }
            } else {
                let Some(link) = self.root.and_then(|root| Link::resolve(&href, root)) else {
                    return;
                };
                Target::Local(link)
            };
            let menu = actions(&target);
            tree.children[1] = Tree::new(&menu);
            self.menu = Some(menu);
            tree.state.downcast_mut::<State>().target = Some(target);
        }
        if let Some(menu) = &mut self.menu {
            menu.as_widget_mut().update(
                &mut tree.children[1],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            if shell.is_event_captured() {
                return;
            }
        }
        let mut links = Vec::new();
        let mut inner = Shell::new(&mut links);
        paragraph.update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            &mut inner,
            viewport,
        );
        shell.merge(inner, self.activate);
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
        self.paragraph.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.paragraph.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.menu.as_mut()?.as_widget_mut().overlay(
            &mut tree.children[1],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn right_click_uses_the_hit_markdown_span_after_a_view_rebuild()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice_ui::test_interface::Interface;
        use iced::{
            Point,
            widget::{rich_text, span},
        };
        let root = std::env::current_dir()?;
        let view = || {
            wrap(
                rich_text(vec![
                    span("FIRST").link("first.rs".to_owned()),
                    span("  "),
                    span("SECOND").link("./sub/second%20file.rs#L4C2".to_owned()),
                    span("    "),
                    span("WEB").link("https://example.org".to_owned()),
                ])
                .size(16)
                .on_link_click(std::convert::identity)
                .into(),
                Some(&root),
                None,
                uuid::Uuid::nil(),
                Message::OpenLink,
            )
        };
        let mut ui = Interface::new(Size::new(700.0, 340.0)).await?;
        let left = mouse::Button::Left;
        let right = mouse::Button::Right;
        let press = |b| Event::Mouse(mouse::Event::ButtonPressed(b));
        let release = |b| Event::Mouse(mouse::Event::ButtonReleased(b));
        let second = Point::new(72.0, 8.0);
        ui.prepare(view(), Some((press(left), second)));
        let (_, messages) = ui.prepare(view(), Some((release(left), second)));
        assert!(
            matches!(messages.as_slice(), [Message::OpenLink(href)] if href.contains("second"))
        );
        let (_, messages) = ui.prepare(view(), Some((press(right), second)));
        assert!(messages.is_empty());
        let (labels, _) = ui.prepare(view(), None);
        assert!(labels.at(i18n::transcript().open_in_browser).is_none());
        let copy = labels.at("Copy relative path").ok_or("missing link menu")?;
        ui.prepare(view(), Some((press(left), copy)));
        let (_, messages) = ui.prepare(view(), Some((release(left), copy)));
        assert!(
            matches!(messages.as_slice(), [Message::Copy(path)] if path == "sub/second file.rs:4:2"),
            "{messages:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn web_link_menu_uses_the_destination_without_activating_the_label()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::transcript::selection::Document;
        use ice_ui::test_interface::Interface;
        use iced::{
            Pixels, Point,
            widget::{rich_text, span},
        };
        use std::sync::Arc;

        let root = std::env::current_dir()?;
        let url = "https://example.org/tunnels.html?next=%2Fhome&locale=zh#setup";
        for (directory, thread, href, expected) in [
            (Some(root.as_path()), None, url, url),
            (None, Some("wsl"), url, url),
            (None, None, "//example.org/help", "https://example.org/help"),
        ] {
            let view = || {
                let doc = Document::default();
                let spans: Arc<[_]> =
                    [span("Cloudflare Tunnels 控制台").link(href.to_owned())].into();
                let paragraph = rich_text(spans.clone())
                    .size(16)
                    .on_link_click(std::convert::identity);
                let link = wrap(
                    paragraph.into(),
                    directory,
                    thread,
                    Uuid::nil(),
                    Message::OpenLink,
                );
                let body = doc.fragment(spans, Pixels(16.0), false, link);
                doc.area("thread", body)
            };
            let mut ui = Interface::new(Size::new(600.0, 320.0)).await?;
            let link = Point::new(15.0, 9.0);
            let press = |button| Event::Mouse(mouse::Event::ButtonPressed(button));
            let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
            ui.prepare(view(), Some((press(mouse::Button::Left), link)));
            let (_, messages) = ui.prepare(view(), Some((release.clone(), link)));
            assert!(matches!(messages.as_slice(), [Message::OpenLink(url)] if url == href));

            let mut select = |label: &str| {
                let (_, messages) = ui.prepare(view(), Some((press(mouse::Button::Right), link)));
                assert!(messages.is_empty());
                let (labels, _) = ui.prepare(view(), None);
                assert!(labels.at(i18n::transcript().open_in_editor).is_none());
                let point = labels.at(label).expect("missing web link menu action");
                ui.prepare(view(), Some((press(mouse::Button::Left), point)));
                ui.prepare(view(), Some((release.clone(), point))).1
            };
            let copied = select(i18n::settings().copy_link);
            assert!(matches!(copied.as_slice(), [Message::Copy(url)] if url == expected));
            let opened = select(i18n::transcript().open_in_system_browser);
            assert!(
                matches!(opened.as_slice(), [Message::OpenExternalLink(url)] if url == expected)
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn right_click_html_preserves_local_and_remote_scope()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice_ui::test_interface::Interface;
        use iced::{
            Point,
            widget::{rich_text, span},
        };
        let root = std::env::current_dir()?;
        for (directory, thread, href, path) in [
            (
                Some(root.as_path()),
                None,
                "sub/demo%20%E9%B8%9F.HTML#L7",
                root.join("sub/demo 鸟.HTML"),
            ),
            (
                None,
                Some("wsl"),
                "file:///home/me/test.htm:2",
                std::path::PathBuf::from("/home/me/test.htm"),
            ),
            (
                None,
                Some("agent"),
                "sandbox:/mnt/data/plot.html",
                std::path::PathBuf::from("plot.html"),
            ),
        ] {
            let view = || {
                wrap(
                    rich_text(vec![span("Preview").link(href.to_owned())])
                        .size(16)
                        .on_link_click(std::convert::identity)
                        .into(),
                    directory,
                    thread,
                    Uuid::nil(),
                    Message::OpenLink,
                )
            };
            let mut ui = Interface::new(Size::new(600.0, 320.0)).await?;
            let link = Point::new(15.0, 9.0);
            let press = |b| Event::Mouse(mouse::Event::ButtonPressed(b));
            let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
            ui.prepare(view(), Some((press(mouse::Button::Left), link)));
            let (_, messages) = ui.prepare(view(), Some((release.clone(), link)));
            assert!(matches!(messages.as_slice(), [Message::OpenLink(url)] if url == href));
            ui.prepare(view(), Some((press(mouse::Button::Right), link)));
            let (labels, _) = ui.prepare(view(), None);
            let open = labels
                .at(i18n::transcript().open_in_browser)
                .ok_or("missing browser action")?;
            assert_eq!(
                labels.at(i18n::transcript().open_in_editor).is_some(),
                directory.is_some()
            );
            ui.prepare(view(), Some((press(mouse::Button::Left), open)));
            let (_, messages) = ui.prepare(view(), Some((release.clone(), open)));
            assert!(
                matches!(messages.as_slice(), [Message::OpenInBrowser { path: target, remote_thread }]
                if target == &path && remote_thread.as_deref() == thread),
                "{messages:?}"
            );
        }
        Ok(())
    }
}
