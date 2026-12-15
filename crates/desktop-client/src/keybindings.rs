use ice_desktop_i18n::{self as i18n, Locale};
use ice_ui::shortcuts::{Shortcut, SurfaceKind};
use iced::keyboard::{Key, Modifiers, key::Named};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, mem::discriminant};
pub struct Command {
    pub id: &'static str,
    pub title: fn(Locale) -> &'static str,
    pub default: &'static str,
    pub shortcut: Shortcut,
}

pub const COMMANDS: &[Command] = &[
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
pub struct Keybindings(pub BTreeMap<String, String>);

impl Keybindings {
    pub fn label<'a>(&'a self, command: &Command) -> &'a str {
        self.0
            .get(command.id)
            .map_or(command.default, String::as_str)
    }

    pub fn shortcut(&self, key: &Key, modifiers: Modifiers) -> Option<Shortcut> {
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

    pub fn jump_label(&self, slot: usize) -> Option<String> {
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

    pub fn conflict(&self, id: &str, chord: &str) -> Option<&'static str> {
        let locale = i18n::current();
        COMMANDS
            .iter()
            .find(|command| command.id != id && self.label(command) == chord)
            .map(|command| (command.title)(locale))
    }
}

pub fn chord(key: &Key, modifiers: Modifiers) -> Option<String> {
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

#[derive(Clone, Debug)]
pub struct KeyPress {
    pub key: Key,
    pub modifiers: Modifiers,
    pub repeat: bool,
    pub captured: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ShortcutContext {
    pub usage_open: bool,
    pub find_bar_open: bool,
    pub palette_open: bool,
}

impl KeyPress {
    pub fn shortcut(
        &self,
        keybindings: &Keybindings,
        context: ShortcutContext,
    ) -> Option<Shortcut> {
        let shortcut = keybindings.shortcut(&self.key, self.modifiers);
        // The modal layer captures keyboard events. Its own shortcuts still need routing.
        if context.usage_open
            && let Some(shortcut) = shortcut
                .filter(|shortcut| matches!(shortcut, Shortcut::Usage))
                .or_else(|| Shortcut::from_usage_key(&self.key, self.modifiers))
        {
            return (!self.repeat).then_some(shortcut);
        }
        let shortcut = shortcut.or_else(|| match self.key.as_ref() {
            Key::Character(key) if self.modifiers.is_empty() => {
                SurfaceKind::from_key(key).map(Shortcut::Surface)
            }
            _ => None,
        })?;
        (!self.captured
            || (context.find_bar_open && matches!(shortcut, Shortcut::Escape | Shortcut::Find))
            || (context.palette_open
                && matches!(shortcut, Shortcut::Palette | Shortcut::FilePicker))
            || matches!(
                shortcut,
                Shortcut::ModelPickerStep(_)
                    | Shortcut::Terminal
                    | Shortcut::Sidebar
                    | Shortcut::RightPanel
                    | Shortcut::RightPanelExpand
                    | Shortcut::Details
                    | Shortcut::PreviousThread
                    | Shortcut::NextThread
            ))
        .then_some(shortcut)
    }
}
