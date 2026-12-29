//! Display data and commands shared by the settings page and the sidebar.
//! The updater keeps the native release and installer handles.

use ice_desktop_i18n::{self as i18n, updates::Channel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Check,
    Download,
    /// Open the confirmation dialog from an icon or a deferred update.
    Restart,
    RestartNow,
    Later,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Checking,
    Current,
    Downloading(u8),
    Ready,
    Confirming,
    Installing,
}

impl Phase {
    pub fn can_change_channel(self) -> bool {
        matches!(self, Self::Idle | Self::Current | Self::Checking)
    }
}

pub struct ReleaseInfo {
    pub version: String,
    pub notes_url: String,
    pub downloaded: bool,
    pub apply_on_startup: bool,
}

pub struct Status {
    pub enabled: bool,
    pub channel: Channel,
    pub phase: Phase,
    pub available: Option<ReleaseInfo>,
    pub error: Option<String>,
}

impl Status {
    pub fn disabled(channel: Channel) -> Self {
        Self {
            enabled: false,
            channel,
            phase: Phase::Idle,
            available: None,
            error: None,
        }
    }

    pub fn confirming(&self) -> bool {
        self.phase == Phase::Confirming
    }

    pub fn channel(&self) -> Channel {
        self.channel
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn can_change_channel(&self) -> bool {
        self.enabled
            && self.phase.can_change_channel()
            && !self
                .available
                .as_ref()
                .is_some_and(|release| release.apply_on_startup)
    }

    fn has_download(&self) -> bool {
        self.available
            .as_ref()
            .is_some_and(|release| release.downloaded)
    }

    pub fn action(&self) -> Option<Command> {
        if !self.enabled || !matches!(self.phase, Phase::Idle | Phase::Current | Phase::Ready) {
            return None;
        }
        Some(match &self.available {
            Some(version) if version.downloaded => Command::Restart,
            Some(_) => Command::Download,
            None => Command::Check,
        })
    }

    pub fn label(&self) -> &'static str {
        let t = i18n::updates();
        match self.phase {
            Phase::Checking => t.checking,
            Phase::Downloading(_) => t.downloading,
            Phase::Ready => t.restart_now,
            Phase::Confirming => t.confirm_restart,
            Phase::Installing => t.restarting,
            _ if self.has_download() => t.restart_to_update,
            _ if self.available.is_some() => t.download_update,
            _ => t.check_for_updates,
        }
    }

    pub fn notes_url(&self) -> Option<&str> {
        self.available
            .as_ref()
            .map(|release| release.notes_url.as_str())
    }

    pub fn sidebar_label(&self) -> Option<String> {
        match self.phase {
            Phase::Downloading(percent) => Some(format!("{percent}%")),
            _ if self.available.is_some() => Some(self.label().to_owned()),
            _ => None,
        }
    }

    pub fn description(&self) -> String {
        let locale = i18n::current();
        let t = locale.updates();
        if !self.enabled {
            return t.unavailable_for_build.to_owned();
        }
        if let Some(error) = &self.error {
            return error.clone();
        }
        match self.phase {
            Phase::Checking => locale.update_checking_channel(self.channel),
            Phase::Downloading(percent) => locale.update_downloading_percent(percent),
            Phase::Installing => t.preparing_restart.to_owned(),
            _ if let Some(release) = &self.available => {
                if release.apply_on_startup {
                    locale.update_ready_on_startup(&release.version)
                } else if release.downloaded {
                    locale.update_ready_to_install(&release.version)
                } else {
                    locale.update_available(&release.version)
                }
            }
            Phase::Current => locale.update_up_to_date(self.channel),
            _ => locale.update_check_channel(self.channel),
        }
    }
}
