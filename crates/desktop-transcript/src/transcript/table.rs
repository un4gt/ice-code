//! Table actions use the message source so horizontal scrolling and text selection
//! never affect which rows reach the clipboard.
use std::{cell::Cell, io, rc::Rc};

use ice_ui::tooltip::tooltip;
use ice_ui::{
    Element,
    menu::{dropdown_menu, item, menu},
};
use iced::{Task, alignment::Horizontal};
use shadcn_iced::{icon::lucide, primitive::Align};
use uuid::Uuid;

use super::{Colors, Message, hover_reveal::HoverReveal};
use crate::{
    i18n,
    style::{self, ButtonStyle},
};

mod export;
mod window;
pub(super) use window::TableCache;
#[cfg(windows)]
mod image;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    message: Uuid,
    index: usize,
}

#[derive(Clone, Copy, Debug)]
pub enum Format {
    Markdown,
    Csv,
    Html,
    Chat,
    #[cfg(windows)]
    Png,
}

#[derive(Clone, Default)]
pub(super) struct Controls<'a> {
    source: &'a str,
    // A visualization can split one reply across several Markdown viewers.
    next: Rc<Cell<usize>>,
    next_code: Rc<Cell<usize>>,
    copied: Option<Key>,
}

impl<'a> Controls<'a> {
    pub(super) fn code_id(&self, message: Uuid) -> super::windowing::BlockId {
        let index = self.next_code.get();
        self.next_code.set(index + 1);
        super::windowing::BlockId::Code(message, index)
    }
    pub(super) fn new(source: &'a str, copied: Option<Key>) -> Self {
        Self {
            source,
            copied,
            ..Default::default()
        }
    }

    pub(super) fn wrap(
        &self,
        body: Element<'a, Message>,
        message: Uuid,
        colors: Colors,
    ) -> Element<'a, Message> {
        let index = self.next.get();
        self.next.set(index + 1);
        let key = Key { message, index };
        let copied = self.copied == Some(key);
        let tt = i18n::transcript();
        let (icon, label) = if copied {
            (lucide::CHECK, tt.table_copied)
        } else {
            (lucide::COPY, tt.copy_table)
        };
        let trigger = style::control_with(
            icon.sized(14)
                .color(if copied { colors.accent } else { colors.muted }),
            ButtonStyle::Quiet,
        )
        .size(shadcn_iced::button::Size::IconSm);
        let options = menu()
            .item(item(tt.table_markdown).on_select(Format::Markdown))
            .item(item(tt.table_csv).on_select(Format::Csv))
            .item(item(tt.table_html).on_select(Format::Html))
            .item(item(tt.table_chat).on_select(Format::Chat));
        #[cfg(windows)]
        let options = options.item(item(tt.table_png).on_select(Format::Png));
        let button: Element<'a, Format> = dropdown_menu(tooltip(trigger, label), options)
            .align(Align::End)
            .into();
        let source = self.source;
        HoverReveal::new(
            body,
            button.map(move |format| Message::CopyTable(key, format, source.to_owned())),
        )
        .align(Horizontal::Right)
        .always_visible(copied)
        .into()
    }
}

pub(super) fn copy(key: Key, format: Format, source: String) -> Task<Message> {
    Task::perform(
        ice_desktop_platform::blocking(move || {
            let table = export::Table::parse(&source, key.index)
                .ok_or_else(|| io::Error::other(i18n::transcript().table_copy_failed))?;
            let (text, rich) = match format {
                Format::Markdown => (table.markdown(), None),
                Format::Csv => (table.csv(), None),
                Format::Html => (table.html(), None),
                Format::Chat => {
                    let (text, html) = table.chat()?;
                    (text, Some(html))
                }
                #[cfg(windows)]
                Format::Png => {
                    ice_desktop_platform::clipboard::write_image(&image::render(&table)?)?;
                    return Ok(None);
                }
            };
            #[cfg(windows)]
            {
                let html = if matches!(format, Format::Html) {
                    Some(text.as_str())
                } else {
                    rich.as_deref()
                };
                ice_desktop_platform::clipboard::write_text(&text, html)?;
                Ok(None::<String>)
            }
            #[cfg(not(windows))]
            {
                // Iced exposes a text-only clipboard on Linux.
                drop(rich);
                Ok(Some(text))
            }
        }),
        |result| result,
    )
    .then(move |result| match result {
        Ok(text) => {
            let done = Task::done(Message::TableCopied(key));
            match text {
                Some(text) => iced::clipboard::write(text).chain(done),
                None => done,
            }
        }
        Err(error) => Task::done(Message::TableCopyFailed(error)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice_ui::test_interface::{Interface, Labels};
    use iced::{Event, Point, Size, advanced::clipboard, mouse, widget::Space, window};
    use iced_runtime::{UserInterface, user_interface};

    #[tokio::test]
    async fn copy_menu_requires_click_and_survives_redraws_until_dismissed()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut interface = Interface::new(Size::new(520.0, 380.0)).await?;
        let view = Controls::new("a|b", None).wrap(
            Space::new().width(iced::Fill).height(80).into(),
            Uuid::nil(),
            style::Appearance::Light.colors(),
        );
        // A modal overlay makes the base cursor unavailable during redraws.
        // Route events through iced so that the trigger sees the same cursor as in the app.
        let mut ui = UserInterface::build(
            view,
            interface.viewport,
            user_interface::Cache::new(),
            &mut interface.renderer,
        );
        let mut step = |event, position| {
            let mut messages = Vec::new();
            let _ = ui.update(
                &[event],
                mouse::Cursor::Available(position),
                &mut interface.renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            let mut labels = Labels::default();
            ui.operate(&interface.renderer, &mut labels);
            (labels.at(i18n::transcript().table_csv), messages)
        };
        let left = mouse::Button::Left;
        let press = Event::Mouse(mouse::Event::ButtonPressed(left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(left));
        let hover = |position| Event::Mouse(mouse::Event::CursorMoved { position });
        let redraw = || Event::Window(window::Event::RedrawRequested(iced::time::Instant::now()));
        let table = Point::new(200.0, 40.0);
        let footer = Point::new(180.0, 92.0);
        let button = Point::new(508.0, 92.0);
        let outside = Point::new(16.0, 300.0);
        for position in [table, footer, button] {
            assert!(step(hover(position), position).0.is_none());
            assert!(step(redraw(), position).0.is_none());
        }
        assert!(step(press.clone(), footer).0.is_none());
        step(release.clone(), footer);

        step(hover(button), button);
        // Rest on the icon long enough for its tooltip, without opening the format menu.
        let later = iced::time::Instant::now() + iced::time::Duration::from_secs(1);
        assert!(
            step(Event::Window(window::Event::RedrawRequested(later)), button)
                .0
                .is_none()
        );
        step(press.clone(), button);
        let csv = step(release.clone(), button).0.ok_or("missing copy menu")?;
        let frames = [button, button, table, table, footer, footer]
            .map(|position| step(redraw(), position).0);
        assert_eq!(
            frames,
            [Some(csv); 6],
            "menu visibility changed between redraws"
        );
        for position in [button, table, csv] {
            step(hover(position), position);
            assert_eq!(step(redraw(), position).0, Some(csv));
        }
        step(press.clone(), outside);
        step(release.clone(), outside);
        for position in [table, footer, button] {
            step(hover(position), position);
            assert!(
                step(redraw(), position).0.is_none(),
                "dismissed menu reopened on hover"
            );
        }

        step(press.clone(), button);
        step(release.clone(), button);
        step(hover(csv), csv);
        assert_eq!(step(redraw(), csv).0, Some(csv));
        step(press, csv);
        let (menu, messages) = step(release, csv);
        assert!(menu.is_none());
        assert!(
            matches!(messages.as_slice(), [Message::CopyTable(Key { index: 0, .. }, Format::Csv, source)] if source == "a|b"),
            "{messages:?}"
        );
        step(hover(table), table);
        assert!(step(redraw(), table).0.is_none());
        Ok(())
    }
}
