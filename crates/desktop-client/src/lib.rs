//! Shared desktop data, transport and presentation used by multiple views.
use ice_desktop_i18n as i18n;
use ice_desktop_platform::DraftFile;
use ice_ui::style;
use iced::widget::markdown;
use uuid::Uuid;

pub mod file_mention;
pub mod gallery;
pub mod images;
pub mod keybindings;
pub mod patch;
pub mod preferences;
pub mod remote;
pub mod requests;
pub mod skills;
pub mod typography;

pub fn short(label: &str, max: usize) -> String {
    let mut chars = label.chars();
    let mut short: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}

pub struct DraftRow<'a> {
    pub id: &'a str,
    pub project: &'a str,
    pub preview: String,
    pub active: bool,
    pub can_discard: bool,
}

/// The transcript measures the selected line when iced builds its overlays.
/// The comment popup reads it during overlay layout, after scrolling and reflow.
pub struct CitationSource<'a> {
    pub citation: &'a ice::prompt_context::Citation,
    pub bounds: &'a std::cell::Cell<Option<iced::Rectangle>>,
}

pub struct PendingMessage {
    pub thread: String,
    pub id: String,
    pub key: Uuid,
    pub prompt: String,
    pub document: std::cell::OnceCell<markdown::Content>,
    pub time: String,
    pub files: Vec<DraftFile>,
}
