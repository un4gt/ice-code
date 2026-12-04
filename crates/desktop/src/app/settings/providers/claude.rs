use super::*;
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
    on_select: impl Fn(IdleCompaction) -> SettingsMessage + 'static,
) -> Element<'static, SettingsMessage> {
    select(Some(selected), on_select)
        .options(choices.iter().copied())
        .width(rem(14.0))
        .size(SelectSize::Sm)
        .align_item_with_trigger(false)
        .disabled(!writable)
        .into()
}
