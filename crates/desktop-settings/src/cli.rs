#[cfg(windows)]
pub(super) use ice_desktop_platform::cli::uninstall_for_userdata;
use ice_desktop_platform::cli::{Paths, Snapshot, add_to_path, detect, install, uninstall};
use iced::{Element, Task, widget::row};
use shadcn_iced::button::Size as ButtonSize;
use std::{io, path::Path};

use super::{Action, Message as SettingsMessage, Settings, setting_keyed};
use crate::{
    i18n,
    style::{self, ButtonStyle},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    Install,
    Uninstall,
    AddToPath,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Install,
    Uninstall,
    AddToPath,
    Loaded(Result<Snapshot, String>),
    Finished(ActionKind, Result<Snapshot, String>),
}

pub(super) struct State {
    paths: Paths,
    snapshot: Snapshot,
    loaded: bool,
    busy: Option<ActionKind>,
}

impl State {
    pub(super) fn new(userdata: &Path) -> Self {
        Self {
            paths: Paths::from_userdata(userdata),
            snapshot: Snapshot::default(),
            loaded: false,
            busy: None,
        }
    }

    pub(super) fn refresh(&self) -> Task<SettingsMessage> {
        let paths = self.paths.clone();
        Task::perform(
            ice_desktop_platform::blocking(move || Ok(detect(&paths))),
            |snapshot| SettingsMessage::CliCommand(Message::Loaded(snapshot)),
        )
    }

    pub(super) fn view(&self) -> Element<'_, SettingsMessage> {
        let locale = i18n::current();
        let t = locale.settings();
        let common = locale.common();
        let installed = self.snapshot.installed_path.is_some();

        let description = if !self.loaded {
            t.cli_checking.to_owned()
        } else if let Some(shadowed) = &self.snapshot.shadowed_by {
            locale.cli_shadowed_desc(&shadowed.display().to_string())
        } else if let Some(installed_path) = &self.snapshot.installed_path {
            let path = installed_path.display().to_string();
            if self.snapshot.on_path {
                locale.cli_installed_on_path_desc(&path)
            } else if let Some(setup) = &self.snapshot.path_setup {
                if setup.added {
                    locale.cli_installed_profile_added_desc(&path, &setup.display_file)
                } else {
                    locale.cli_installed_off_path_desc(&path)
                }
            } else {
                locale.cli_installed_manual_path_desc(&path)
            }
        } else if self.snapshot.bundled.is_none() {
            t.cli_missing_bundled_desc.to_owned()
        } else {
            t.cli_install_desc.to_owned()
        };

        let show_add_to_path = installed
            && self
                .snapshot
                .path_setup
                .as_ref()
                .is_some_and(|setup| !setup.added);

        let primary_label = match self.busy {
            Some(ActionKind::Install) => t.cli_installing,
            Some(ActionKind::Uninstall) => t.cli_removing,
            Some(ActionKind::AddToPath) => t.cli_updating_path,
            None if installed => common.remove,
            None => t.cli_install,
        };

        let can_run_primary = self.loaded
            && self.busy.is_none()
            && if installed {
                true
            } else {
                self.snapshot.bundled.is_some() && self.snapshot.shadowed_by.is_none()
            };

        let primary_message = if installed {
            SettingsMessage::CliCommand(Message::Uninstall)
        } else {
            SettingsMessage::CliCommand(Message::Install)
        };

        let controls = row![
            show_add_to_path.then(|| {
                style::control(t.cli_add_to_path, ButtonStyle::Quiet)
                    .size(ButtonSize::Sm)
                    .disabled(self.busy.is_some())
                    .on_press_maybe(
                        self.busy
                            .is_none()
                            .then_some(SettingsMessage::CliCommand(Message::AddToPath)),
                    )
            }),
            style::control(primary_label, ButtonStyle::Quiet)
                .size(ButtonSize::Sm)
                .disabled(!can_run_primary)
                .on_press_maybe(can_run_primary.then_some(primary_message)),
        ]
        .spacing(6);

        setting_keyed("Command line", t.cli_command_title, description, controls)
    }
}

impl Settings {
    pub(super) fn update_cli_command(&mut self, message: Message) -> Action {
        match message {
            Message::Loaded(result) => {
                if let Ok(snapshot) = result {
                    self.cli_command.snapshot = snapshot;
                }
                self.cli_command.loaded = true;
                Action::None
            }
            Message::Install => self.run_cli_action(ActionKind::Install),
            Message::Uninstall => self.run_cli_action(ActionKind::Uninstall),
            Message::AddToPath => self.run_cli_action(ActionKind::AddToPath),
            Message::Finished(kind, result) => {
                self.cli_command.busy = None;
                match result {
                    Ok(snapshot) => {
                        self.cli_command.snapshot = snapshot;
                        self.cli_command.loaded = true;
                    }
                    Err(error) => {
                        let prefix = match kind {
                            ActionKind::Install => "Could not install the `ice` CLI",
                            ActionKind::Uninstall => "Could not remove the `ice` CLI",
                            ActionKind::AddToPath => "Could not add `ice` to PATH",
                        };
                        self.set_error(format!("{prefix}: {error}"));
                    }
                }
                Action::None
            }
        }
    }

    fn run_cli_action(&mut self, kind: ActionKind) -> Action {
        if self.cli_command.busy.is_some() {
            return Action::None;
        }
        self.cli_command.busy = Some(kind);
        let paths = self.cli_command.paths.clone();
        Action::Task(Task::perform(
            ice_desktop_platform::blocking(move || {
                match kind {
                    ActionKind::Install => install(&paths),
                    ActionKind::Uninstall => uninstall(&paths),
                    ActionKind::AddToPath => add_to_path(&paths),
                }
                .map_err(io::Error::other)
            }),
            move |result| SettingsMessage::CliCommand(Message::Finished(kind, result)),
        ))
    }
}
