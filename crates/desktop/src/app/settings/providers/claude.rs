use super::*;
use t3coder_core::provider::{claude::IdleCompaction, instance::Settings as Options};

use super::launch::edit;

pub(super) fn usage(
    draft: &Draft,
    options: &Options,
    writable: bool,
    cs: Colors,
    locale: Locale,
) -> Element<'static, SettingsMessage> {
    let t = locale.providers();
    let draft = draft.clone();
    detail_row(
        t.usage_access_title,
        Some(t.usage_access_desc.into()),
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
    locale: Locale,
    on_select: impl Fn(IdleCompaction) -> SettingsMessage + 'static,
) -> Element<'static, SettingsMessage> {
    let mut control = select(Some(selected), on_select);
    for &choice in choices {
        control = control.option(choice, locale.idle_compaction_label(choice));
    }
    control
        .width(rem(14.0))
        .size(SelectSize::Sm)
        .align_item_with_trigger(false)
        .disabled(!writable)
        .into()
}
