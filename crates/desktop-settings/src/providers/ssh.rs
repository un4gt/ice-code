use super::{Message, SettingsMessage, message, remote::Remote};
use crate::{
    Action, i18n,
    style::{self, ButtonStyle},
};
use ice_ssh::{InstallRequest, Pairing, Target};
use iced::{Element, Task, widget::row};
use shadcn_iced::dialog::dialog;
use uuid::Uuid;

#[derive(Default)]
pub(crate) enum State {
    #[default]
    Idle,
    Running {
        id: Uuid,
        _handle: iced::task::Handle,
        installing: bool,
    },
    Confirm {
        id: Uuid,
        request: InstallRequest,
    },
}

impl State {
    pub(super) fn busy(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub(super) fn status(&self) -> &'static str {
        let t = i18n::providers();
        match self {
            Self::Running {
                installing: true, ..
            } => t.ssh_installing,
            _ => t.connecting,
        }
    }

    pub(super) fn start(&mut self, target: Target) -> Action {
        self.run(Remote::pair_ssh(target), false)
    }

    pub(super) fn confirm(&mut self, attempt: Uuid) -> Action {
        let Self::Confirm { id, request } = self else {
            return Action::None;
        };
        if *id != attempt {
            return Action::None;
        }
        let request = request.clone();
        self.run(
            async move {
                Remote::install_and_pair_ssh(request)
                    .await
                    .map(Pairing::Ready)
            },
            true,
        )
    }

    fn run(
        &mut self,
        job: impl Future<Output = std::io::Result<Pairing<Remote>>> + Send + 'static,
        installing: bool,
    ) -> Action {
        let id = Uuid::new_v4();
        let (task, handle) = Task::perform(job, move |result| {
            message(Message::SshPaired(
                id,
                result.map_err(|error| error.to_string()),
            ))
        })
        .abortable();
        *self = Self::Running {
            id,
            _handle: handle.abort_on_drop(),
            installing,
        };
        Action::Task(task)
    }

    pub(super) fn finish(
        &mut self,
        attempt: Uuid,
        result: Result<Pairing<Remote>, String>,
    ) -> Option<Result<Remote, String>> {
        if !matches!(self, Self::Running { id, .. } if *id == attempt) {
            return None;
        }
        *self = Self::Idle;
        match result {
            Ok(Pairing::InstallRequired(request)) => {
                *self = Self::Confirm {
                    id: attempt,
                    request,
                };
                None
            }
            Ok(Pairing::Ready(remote)) => Some(Ok(remote)),
            Err(error) => Some(Err(error)),
        }
    }

    pub(crate) fn dismiss_prompt(&mut self) -> bool {
        if matches!(self, Self::Confirm { .. }) {
            *self = Self::Idle;
            return true;
        }
        false
    }

    pub(crate) fn overlay<'a>(
        &self,
        base: Element<'a, SettingsMessage>,
    ) -> Element<'a, SettingsMessage> {
        let Self::Confirm { id, request } = self else {
            return base;
        };
        let locale = i18n::current();
        let t = locale.providers();
        let cancel = message(Message::CancelSsh);
        dialog(base, true)
            .width(470.0)
            .title(t.ssh_install_title)
            .description(locale.ssh_install_description(
                &request.target().to_string(),
                request.architecture(),
                &request.remote_path(),
            ))
            .on_close(cancel.clone())
            .footer(
                row![
                    style::control(i18n::common().cancel, ButtonStyle::Outline).on_press(cancel),
                    style::control(t.ssh_install_connect, ButtonStyle::Primary)
                        .on_press(message(Message::InstallSsh(*id))),
                ]
                .spacing(8),
            )
            .into()
    }
}
