//! Desktop release checks, downloads and installation.
#![cfg(any(windows, target_os = "linux"))]

mod backend;

use std::time::Duration;

use ice::orchestration::Workspace;
use ice_desktop_i18n::{self as i18n, updates::Channel};
use ice_desktop_platform::updates::{Command, Phase, ReleaseInfo, Status};
use iced_futures::{Subscription, backend::default::time, futures::channel::mpsc};
use iced_runtime::Task;

use backend::{Download, Release};
pub use backend::{apply_pending, build_channel};

/// Run lifecycle hooks before parsing arguments. A Velopack relaunch must never
/// try to apply the same package again, even if the previous apply failed.
pub fn initialize(#[cfg(windows)] on_uninstall: fn()) -> bool {
    let mut restarted = false;
    // Velopack's built-in startup apply always launches the updater with UI.
    let app = velopack::VelopackApp::build().set_auto_apply_on_startup(false);
    #[cfg(windows)]
    let app = app.on_before_uninstall_fast_callback(move |_| on_uninstall());
    app.on_restarted(|_| restarted = true).run();
    restarted
}

#[derive(Debug)]
pub enum Event {
    Poll,
    Command(Command),
    ChangeChannel(Channel),
    Checked(u64, Result<Option<Release>, String>),
    Progress(u8),
    Downloaded(Result<Download, String>),
    Confirmed(bool),
    InstallerStarted(Result<(), String>),
}

pub struct Updater {
    enabled: bool,
    channel: Channel,
    generation: u64,
    phase: Phase,
    release: Option<Release>,
    download: Option<Download>,
    error: Option<String>,
}

impl Updater {
    pub fn new(channel: Channel) -> Self {
        Self {
            enabled: backend::configured(),
            channel,
            generation: 0,
            phase: Phase::Idle,
            release: None,
            download: None,
            error: None,
        }
    }

    pub fn status(&self) -> Status {
        let available = match (&self.download, &self.release) {
            (Some(download), _) => Some(ReleaseInfo {
                version: download.version.clone(),
                notes_url: download.notes_url.clone(),
                downloaded: true,
                apply_on_startup: download.apply_on_startup,
            }),
            (_, Some(release)) => Some(ReleaseInfo {
                version: release.version.clone(),
                notes_url: release.notes_url.clone(),
                downloaded: false,
                apply_on_startup: false,
            }),
            _ => None,
        };
        Status {
            enabled: self.enabled,
            channel: self.channel,
            phase: self.phase,
            available,
            error: self.error.clone(),
        }
    }

    fn change_channel(&mut self, channel: Channel) -> Task<Event> {
        if self.channel == channel || !self.status().can_change_channel() {
            return Task::none();
        }
        self.channel = channel;
        self.release = None;
        self.download = None;
        self.phase = Phase::Idle;
        self.command(Command::Check)
    }

    pub fn startup(&self) -> Task<Event> {
        if !self.enabled || self.error.is_some() {
            return Task::none();
        }
        Task::perform(
            async { tokio::time::sleep(Duration::from_secs(15)).await },
            |()| Event::Poll,
        )
    }

    pub fn subscription(&self) -> Subscription<Event> {
        if self.enabled {
            time::every(Duration::from_secs(4 * 60 * 60)).map(|_| Event::Poll)
        } else {
            Subscription::none()
        }
    }

    fn command(&mut self, command: Command) -> Task<Event> {
        if !self.enabled || !matches!(self.phase, Phase::Idle | Phase::Current | Phase::Ready) {
            return Task::none();
        }
        match command {
            Command::Check if self.download.is_none() => {
                self.phase = Phase::Checking;
                self.error = None;
                self.generation += 1;
                let generation = self.generation;
                Task::perform(backend::check(self.channel), move |result| {
                    Event::Checked(generation, result)
                })
            }
            Command::Download if let Some(release) = self.release.clone() => {
                if self.download.is_some() {
                    return Task::none();
                }
                self.phase = Phase::Downloading(0);
                self.error = None;
                // Velopack reports at 5% intervals. Preserve the reset between
                // attempts even if the next source has already sent progress.
                let (send, progress) = mpsc::unbounded();
                Task::batch([
                    Task::run(progress, Event::Progress),
                    Task::perform(backend::download(release, send), Event::Downloaded),
                ])
            }
            Command::Restart if self.download.is_some() => {
                self.phase = Phase::Confirming;
                self.error = None;
                Task::none()
            }
            Command::Later if self.phase == Phase::Ready => {
                self.phase = Phase::Idle;
                Task::none()
            }
            _ => Task::none(),
        }
    }

    pub fn update(&mut self, event: Event, workspace: &Workspace) -> Task<Event> {
        match event {
            Event::Command(Command::RestartNow) if self.phase == Phase::Ready => {
                if Self::has_active_tasks(workspace) {
                    return self.command(Command::Restart);
                }
                return self.install();
            }
            Event::Command(command) => return self.command(command),
            Event::ChangeChannel(channel) => return self.change_channel(channel),
            Event::Poll => return self.command(Command::Check),
            Event::Checked(id, result)
                if self.phase == Phase::Checking && id == self.generation =>
            {
                self.phase = Phase::Idle;
                match result {
                    Ok(Some(release)) => {
                        let upgrade = !release.info.IsDowngrade;
                        self.release = Some(release);
                        if upgrade {
                            return self.command(Command::Download);
                        }
                    }
                    Ok(None) => {
                        self.release = None;
                        self.phase = Phase::Current;
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            Event::Progress(0) if matches!(self.phase, Phase::Downloading(_)) => {
                self.phase = Phase::Downloading(0);
            }
            Event::Progress(percent) if let Phase::Downloading(previous) = self.phase => {
                self.phase = Phase::Downloading(previous.max(percent.min(100)));
            }
            Event::Downloaded(result) if matches!(self.phase, Phase::Downloading(_)) => {
                self.phase = Phase::Idle;
                match result {
                    Ok(download) => {
                        // Velopack only discovers newer versions at the next launch.
                        if download.apply_on_startup {
                            self.phase = Phase::Ready;
                        }
                        self.release = None;
                        self.download = Some(download);
                    }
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

    pub fn installing(&self) -> bool {
        self.phase == Phase::Installing
    }

    fn has_active_tasks(workspace: &Workspace) -> bool {
        workspace
            .threads
            .summaries()
            .any(|thread| thread.runs.iter().any(|run| run.status.is_active()))
    }

    pub fn confirmation_message(&self, workspace: &Workspace) -> Option<String> {
        if self.phase != Phase::Confirming {
            return None;
        }
        let download = self.download.as_ref()?;
        Some(
            i18n::current()
                .update_confirm_message(&download.version, Self::has_active_tasks(workspace)),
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
                tokio::task::spawn_blocking(move || backend::install(&download))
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
        let workspace = Workspace::default();
        let mut state = Updater::new(Channel::Nightly);
        state.enabled = true;
        let _ = state.update(Event::Poll, &workspace);
        let initial = state.generation;
        let _ = state.update(Event::ChangeChannel(Channel::Stable), &workspace);
        let _ = state.update(Event::ChangeChannel(Channel::Nightly), &workspace);
        let latest = state.generation;

        let _ = state.update(
            Event::Checked(initial, Err("Stale response".into())),
            &workspace,
        );
        assert_eq!(state.phase, Phase::Checking);
        assert!(state.status().error.is_none());
        let _ = state.update(Event::Checked(latest, Ok(None)), &workspace);
        assert_eq!(state.phase, Phase::Current);
        assert_eq!(state.status().action(), Some(Command::Check));
    }

    #[test]
    fn a_background_check_and_delayed_progress_cannot_replace_a_download() {
        let workspace = Workspace::default();
        let mut state = Updater::new(Channel::Stable);
        state.enabled = true;
        state.phase = Phase::Downloading(40);
        let _ = state.update(Event::Poll, &workspace);
        let _ = state.update(Event::ChangeChannel(Channel::Nightly), &workspace);
        let _ = state.update(Event::Progress(10), &workspace);
        assert_eq!(state.status().channel(), Channel::Stable);
        assert_eq!(state.phase, Phase::Downloading(40));
        assert_eq!(state.status().action(), None);
        assert_eq!(state.status().sidebar_label().as_deref(), Some("40%"));

        let _ = state.update(Event::Progress(0), &workspace);
        let _ = state.update(Event::Progress(5), &workspace);
        assert_eq!(state.phase, Phase::Downloading(5));

        let _ = state.update(Event::Downloaded(Err("Disconnected".into())), &workspace);
        let _ = state.update(Event::Progress(90), &workspace);
        assert_eq!(state.phase, Phase::Idle);
        assert_eq!(state.status().error.as_deref(), Some("Disconnected"));
    }
}
