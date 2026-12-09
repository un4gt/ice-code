use std::{collections::BTreeMap, mem::discriminant};

use iced::{
    Center, Element,
    keyboard::{Key, Modifiers, key::Named},
    widget::{column, row},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{button::Size, kbd::kbd};

use super::{Message, Settings, group, separator, setting};
use crate::app::{
    i18n::{self, Locale},
    style::{self, ButtonStyle},
    windows::Shortcut,
};

struct Command {
    id: &'static str,
    title: fn(Locale) -> &'static str,
    default: &'static str,
    shortcut: Shortcut,
}

const COMMANDS: &[Command] = &[
    Command {
        id: "search",
        title: |l| l.settings().keybinding_search,
        default: "Ctrl+Shift+F",
        shortcut: Shortcut::Search,
    },
    Command {
        id: "find-in-thread",
        title: |l| l.settings().keybinding_find,
        default: "Ctrl+F",
        shortcut: Shortcut::Find,
    },
    Command {
        id: "command-palette",
        title: |l| l.settings().keybinding_palette,
        default: "Ctrl+K",
        shortcut: Shortcut::Palette,
    },
    Command {
        id: "file-picker",
        title: |l| l.settings().keybinding_file_picker,
        default: "Ctrl+P",
        shortcut: Shortcut::FilePicker,
    },
    Command {
        id: "new-thread",
        title: |l| l.settings().keybinding_new_thread,
        default: "Ctrl+N",
        shortcut: Shortcut::NewThread,
    },
    Command {
        id: "open-project",
        title: |l| l.settings().keybinding_open_project,
        default: "Ctrl+O",
        shortcut: Shortcut::OpenFolder,
    },
    Command {
        id: "sidebar",
        title: |l| l.settings().keybinding_sidebar,
        default: "Ctrl+B",
        shortcut: Shortcut::Sidebar,
    },
    Command {
        id: "right-panel",
        title: |l| l.settings().keybinding_right_panel,
        default: "Ctrl+Alt+B",
        shortcut: Shortcut::RightPanel,
    },
    Command {
        id: "right-panel-expand",
        title: |l| l.settings().keybinding_right_panel_expand,
        default: "Ctrl+Alt+E",
        shortcut: Shortcut::RightPanelExpand,
    },
    Command {
        id: "diff",
        title: |l| l.settings().keybinding_diff,
        default: "Ctrl+D",
        shortcut: Shortcut::Diff,
    },
    Command {
        id: "thread-details",
        title: |l| l.settings().keybinding_thread_details,
        default: "Ctrl+Shift+B",
        shortcut: Shortcut::Details,
    },
    Command {
        id: "terminal",
        title: |l| l.settings().keybinding_terminal,
        default: "Ctrl+J",
        shortcut: Shortcut::Terminal,
    },
    Command {
        id: "settings",
        title: |l| l.settings().keybinding_settings,
        default: "Ctrl+,",
        shortcut: Shortcut::Settings,
    },
    Command {
        id: "usage",
        title: |l| l.settings().keybinding_usage,
        default: "Ctrl+U",
        shortcut: Shortcut::Usage,
    },
    Command {
        id: "model-picker",
        title: |l| l.settings().keybinding_model_picker,
        default: Shortcut::MODEL_PICKER_LABEL,
        shortcut: Shortcut::ModelPicker,
    },
    Command {
        id: "back",
        title: |l| l.settings().keybinding_back,
        default: "Alt+Left",
        shortcut: Shortcut::Back,
    },
    Command {
        id: "forward",
        title: |l| l.settings().keybinding_forward,
        default: "Alt+Right",
        shortcut: Shortcut::Forward,
    },
    Command {
        id: "previous-thread",
        title: |l| l.settings().keybinding_previous_thread,
        default: "Ctrl+Shift+[",
        shortcut: Shortcut::PreviousThread,
    },
    Command {
        id: "next-thread",
        title: |l| l.settings().keybinding_next_thread,
        default: "Ctrl+Shift+]",
        shortcut: Shortcut::NextThread,
    },
];

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(in crate::app) struct Keybindings(pub(super) BTreeMap<String, String>);

impl Keybindings {
    fn label<'a>(&'a self, command: &Command) -> &'a str {
        self.0
            .get(command.id)
            .map_or(command.default, String::as_str)
    }

    pub(in crate::app) fn chord_for(&self, id: &str) -> Option<&str> {
        COMMANDS
            .iter()
            .find(|command| command.id == id)
            .map(|command| self.label(command))
    }

    pub(in crate::app) fn shortcut(&self, key: &Key, modifiers: Modifiers) -> Option<Shortcut> {
        if let Some(label) = chord(key, modifiers)
            && let Some(command) = COMMANDS.iter().find(|command| self.label(command) == label)
        {
            return Some(command.shortcut);
        }
        Shortcut::from_key(key, modifiers).filter(|shortcut| {
            !COMMANDS.iter().any(|command| {
                self.0.contains_key(command.id)
                    && discriminant(&command.shortcut) == discriminant(shortcut)
            })
        })
    }

    pub(in crate::app) fn jump_label(&self, slot: usize) -> Option<String> {
        if slot > 9 {
            return None;
        }
        let digit = Key::Character(slot.to_string().into());
        matches!(
            self.shortcut(&digit, Modifiers::COMMAND),
            Some(Shortcut::NumberedJump(_))
        )
        .then(|| {
            format!(
                "{}+{slot}",
                if cfg!(target_os = "macos") {
                    "⌘"
                } else {
                    "Ctrl"
                }
            )
        })
    }

    pub(super) fn conflict(&self, id: &str, chord: &str) -> Option<&'static str> {
        let locale = i18n::current();
        COMMANDS
            .iter()
            .find(|command| command.id != id && self.label(command) == chord)
            .map(|command| (command.title)(locale))
    }
}

pub(super) fn chord(key: &Key, modifiers: Modifiers) -> Option<String> {
    let key = match key.as_ref() {
        Key::Character("{") if modifiers.shift() => "[".into(),
        Key::Character("}") if modifiers.shift() => "]".into(),
        Key::Character(key) if !key.trim().is_empty() => key.to_uppercase(),
        Key::Named(Named::ArrowLeft) => "Left".into(),
        Key::Named(Named::ArrowRight) => "Right".into(),
        Key::Named(Named::ArrowUp) => "Up".into(),
        Key::Named(Named::ArrowDown) => "Down".into(),
        Key::Named(Named::Space) => "Space".into(),
        Key::Named(Named::Home) => "Home".into(),
        Key::Named(Named::End) => "End".into(),
        Key::Named(Named::PageUp) => "PageUp".into(),
        Key::Named(Named::PageDown) => "PageDown".into(),
        Key::Named(Named::Delete) => "Delete".into(),
        Key::Named(Named::F1) => "F1".into(),
        Key::Named(Named::F2) => "F2".into(),
        Key::Named(Named::F3) => "F3".into(),
        Key::Named(Named::F4) => "F4".into(),
        Key::Named(Named::F5) => "F5".into(),
        Key::Named(Named::F6) => "F6".into(),
        Key::Named(Named::F7) => "F7".into(),
        Key::Named(Named::F8) => "F8".into(),
        Key::Named(Named::F9) => "F9".into(),
        Key::Named(Named::F10) => "F10".into(),
        Key::Named(Named::F11) => "F11".into(),
        Key::Named(Named::F12) => "F12".into(),
        _ => return None,
    };
    let mut parts = Vec::new();
    if modifiers.control() {
        parts.push("Ctrl");
    }
    if modifiers.alt() {
        parts.push("Alt");
    }
    if modifiers.shift() {
        parts.push("Shift");
    }
    if modifiers.logo() {
        parts.push("Super");
    }
    parts.push(&key);
    Some(parts.join("+"))
}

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
