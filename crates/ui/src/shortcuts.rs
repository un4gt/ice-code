//! Desktop keyboard actions shared by keybindings and focused widgets.
use crate::usage::{Metric, Period};
use iced::keyboard::{Key, Modifiers, key::Named};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceKind {
    Terminal,
    Files,
    Diff,
    PullRequest,
    SideChat,
}

impl SurfaceKind {
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "t" => Some(Self::Terminal),
            "f" => Some(Self::Files),
            "d" => Some(Self::Diff),
            "p" => Some(Self::PullRequest),
            "s" => Some(Self::SideChat),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Shortcut {
    Search,
    Find,
    Palette,
    FilePicker,
    NewThread,
    OpenFolder,
    Sidebar,
    RightPanel,
    RightPanelExpand,
    Diff,
    Details,
    Terminal,
    Surface(SurfaceKind),
    Settings,
    Usage,
    UsageMetric(Metric),
    UsagePeriod(Period),
    ModelPicker,
    NumberedJump(u8),
    ModelPickerStep(bool),
    Back,
    Forward,
    PreviousThread,
    NextThread,
    Escape,
}

impl Shortcut {
    pub const MODEL_PICKER_LABEL: &str = "Ctrl+Shift+M";

    pub fn from_usage_key(key: &Key, modifiers: Modifiers) -> Option<Self> {
        if modifiers.is_empty() {
            let metric = match key.as_ref() {
                Key::Character("c") => Metric::Cost,
                Key::Character("t") => Metric::Tokens,
                _ => return None,
            };
            return Some(Self::UsageMetric(metric));
        }
        if modifiers.command() && modifiers.shift() && !modifiers.alt() {
            let period = match key.as_ref() {
                Key::Character("1" | "!") => Period::Day,
                Key::Character("2" | "@") => Period::Week,
                Key::Character("3" | "#") => Period::Month,
                Key::Character("4" | "$") => Period::Quarter,
                _ => return None,
            };
            return Some(Self::UsagePeriod(period));
        }
        None
    }

    pub fn from_key(key: &Key, modifiers: Modifiers) -> Option<Self> {
        if modifiers.command() && modifiers.alt() && !modifiers.shift() {
            return match key.as_ref() {
                Key::Character("b" | "B") => Some(Self::RightPanel),
                Key::Character("e" | "E") => Some(Self::RightPanelExpand),
                _ => None,
            };
        }
        if modifiers.command() && !modifiers.alt() {
            return match (key.as_ref(), modifiers.shift()) {
                (Key::Character("f"), false) => Some(Self::Find),
                (Key::Character("k"), false) => Some(Self::Palette),
                (Key::Character("p"), false) => Some(Self::FilePicker),
                (Key::Character("f" | "F"), true) => Some(Self::Search),
                (Key::Character("n"), false) => Some(Self::NewThread),
                (Key::Character("o"), false) => Some(Self::OpenFolder),
                (Key::Character("b" | "B"), false) => Some(Self::Sidebar),
                (Key::Character("b" | "B"), true) => Some(Self::Details),
                (Key::Character("d" | "D"), false) => Some(Self::Diff),
                (Key::Character("j"), false) => Some(Self::Terminal),
                (Key::Character(","), false) => Some(Self::Settings),
                (Key::Character("u" | "U"), _) => Some(Self::Usage),
                (Key::Character("m" | "M"), true) => Some(Self::ModelPicker),
                (Key::Character("["), false) => Some(Self::Back),
                (Key::Character("]"), false) => Some(Self::Forward),
                (Key::Character("[" | "{"), true) => Some(Self::PreviousThread),
                (Key::Character("]" | "}"), true) => Some(Self::NextThread),
                (
                    Key::Character(digit @ ("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")),
                    false,
                ) if modifiers == Modifiers::COMMAND => {
                    Some(Self::NumberedJump(digit.as_bytes()[0] - b'1'))
                }
                _ => None,
            };
        }
        match (key.as_ref(), modifiers.alt()) {
            (Key::Named(Named::ArrowLeft), true) => Some(Self::Back),
            (Key::Named(Named::ArrowRight), true) => Some(Self::Forward),
            (Key::Named(Named::ArrowDown), false) if !modifiers.shift() => {
                Some(Self::ModelPickerStep(true))
            }
            (Key::Named(Named::ArrowUp), false) if !modifiers.shift() => {
                Some(Self::ModelPickerStep(false))
            }
            (Key::Named(Named::Escape), false) => Some(Self::Escape),
            _ => None,
        }
    }
}
