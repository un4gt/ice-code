use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use super::{Action, Message as SettingsMessage, Settings, group_keyed, separator, setting};
use crate::{
    i18n,
    style::{self, ButtonStyle, Colors},
    syntax,
};
use ice_ui::Element;
use iced::{
    Center, Task,
    widget::{column, container, row},
};

#[derive(Clone, Debug)]
pub enum Message {
    SetInstalled(&'static str, bool),
    Finished(&'static str, Result<(), String>),
}

pub(super) struct State {
    directory: PathBuf,
    installed: BTreeSet<&'static str>,
    pending: HashMap<&'static str, bool>,
}

impl State {
    pub(super) fn load(userdata: &Path) -> Self {
        let directory = syntax::directory(userdata);
        let installed = syntax::PACKAGES
            .iter()
            .filter(|package| package.installed(&directory))
            .map(|package| package.id)
            .collect();
        Self {
            directory,
            installed,
            pending: HashMap::new(),
        }
    }

    pub(super) fn view(&self, colors: Colors) -> Element<'_, SettingsMessage> {
        let locale = i18n::current();
        let t = locale.settings();
        let common = locale.common();
        let builtin = syntax::builtin_names().collect::<Vec<_>>().join(", ");
        let mut downloads = column![];
        for (index, package) in syntax::PACKAGES.iter().enumerate() {
            let installed = self.installed.contains(package.id);
            let pending = self.pending.get(package.id);
            let label = match pending {
                Some(true) => t.languages_downloading,
                Some(false) => t.languages_removing,
                None if installed => common.remove,
                None => t.languages_download,
            };
            let formats = package
                .extensions
                .iter()
                .map(|suffix| format!(".{suffix}"))
                .collect::<Vec<_>>()
                .join(", ");
            let controls =
                row![
                    installed.then(|| {
                        style::ui_text(t.languages_installed)
                            .size(style::scaled(12.0))
                            .color(colors.muted)
                    }),
                    style::control(label, ButtonStyle::Plain).on_press_maybe(
                        pending.is_none().then_some(SettingsMessage::Language(
                            Message::SetInstalled(package.id, !installed)
                        ))
                    ),
                ]
                .spacing(7)
                .align_y(Center);
            if index > 0 {
                downloads = downloads.push(separator());
            }
            downloads = downloads.push(setting(
                package.label,
                format!("{formats} · v{}", package.version),
                controls,
            ));
        }
        column![
            group_keyed(
                "Built-in languages",
                t.languages_builtin_group,
                container(
                    style::ui_text(builtin)
                        .size(style::scaled(13.0))
                        .color(colors.muted),
                )
                .padding([10, 12])
            ),
            (!syntax::PACKAGES.is_empty()).then(|| group_keyed(
                "Downloadable languages",
                t.languages_downloadable_group,
                downloads,
            )),
        ]
        .spacing(24)
        .into()
    }
}

impl Settings {
    pub(super) fn update_language(&mut self, message: Message) -> Action {
        let languages = &mut self.languages;
        match message {
            Message::SetInstalled(id, install) => {
                let Some(package) = syntax::PACKAGES.iter().find(|package| package.id == id) else {
                    return Action::None;
                };
                if languages.pending.contains_key(id) || languages.installed.contains(id) == install
                {
                    return Action::None;
                }
                let directory = languages.directory.clone();
                languages.pending.insert(id, install);
                Action::Task(Task::perform(
                    async move {
                        if install {
                            package.install(directory).await
                        } else {
                            ice_desktop_platform::blocking(move || package.remove(&directory)).await
                        }
                    },
                    move |result| SettingsMessage::Language(Message::Finished(id, result)),
                ))
            }
            Message::Finished(id, result) => {
                let Some(installed) = languages.pending.remove(id) else {
                    return Action::None;
                };
                if let Err(error) = result {
                    self.set_error(format!(
                        "Could not {} the language package: {error}",
                        if installed { "download" } else { "remove" }
                    ));
                    return Action::None;
                }
                if installed {
                    languages.installed.insert(id);
                } else {
                    languages.installed.remove(id);
                }
                Action::LanguageChanged(id)
            }
        }
    }
}
