use super::{Message, Settings, group, separator, setting};
use crate::{
    i18n,
    style::{self, ButtonStyle},
};
pub use ice_desktop_client::keybindings::*;
use ice_ui::Element;
use iced::{
    Center,
    widget::{column, row},
};
use shadcn_iced::{button::Size, kbd::kbd};
pub(super) fn view(settings: &Settings) -> Element<'_, Message> {
    let locale = i18n::current();
    let t = locale.settings();
    let common = locale.common();
    let mut rows = column![];
    for command in COMMANDS {
        let chord = settings.keybindings.label(command);
        let recording = settings.recording_binding == Some(command.id);
        let chord = if recording {
            t.keybinding_press_shortcut
        } else if chord.is_empty() {
            t.keybinding_unassigned
        } else {
            chord
        };
        rows = rows
            .push(setting(
                (command.title)(locale),
                locale.keybinding_default(command.default),
                row![
                    kbd(chord),
                    style::control(
                        if recording {
                            common.cancel
                        } else {
                            t.keybinding_record
                        },
                        ButtonStyle::Quiet
                    )
                    .size(Size::Sm)
                    .on_press(Message::RecordBinding((!recording).then_some(command.id))),
                    style::control(common.clear, ButtonStyle::Quiet)
                        .size(Size::Sm)
                        .on_press(Message::ChangeBinding(command.id, Some(String::new()))),
                    style::control(common.reset, ButtonStyle::Quiet)
                        .size(Size::Sm)
                        .on_press_maybe(
                            settings
                                .keybindings
                                .0
                                .contains_key(command.id)
                                .then_some(Message::ChangeBinding(command.id, None))
                        ),
                ]
                .spacing(7)
                .align_y(Center),
            ))
            .push(separator());
    }
    rows = rows.push(setting(
        t.keybinding_restore_title,
        t.keybinding_restore_desc,
        style::control(t.keybinding_restore_btn, ButtonStyle::Quiet)
            .size(Size::Sm)
            .on_press_maybe((!settings.keybindings.0.is_empty()).then_some(Message::ResetBindings)),
    ));
    group(t.page_keybindings, rows)
}
