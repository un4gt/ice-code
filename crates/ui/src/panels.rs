//! Persisted panel layouts shared by settings and the workspace.
use ice_desktop_i18n as i18n;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use shadcn_iced::{Icon, icon::lucide};
use std::path::{Component, PathBuf};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Layout {
    #[default]
    Closed,
    Split,
    Expanded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Surface {
    Terminal,
    Files,
    File(PathBuf),
    Diff,
    PullRequest,
    SideChat(String),
}

impl Surface {
    fn from_saved(value: &str) -> Option<Self> {
        match value {
            "terminal" => Some(Self::Terminal),
            "files" => Some(Self::Files),
            _ if value.starts_with("file:") => {
                let path = PathBuf::from(value.strip_prefix("file:")?);
                (!path.as_os_str().is_empty()
                    && path
                        .components()
                        .all(|part| matches!(part, Component::Normal(_))))
                .then_some(Self::File(path))
            }
            "diff" => Some(Self::Diff),
            "pull-request" => Some(Self::PullRequest),
            _ => value
                .strip_prefix("side-chat:")
                .filter(|id| !id.is_empty())
                .map(|id| Self::SideChat(id.to_owned())),
        }
    }

    pub fn close_id(&self) -> String {
        match self {
            Self::Terminal => "Terminal".to_owned(),
            Self::Files => "Files".to_owned(),
            Self::File(path) => format!("file-{}", path.display()),
            Self::Diff => "Diff".to_owned(),
            Self::PullRequest => "Pull request".to_owned(),
            Self::SideChat(id) => format!("side-chat-{id}"),
        }
    }

    pub fn side_chat_id(&self) -> Option<&str> {
        match self {
            Self::SideChat(id) => Some(id.as_str()),
            _ => None,
        }
    }

    pub fn static_presentation(&self) -> (&'static str, Icon) {
        let pt = i18n::panels();
        match self {
            Self::Terminal => (pt.surface_terminal, lucide::SQUARE_TERMINAL),
            Self::Files => (pt.surface_files, lucide::FILES),
            Self::File(_) => (pt.surface_files, lucide::FILE),
            Self::Diff => (pt.surface_diff, lucide::FILE_DIFF),
            Self::PullRequest => (pt.surface_pull_request, lucide::GIT_PULL_REQUEST),
            Self::SideChat(_) => (pt.surface_side_chat, lucide::MESSAGES_SQUARE),
        }
    }
}

impl Serialize for Surface {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Terminal => serializer.serialize_str("terminal"),
            Self::Files => serializer.serialize_str("files"),
            Self::File(path) => serializer.serialize_str(&format!("file:{}", path.display())),
            Self::Diff => serializer.serialize_str("diff"),
            Self::PullRequest => serializer.serialize_str("pull-request"),
            Self::SideChat(id) => serializer.serialize_str(&format!("side-chat:{id}")),
        }
    }
}

impl<'de> Deserialize<'de> for Surface {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::from_saved(&value)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown surface: {value}")))
    }
}

fn deserialize_surfaces<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Surface>, D::Error> {
    let raw = Vec::<String>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .filter_map(|value| Surface::from_saved(&value))
        .collect())
}

fn deserialize_active_surface<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Surface>, D::Error> {
    let raw = Option::<String>::deserialize(deserializer)?;
    Ok(raw.and_then(|value| Surface::from_saved(&value)))
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Scope {
    pub environment: Uuid,
    pub project: String,
    pub thread: String,
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Tabs {
    #[serde(default)]
    pub layout: Layout,
    #[serde(default, deserialize_with = "deserialize_surfaces")]
    pub opened: Vec<Surface>,
    #[serde(default, deserialize_with = "deserialize_active_surface")]
    pub active: Option<Surface>,
    #[serde(default)]
    pub explorer_open: bool,
    #[serde(default)]
    pub explorer_width: Option<u16>,
}

impl Tabs {
    pub fn open_file(&mut self, path: PathBuf) {
        // File tabs replace the standalone explorer, leaving other files open.
        self.opened.retain(|surface| *surface != Surface::Files);
        self.activate(Surface::File(path));
    }

    pub fn activate(&mut self, surface: Surface) {
        if !self.opened.contains(&surface) {
            self.opened.push(surface.clone());
        }
        self.active = Some(surface);
    }

    pub fn close(&mut self, surface: &Surface) -> bool {
        let Some(index) = self.opened.iter().position(|tab| tab == surface) else {
            return false;
        };
        self.opened.remove(index);
        if self.active.as_ref() == Some(surface) {
            self.active = self
                .opened
                .get(index)
                .or_else(|| self.opened.last())
                .cloned();
        }
        true
    }

    pub fn close_others(&mut self, keep: &Surface) -> Vec<Surface> {
        let mut closed = Vec::new();
        self.opened.retain(|tab| {
            if tab == keep {
                true
            } else {
                closed.push(tab.clone());
                false
            }
        });
        if self.opened.contains(keep) {
            self.active = Some(keep.clone());
        } else {
            self.active = self.opened.first().cloned();
        }
        closed
    }

    pub fn close_all(&mut self) -> Vec<Surface> {
        self.active = None;
        std::mem::take(&mut self.opened)
    }

    pub fn side_chat_ids(&self) -> Vec<&str> {
        self.opened
            .iter()
            .filter_map(Surface::side_chat_id)
            .collect()
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct SavedPanel {
    pub scope: Scope,
    pub tabs: Tabs,
}
