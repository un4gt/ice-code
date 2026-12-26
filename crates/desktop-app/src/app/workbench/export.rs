use std::{io::Write, path::PathBuf};

use ice::environment::EnvironmentIdentity;
use iced::{
    Element, Task,
    widget::{column, row},
};
use shadcn_iced::{button::Size, dialog::dialog};
use uuid::Uuid;

use super::{Backend, ButtonStyle, Colors, Message, Workbench, backend, i18n, sidebar, style};

#[derive(Clone, Debug)]
pub(in crate::app) enum Event {
    Saved(Result<Option<PathBuf>, String>),
    Confirm,
    Prepared(Result<(String, PathBuf), String>),
    ShowCommand(Uuid),
    Reclaim(Uuid),
    Reclaimed(Uuid, Result<usize, String>),
    Copy(String),
    Close,
}

pub(super) enum Dialog {
    Confirm {
        environment: EnvironmentIdentity,
        thread_id: String,
        expected_last_run_id: Uuid,
        title: String,
        handoff: bool,
        busy: bool,
    },
    Ready {
        environment: String,
        directory: String,
        native_id: Uuid,
        handoff: bool,
    },
}

fn can_release(state: &Backend, thread: &ice::orchestration::Thread) -> bool {
    state.can_handoff_native()
        && state
            .providers
            .as_ref()
            .and_then(|providers| providers.get(&thread.model.instance_id))
            .is_some_and(|provider| thread.can_handoff_native(provider))
}

fn save_markdown(path: PathBuf, document: String) -> std::io::Result<PathBuf> {
    use std::io::{Error, ErrorKind};
    let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(document.as_bytes())?;
    file.flush()?;
    file.persist_noclobber(&path).map_err(|err| {
        if err.error.kind() == ErrorKind::AlreadyExists {
            Error::new(
                ErrorKind::AlreadyExists,
                i18n::workbench().export_file_exists,
            )
        } else {
            err.error
        }
    })?;
    Ok(path)
}

impl Workbench {
    pub(super) fn open_export(
        &mut self,
        environment_id: Uuid,
        thread_id: String,
        kind: sidebar::Export,
        state: &Backend,
    ) -> Task<Message> {
        if self.export.is_some() {
            return Task::none();
        }
        let Some(environment) = state.environment().filter(|env| env.id == environment_id) else {
            self.notifications
                .show_warning_message(i18n::workbench().export_unavailable);
            return Task::none();
        };
        let Some(thread) = state.workspace.threads.get(&thread_id) else {
            return Task::none();
        };
        let allowed =
            sidebar::thread_exports(thread, state.providers.as_ref(), state.export_access());
        let title = thread.title.clone();
        match kind {
            sidebar::Export::Markdown if allowed.markdown => {
                // Capture the source before opening the local picker, even in All environments.
                let remote = state.remote.clone();
                let session = state.session.clone();
                Task::perform(
                    async move {
                        let Some(path) = sidebar::markdown_path(&title).await? else {
                            return Ok(None);
                        };
                        let document = match (remote, session) {
                            (Some(remote), _) => remote.export_thread_markdown(&thread_id).await,
                            (_, Some(session)) => session.export_thread_markdown(&thread_id).await,
                            _ => return Err(i18n::composer().workspace_unavailable.to_owned()),
                        }
                        .map_err(|error| error.to_string())?;
                        backend::blocking(move || save_markdown(path, document))
                            .await
                            .map(Some)
                    },
                    |result| Message::Export(Event::Saved(result)),
                )
            }
            sidebar::Export::CodexCopy(expected_last_run_id)
            | sidebar::Export::NativeHandoff(expected_last_run_id) => {
                let handoff = matches!(kind, sidebar::Export::NativeHandoff(_));
                if (handoff && !can_release(state, thread)) || (!handoff && !allowed.codex_copy) {
                    self.notifications
                        .show_warning_message(i18n::workbench().session_changed);
                    return Task::none();
                }
                self.export = Some(Dialog::Confirm {
                    environment: environment.clone(),
                    thread_id,
                    expected_last_run_id,
                    title,
                    handoff,
                    busy: false,
                });
                Task::none()
            }
            _ => {
                self.notifications
                    .show_warning_message(i18n::workbench().export_unavailable);
                Task::none()
            }
        }
    }

    pub(super) fn update_export(&mut self, event: Event, state: &Backend) -> Task<Message> {
        let wt = i18n::workbench();
        match event {
            Event::Saved(Ok(None)) => {}
            Event::Saved(Ok(Some(path))) => {
                self.notifications.show_information_message(&format!(
                    "{} · {}",
                    wt.export_markdown_saved,
                    path.display()
                ));
            }
            Event::Saved(Err(detail)) => self
                .notifications
                .show_error_message(wt.export_failed, detail),
            Event::Confirm => {
                let Some(Dialog::Confirm {
                    environment,
                    thread_id,
                    expected_last_run_id,
                    handoff,
                    busy,
                    ..
                }) = &mut self.export
                else {
                    return Task::none();
                };
                if *busy {
                    return Task::none();
                }
                let source = thread_id.clone();
                let expected = *expected_last_run_id;
                let handoff = *handoff;
                if state
                    .environment()
                    .is_none_or(|current| current.id != environment.id)
                    || !state.workspace.threads.get(&source).is_some_and(|thread| {
                        let allowed = if handoff {
                            can_release(state, thread)
                        } else {
                            sidebar::thread_exports(
                                thread,
                                state.providers.as_ref(),
                                state.export_access(),
                            )
                            .codex_copy
                        };
                        allowed && thread.runs.last().is_some_and(|run| run.id == expected)
                    })
                {
                    self.export = None;
                    self.notifications.show_warning_message(wt.session_changed);
                    return Task::none();
                }
                *busy = true;
                let remote = state.remote.clone();
                let session = state.session.clone();
                return Task::perform(
                    async move {
                        if handoff {
                            match (remote, session) {
                                (Some(remote), _) => remote.release_native(&source, expected).await,
                                (_, Some(session)) => {
                                    session.release_native(&source, expected).await
                                }
                                _ => return Err(i18n::composer().workspace_unavailable.to_owned()),
                            }
                            .map(|target| (target.native_id, target.cwd))
                        } else {
                            match (remote, session) {
                                (Some(remote), _) => {
                                    remote.export_codex_copy(&source, expected).await
                                }
                                (_, Some(session)) => {
                                    session.export_codex_copy(&source, expected).await
                                }
                                _ => return Err(i18n::composer().workspace_unavailable.to_owned()),
                            }
                            .map(|copy| (copy.native_id, copy.cwd))
                        }
                        .map_err(|error| error.to_string())
                    },
                    |result| Message::Export(Event::Prepared(result)),
                );
            }
            Event::Prepared(result) => {
                let Some(Dialog::Confirm {
                    environment,
                    handoff,
                    busy: true,
                    ..
                }) = self.export.take()
                else {
                    return Task::none();
                };
                let failed = if handoff {
                    wt.handoff_failed
                } else {
                    wt.export_failed
                };
                match result {
                    Ok((native_id, cwd)) => {
                        // Construct the command locally. Never include a remote path in shell text.
                        let Ok(id) = Uuid::parse_str(&native_id) else {
                            self.notifications
                                .show_error_message(failed, wt.codex_copy_invalid.to_owned());
                            return Task::none();
                        };
                        self.export = Some(Dialog::Ready {
                            environment: environment.name,
                            directory: cwd.display().to_string(),
                            native_id: id,
                            handoff,
                        });
                    }
                    Err(detail) => self.notifications.show_error_message(failed, detail),
                }
            }
            Event::ShowCommand(id) | Event::Reclaim(id) => {
                // The unique token binds the action to this thread and this handoff.
                let Some(thread) = self
                    .thread
                    .as_ref()
                    .and_then(|key| state.workspace.threads.get(key))
                    .filter(|thread| thread.metadata.native_handoff_id == Some(id))
                else {
                    return Task::none();
                };
                if self.export.is_some()
                    || !state.can_handoff_native()
                    || self.reclaiming.contains(&id)
                {
                    return Task::none();
                }
                if matches!(event, Event::ShowCommand(_)) {
                    let Some(native_id) = thread
                        .native_id
                        .as_deref()
                        .and_then(|s| Uuid::parse_str(s).ok())
                    else {
                        self.notifications.show_error_message(
                            wt.handoff_failed,
                            wt.codex_copy_invalid.to_owned(),
                        );
                        return Task::none();
                    };
                    let directory = thread.metadata.worktree_path.as_ref().or_else(|| {
                        state
                            .workspace
                            .projects
                            .get(&thread.project_id)
                            .map(|p| &p.root)
                    });
                    if let (Some(environment), Some(directory)) = (state.environment(), directory) {
                        self.export = Some(Dialog::Ready {
                            environment: environment.name.clone(),
                            directory: directory.display().to_string(),
                            native_id,
                            handoff: true,
                        });
                    }
                    return Task::none();
                }
                self.reclaiming.insert(id);
                let source = thread.id.clone();
                let remote = state.remote.clone();
                let session = state.session.clone();
                return Task::perform(
                    async move {
                        match (remote, session) {
                            (Some(remote), _) => remote.reclaim_native(&source, id).await,
                            (_, Some(session)) => session.reclaim_native(&source, id).await,
                            _ => return Err(i18n::composer().workspace_unavailable.to_owned()),
                        }
                        .map_err(|error| error.to_string())
                    },
                    move |result| Message::Export(Event::Reclaimed(id, result)),
                );
            }
            Event::Reclaimed(id, result) => {
                if !self.reclaiming.remove(&id) {
                    return Task::none();
                }
                match result {
                    Ok(added) => self
                        .notifications
                        .show_information_message(&format!("{} {added}", wt.handoff_synced)),
                    Err(detail) => self
                        .notifications
                        .show_error_message(wt.handoff_failed, detail),
                }
            }
            Event::Copy(value) => return iced::clipboard::write(value),
            Event::Close => {
                if !matches!(self.export, Some(Dialog::Confirm { busy: true, .. })) {
                    self.export = None;
                }
            }
        }
        Task::none()
    }

    pub(super) fn native_handoff_banner(
        &self,
        state: &Backend,
        id: Uuid,
        cs: Colors,
    ) -> Element<'_, Message> {
        let wt = i18n::workbench();
        let mut banner = row![
            style::ui_text(wt.handoff_read_only)
                .size(style::scaled(13.0))
                .color(cs.muted)
                .width(iced::Fill)
        ]
        .align_y(iced::Center)
        .spacing(8)
        .padding(8);
        if state.can_handoff_native() {
            let busy = self.reclaiming.contains(&id);
            let command = style::control(wt.handoff_command, ButtonStyle::Plain)
                .size(Size::Sm)
                .on_press_maybe((!busy).then_some(Message::Export(Event::ShowCommand(id))));
            let reclaim = style::control(
                if busy {
                    wt.handoff_syncing
                } else {
                    wt.handoff_reclaim
                },
                ButtonStyle::Outline,
            )
            .size(Size::Sm)
            .on_press_maybe((!busy).then_some(Message::Export(Event::Reclaim(id))));
            banner = banner.push(command).push(reclaim);
        }
        banner.into()
    }

    pub(super) fn export_overlay<'a>(
        &'a self,
        base: Element<'a, Message>,
        cs: Colors,
    ) -> Element<'a, Message> {
        let wt = i18n::workbench();
        let common = i18n::common();
        let close = Message::Export(Event::Close);
        let overlay = dialog(base, self.export.is_some())
            .width(480.0)
            .on_close(close.clone());
        let Some(form) = self.export.as_ref() else {
            return overlay.into();
        };
        let label = |value: &'a str| {
            style::ui_text(value)
                .size(style::scaled(13.0))
                .color(cs.text)
        };
        match form {
            Dialog::Confirm {
                environment,
                title,
                handoff,
                busy,
                ..
            } => overlay
                .title(if *handoff {
                    wt.native_handoff
                } else {
                    wt.export_codex_copy
                })
                .description(if *handoff {
                    wt.handoff_hint
                } else {
                    wt.codex_copy_hint
                })
                .content(column![label(&environment.name).color(cs.muted), label(title)].spacing(5))
                .footer_buttons(move |fill| {
                    let width = if fill { iced::Fill } else { iced::Shrink };
                    let cancel = style::control(common.cancel, ButtonStyle::Plain)
                        .size(Size::Sm)
                        .width(width)
                        .on_press_maybe((!*busy).then(|| close.clone()));
                    let confirm = style::control(
                        match (*handoff, *busy) {
                            (true, true) => wt.handoff_busy,
                            (true, false) => wt.handoff_action,
                            (false, true) => wt.codex_copy_busy,
                            (false, false) => wt.codex_copy_action,
                        },
                        ButtonStyle::Outline,
                    )
                    .size(Size::Sm)
                    .width(width)
                    .on_press_maybe((!*busy).then_some(Message::Export(Event::Confirm)));
                    vec![cancel.into(), confirm.into()]
                })
                .into(),
            Dialog::Ready {
                environment,
                directory,
                native_id,
                handoff,
            } => overlay
                .title(if *handoff {
                    wt.handoff_ready
                } else {
                    wt.codex_copy_ready
                })
                .description(if *handoff {
                    wt.handoff_usage
                } else {
                    wt.codex_copy_usage
                })
                .content(
                    column![
                        label(environment).color(cs.muted),
                        label(directory),
                        style::ui_text(format!("codex resume {native_id}"))
                            .size(style::scaled(13.0))
                            .color(cs.text),
                    ]
                    .spacing(8),
                )
                .footer_buttons(move |fill| {
                    let width = if fill { iced::Fill } else { iced::Shrink };
                    let copy = |text, value: &str| {
                        style::control(text, ButtonStyle::Outline)
                            .size(Size::Sm)
                            .width(width)
                            .on_press(Message::Export(Event::Copy(value.to_owned())))
                    };
                    let done = style::control(common.done, ButtonStyle::Plain)
                        .size(Size::Sm)
                        .width(width)
                        .on_press(close.clone());
                    vec![
                        copy(wt.copy_directory, directory).into(),
                        copy(wt.copy_codex_id, &native_id.to_string()).into(),
                        copy(
                            i18n::transcript().copy_command,
                            &format!("codex resume {native_id}"),
                        )
                        .into(),
                        done.into(),
                    ]
                })
                .into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_does_not_replace_a_file_created_after_the_picker_closed() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("会话.md");
        save_markdown(path.clone(), "正文\n\n第二段".into())?;
        let error = save_markdown(path.clone(), "changed".into()).expect_err("must not replace");
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(path)?, "正文\n\n第二段");
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
        Ok(())
    }
}
