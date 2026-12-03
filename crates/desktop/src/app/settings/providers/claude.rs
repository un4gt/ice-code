use super::*;
use shadcn_iced::{
    button::{Button, Variant},
    menu,
    primitive::{Anchored, listbox},
};
use t3coder_core::provider::{claude::IdleCompaction, instance::Settings as Options};

use super::launch::edit;

pub(super) fn usage(
    draft: &Draft,
    options: &Options,
    writable: bool,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let draft = draft.clone();
    detail_row(
        "Usage access",
        Some("Read this instance’s local session history for environment usage.".into()),
        Some(
            switch(options.claude.usage_access)
                .disabled(!writable)
                .on_toggle(move |allowed| edit(&draft, |s| s.claude.usage_access = allowed))
                .into(),
        ),
        cs,
    )
}

pub(in crate::app::settings) fn idle_compaction_select(
    selected: IdleCompaction,
    choices: &[IdleCompaction],
    writable: bool,
    on_select: impl Fn(IdleCompaction) -> SettingsMessage,
) -> Element<'static, SettingsMessage> {
    let trigger = Button::new(
        row![
            text(selected.to_string()).size(TEXT_SM).width(Fill),
            lucide::CHEVRON_DOWN.sized(rem(1.0)),
        ]
        .align_y(Center),
    )
    .variant(Variant::Outline)
    .size(Size::Sm)
    .padding_x(8.0)
    .width(rem(14.0))
    .disabled(!writable);
    if !writable {
        return trigger.into();
    }
    let index = choices.iter().position(|&choice| choice == selected);
    let mut list = listbox::Listbox::new(menu::highlight)
        .highlighted(index)
        .typeahead(true);
    for &choice in choices {
        let label = choice.to_string();
        let mark = (choice == selected).then(|| lucide::CHECK.sized(rem(1.0)));
        list = list
            .item(
                container(
                    row![text(label.clone()).size(TEXT_SM).width(Fill), mark].align_y(Center),
                )
                .padding([4, 8]),
                Some(on_select(choice)),
            )
            .text_value(label);
    }
    Anchored::new(trigger, menu::panel_with(list))
        .match_anchor_width(true)
        .offset(4.0)
        .menu_keys(true)
        .close_on_select(true)
        .modal(true)
        .into()
}
