use std::{fmt, time::Duration};

use iced::{Element, Fill, Subscription, Task, futures::stream, widget::Space};
use shadcn_iced::{button::Size, dialog::dialog};
use t3coder_core::orchestration::Workspace;
use tokio::sync::watch;

use super::{
    style::{self, ButtonStyle},
    updater::{self, Channel, Download, Release},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Check,
    Download,
    Restart,
}

#[derive(Debug)]
pub(super) enum Event {
    Poll,
    Checked(u64, Result<Option<Release>, String>),
    Progress(u8),
    Downloaded(Result<Download, String>),
    Confirmed(bool),
    InstallerStarted(Result<(), String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Checking,
    Current,
    Downloading(u8),
    Confirming,
    Installing,
}

pub(super) struct State {
    enabled: bool,
    channel: Channel,
    generation: u64,
    phase: Phase,
    release: Option<Release>,
    download: Option<Download>,
    error: Option<String>,
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Nightly => "Nightly",
            Self::Stable => "Stable",
        })
    }
}

impl State {
    pub(super) fn new(channel: Option<Channel>) -> Self {
        Self {
            enabled: updater::configured(),
            channel: channel.unwrap_or_else(updater::build_channel),
            generation: 0,
            phase: Phase::Idle,
            release: None,
            download: None,
            error: updater::startup_error(),
        }
    }

    pub(super) fn channel(&self) -> Channel {
        self.channel
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn can_change_channel(&self) -> bool {
        self.enabled && matches!(self.phase, Phase::Idle | Phase::Current | Phase::Checking)
    }

    pub(super) fn change_channel(&mut self, channel: Channel) -> Task<Event> {
        if !self.can_change_channel() || self.channel == channel {
            return Task::none();
        }
        self.channel = channel;
        self.release = None;
        self.download = None;
        self.phase = Phase::Idle;
        self.command(Command::Check)
    }

    pub(super) fn action(&self) -> Option<Command> {
        if !self.enabled || !matches!(self.phase, Phase::Idle | Phase::Current) {
            return None;
        }
        Some(if self.download.is_some() {
            Command::Restart
        } else if self.release.is_some() {
            Command::Download
        } else {
            Command::Check
        })
    }

    pub(super) fn label(&self) -> &'static str {
        match self.phase {
            Phase::Checking => "Checking…",
            Phase::Downloading(_) => "Downloading…",
            Phase::Confirming => "Confirm restart",
            Phase::Installing => "Restarting…",
            _ if self.download.is_some() => "Restart to update",
            _ if self.release.is_some() => "Download update",
            _ => "Check for updates",
        }
    }

    pub(super) fn notes_url(&self) -> Option<&str> {
        self.download
            .as_ref()
            .map(|d| d.notes_url.as_str())
            .or_else(|| self.release.as_ref().map(|r| r.notes_url.as_str()))
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn sidebar_label(&self) -> Option<String> {
        match self.phase {
            Phase::Downloading(percent) => Some(format!("{percent}%")),
            _ if self.release.is_some() => Some(self.label().to_owned()),
            _ => None,
        }
    }

    pub(super) fn description(&self) -> String {
        if !self.enabled {
            return "Desktop updates are unavailable for this build.".to_owned();
        }
        if let Some(error) = &self.error {
            return error.clone();
        }
        match self.phase {
            Phase::Checking => format!("Checking the {} channel…", self.channel),
            Phase::Downloading(percent) => format!("Downloading desktop update · {percent}%"),
            Phase::Installing => "Preparing to restart Ice Code Desktop…".to_owned(),
            _ if let Some(download) = &self.download => {
                format!("Version {} is ready to install.", download.version)
            }
            _ if let Some(release) = &self.release => {
                format!("Version {} is available.", release.version)
            }
            Phase::Current => format!("You’re up to date on {}.", self.channel),
            _ => format!("Check the {} channel for a new version.", self.channel),
        }
    }

    pub(super) fn startup(&self) -> Task<Event> {
        if !self.enabled || self.error.is_some() {
            return Task::none();
        }
        Task::perform(
            async { tokio::time::sleep(Duration::from_secs(15)).await },
            |()| Event::Poll,
        )
    }

    pub(super) fn subscription(&self) -> Subscription<Event> {
        if self.enabled {
            iced::time::every(Duration::from_secs(4 * 60 * 60)).map(|_| Event::Poll)
        } else {
            Subscription::none()
        }
    }

    pub(super) fn command(&mut self, command: Command) -> Task<Event> {
        if !self.enabled || !matches!(self.phase, Phase::Idle | Phase::Current) {
            return Task::none();
        }
        match command {
            Command::Check if self.download.is_none() => {
                self.phase = Phase::Checking;
                self.error = None;
                self.generation += 1;
                let generation = self.generation;
                Task::perform(updater::check(self.channel), move |result| {
                    Event::Checked(generation, result)
                })
            }
            Command::Download if let Some(release) = self.release.clone() => {
                if self.download.is_some() {
                    return Task::none();
                }
                self.phase = Phase::Downloading(0);
                self.error = None;
                let (send, receive) = watch::channel(0);
                let progress = stream::unfold(receive, |mut receive| async move {
                    receive.changed().await.ok()?;
                    let percent = *receive.borrow_and_update();
                    Some((percent, receive))
                });
                Task::batch([
                    Task::run(progress, Event::Progress),
                    Task::perform(updater::download(release, send), Event::Downloaded),
                ])
            }
            Command::Restart if self.download.is_some() => {
                self.phase = Phase::Confirming;
                self.error = None;
                Task::none()
            }
            _ => Task::none(),
        }
    }

    pub(super) fn update(&mut self, event: Event) -> Task<Event> {
        match event {
            Event::Poll => return self.command(Command::Check),
            Event::Checked(id, result)
                if self.phase == Phase::Checking && id == self.generation =>
            {
                self.phase = Phase::Idle;
                match result {
                    Ok(release) => {
                        self.release = release;
                        if self.release.is_none() {
                            self.phase = Phase::Current;
                        }
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            Event::Progress(percent) if let Phase::Downloading(previous) = self.phase => {
                self.phase = Phase::Downloading(previous.max(percent.min(100)));
            }
            Event::Downloaded(result) if matches!(self.phase, Phase::Downloading(_)) => {
                self.phase = Phase::Idle;
                match result {
                    Ok(download) => self.download = Some(download),
                    Err(error) => self.error = Some(error),
                }
            }
            Event::Confirmed(false) if self.phase == Phase::Confirming => self.phase = Phase::Idle,
            Event::Confirmed(true) if self.phase == Phase::Confirming => return self.install(),
            Event::InstallerStarted(Err(error)) if self.phase == Phase::Installing => {
                self.phase = Phase::Idle;
                self.error = Some(error);
            }
            _ => {}
        }
        Task::none()
    }

    pub(super) fn installing(&self) -> bool {
        self.phase == Phase::Installing
    }

    pub(super) fn confirming(&self) -> bool {
        self.phase == Phase::Confirming
    }

    pub(super) fn confirmation(&self, workspace: &Workspace) -> Option<Element<'static, bool>> {
        if !self.confirming() {
            return None;
        }
        let download = self.download.as_ref()?;
        let mut message = format!(
            "Restart Ice Code Desktop to install version {}?",
            download.version
        );
        if workspace
            .threads
            .values()
            .any(|thread| thread.runs.iter().any(|run| run.status.is_active()))
        {
            message.push_str(" Running local agent tasks will be interrupted.");
        }
        Some(
            dialog(Space::new().width(Fill).height(Fill), true)
                .title("Restart to update")
                .description(message)
                .on_close(false)
                .footer_buttons(|fill| {
                    [
                        ("Cancel", ButtonStyle::Plain, false),
                        ("Restart to update", ButtonStyle::Primary, true),
                    ]
                    .map(|(label, variant, confirmed)| {
                        let button = style::control(label, variant)
                            .size(Size::Sm)
                            .on_press(confirmed);
                        if fill {
                            button.width(Fill).into()
                        } else {
                            button.into()
                        }
                    })
                    .into()
                })
                .into(),
        )
    }

    fn install(&mut self) -> Task<Event> {
        let Some(download) = self.download.clone() else {
            self.phase = Phase::Idle;
            return Task::none();
        };
        self.phase = Phase::Installing;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || updater::install(&download))
                    .await
                    .map_err(|error| error.to_string())?
            },
            Event::InstallerStarted,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_back_to_a_channel_ignores_older_responses_for_it() {
        let mut state = State::new(Some(Channel::Nightly));
        state.enabled = true;
        let _ = state.update(Event::Poll);
        let initial = state.generation;
        let _ = state.change_channel(Channel::Stable);
        let _ = state.change_channel(Channel::Nightly);
        let latest = state.generation;

        let _ = state.update(Event::Checked(initial, Err("Stale response".into())));
        assert_eq!(state.phase, Phase::Checking);
        assert!(state.error().is_none());
        let _ = state.update(Event::Checked(latest, Ok(None)));
        assert_eq!(state.phase, Phase::Current);
        assert_eq!(state.action(), Some(Command::Check));
    }

    #[test]
    fn a_background_check_and_delayed_progress_cannot_replace_a_download() {
        let mut state = State::new(Some(Channel::Stable));
        state.enabled = true;
        state.phase = Phase::Downloading(40);
        let _ = state.update(Event::Poll);
        let _ = state.change_channel(Channel::Nightly);
        let _ = state.update(Event::Progress(10));
        assert_eq!(state.channel(), Channel::Stable);
        assert_eq!(state.phase, Phase::Downloading(40));
        assert_eq!(state.action(), None);

        let _ = state.update(Event::Downloaded(Err("Disconnected".into())));
        let _ = state.update(Event::Progress(90));
        assert_eq!(state.phase, Phase::Idle);
        assert_eq!(state.error(), Some("Disconnected"));
    }
}
