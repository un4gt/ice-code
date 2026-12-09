use std::fmt;

use ice::orchestration::{
    ModelSelection, PermissionMode, Schedule, ScheduledRunStatus, ScheduledTask,
    ScheduledTaskSettings, TurnOptions,
};
use ice_ui::{input::input, select::select};
use iced::{
    Center, Element, Fill,
    widget::{column, container, row, text_editor},
};
use shadcn_iced::{
    button::Size as ButtonSize, dialog::dialog, icon::lucide, primitive::composition,
    switch::switch,
};
use uuid::Uuid;

use super::{
    Action, Message as SettingsMessage, group,
    models::{ModelOption, PermissionOption},
    navigation, separator, setting,
};
use crate::app::{
    backend::Backend,
    i18n, scrolling,
    style::{self, ButtonStyle, Colors},
    workbench::sidebar::snooze,
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Filter(Option<String>),
    New,
    Edit(Box<ScheduledTask>),
    Close,
    Save,
    Saved(Uuid, Result<(), String>),
    Title(String),
    Prompt(text_editor::Action),
    Project(String),
    Thread(Option<String>),
    FreshSession(bool),
    Trigger(Trigger),
    ScheduleValue(String),
    Weekday(u8),
    Enabled(bool),
    Model(ModelSelection),
    Permissions(PermissionMode),
    Reasoning(Option<String>),
    RequestDelete(Uuid),
    Delete(Uuid),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Trigger {
    Fixed,
    Once,
    Interval,
    Webhook,
}

impl fmt::Display for Trigger {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let t = i18n::settings();
        formatter.write_str(match self {
            Self::Fixed => t.trigger_fixed,
            Self::Once => t.trigger_once,
            Self::Interval => t.trigger_interval,
            Self::Webhook => t.trigger_webhook,
        })
    }
}

#[derive(Default)]
pub(super) struct State {
    project: Option<String>,
    draft: Option<Draft>,
    deleting: Option<Uuid>,
}

const MAX_TITLE_UTF16: usize = 512;
const MAX_PROMPT_UTF16: usize = 120_000;
const MAX_INTERVAL_MS: f64 = 365.0 * 86_400_000.0;

struct Draft {
    id: Option<Uuid>,
    saving: Option<Uuid>,
    title: String,
    prompt: text_editor::Content,
    project: Option<String>,
    thread: Option<String>,
    fresh_session: bool,
    model: Option<ModelSelection>,
    options: TurnOptions,
    enabled: bool,
    trigger: Trigger,
    value: String,
    weekdays: Vec<u8>,
    original_schedule: Option<Schedule>,
    error: Option<String>,
}

fn valid_time_of_day(value: &str) -> bool {
    let Some((hour, minute)) = value.split_once(':') else {
        return false;
    };
    hour.len() == 2
        && minute.len() == 2
        && hour.bytes().all(|b| b.is_ascii_digit())
        && minute.bytes().all(|b| b.is_ascii_digit())
        && hour.parse::<u8>().is_ok_and(|h| h < 24)
        && minute.parse::<u8>().is_ok_and(|m| m < 60)
}

impl Draft {
    fn bound_instance<'a>(&self, backend: &'a Backend) -> Option<&'a str> {
        if self.fresh_session {
            return None;
        }
        let thread_id = self.thread.as_deref()?;
        let thread = backend.workspace.threads.get(thread_id)?;
        thread
            .native_id
            .is_some()
            .then_some(thread.model.instance_id.as_str())
    }

    fn settings(&self) -> Result<ScheduledTaskSettings, String> {
        let t = i18n::settings();
        let title = self.title.trim();
        if title.is_empty() {
            return Err(t.task_err_title_required.into());
        }
        if title.encode_utf16().count() > MAX_TITLE_UTF16 {
            return Err(t.task_err_title_too_long.into());
        }
        let prompt = self.prompt.text();
        if prompt.trim().is_empty() {
            return Err(t.task_err_prompt_required.into());
        }
        if prompt.encode_utf16().count() > MAX_PROMPT_UTF16 {
            return Err(t.task_err_prompt_too_long.into());
        }
        let Some(project_id) = &self.project else {
            return Err(t.task_err_project_required.into());
        };
        let Some(model) = &self.model else {
            return Err(t.task_err_model_required.into());
        };
        let unchanged = self.original_schedule.as_ref().filter(|schedule| {
            let (trigger, value, weekdays) = schedule_fields(schedule);
            trigger == self.trigger && value == self.value && weekdays == self.weekdays
        });
        let value = self.value.trim();
        let schedule = match (unchanged, self.trigger) {
            (Some(schedule), _) => schedule.clone(),
            (_, Trigger::Interval) => {
                let minutes: f64 = value.parse().map_err(|_| t.task_err_interval_number)?;
                let milliseconds = (minutes * 60_000.0).round();
                if !milliseconds.is_finite()
                    || !(60_000.0..=MAX_INTERVAL_MS).contains(&milliseconds)
                {
                    return Err(t.task_err_interval_range.into());
                }
                Schedule::Interval {
                    every_ms: milliseconds as i64,
                }
            }
            (_, Trigger::Fixed) => {
                if !valid_time_of_day(value) {
                    return Err(t.task_err_fixed_time_format.into());
                }
                Schedule::FixedTime {
                    time_of_day: value.to_owned(),
                    weekdays: (self.weekdays.len() != 7).then(|| self.weekdays.clone()),
                }
            }
            (_, Trigger::Once) => {
                use time::{OffsetDateTime, format_description::well_known::Rfc3339};
                let now = OffsetDateTime::now_utc();
                let at = OffsetDateTime::parse(value, &Rfc3339)
                    .ok()
                    .or_else(|| snooze::custom(value, now))
                    .ok_or(t.task_err_once_format)?;
                if self.enabled && at <= now {
                    return Err(t.task_err_once_future.into());
                }
                Schedule::Once {
                    run_at: at.format(&Rfc3339).map_err(|error| error.to_string())?,
                }
            }
            (_, Trigger::Webhook) => return Err(t.task_err_webhook_missing.into()),
        };
        Ok(ScheduledTaskSettings {
            title: title.to_owned(),
            prompt,
            project_id: project_id.clone(),
            thread_id: self.thread.clone(),
            fresh_session: self.fresh_session,
            enabled: self.enabled,
            schedule,
            model: model.clone(),
            options: self.options.clone(),
        })
    }

    fn validate(&self, backend: &Backend) -> Result<(), String> {
        let t = i18n::settings();
        let settings = self.settings()?;
        if let Some(catalog) = backend
            .providers
            .as_ref()
            .and_then(|providers| providers.get(&settings.model.instance_id))
            && (!catalog.available || !catalog.enabled_for(Some(&settings.project_id)))
        {
            return Err(t.task_err_model_disabled_for_project.into());
        }
        if let Some(expected_instance) = self.bound_instance(backend)
            && settings.model.instance_id != expected_instance
        {
            return Err(t.task_err_model_thread_provider.into());
        }
        Ok(())
    }
}

fn schedule_fields(schedule: &Schedule) -> (Trigger, String, Vec<u8>) {
    let all = || (0..7).collect();
    match schedule {
        Schedule::FixedTime {
            time_of_day,
            weekdays,
        } => (
            Trigger::Fixed,
            time_of_day.clone(),
            weekdays.clone().unwrap_or_else(all),
        ),
        Schedule::Interval { every_ms } => (
            Trigger::Interval,
            (*every_ms as f64 / 60_000.0).to_string(),
            all(),
        ),
        Schedule::Once { run_at } => (Trigger::Once, run_at.clone(), all()),
        Schedule::Webhook { .. } => (Trigger::Webhook, String::new(), all()),
    }
}

impl State {
    pub(super) fn dismiss(&self) -> bool {
        self.deleting.is_some() || self.draft.is_some()
    }

    pub(super) fn update(&mut self, message: Message) -> Result<Action, String> {
        match message {
            Message::Filter(project) => self.project = project,
            Message::New => {
                self.draft = Some(Draft {
                    id: None,
                    saving: None,
                    title: String::new(),
                    prompt: text_editor::Content::new(),
                    project: self.project.clone(),
                    thread: None,
                    fresh_session: false,
                    model: None,
                    options: TurnOptions::default(),
                    enabled: true,
                    trigger: Trigger::Fixed,
                    value: "09:00".to_owned(),
                    weekdays: (0..7).collect(),
                    original_schedule: None,
                    error: None,
                });
                return Ok(Action::Task(navigation::scroll_to_top()));
            }
            Message::Edit(task) => {
                let (trigger, value, weekdays) = schedule_fields(&task.schedule);
                self.draft = Some(Draft {
                    id: Some(task.id),
                    saving: None,
                    title: task.title,
                    prompt: text_editor::Content::with_text(&task.prompt),
                    project: Some(task.project_id),
                    thread: task.thread_id,
                    fresh_session: task.fresh_session,
                    model: Some(task.model),
                    options: task.options,
                    enabled: task.enabled,
                    trigger,
                    value,
                    weekdays,
                    original_schedule: Some(task.schedule),
                    error: None,
                });
                return Ok(Action::Task(navigation::scroll_to_top()));
            }
            Message::Close => {
                self.deleting = None;
                if self
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.saving.is_none())
                {
                    self.draft = None;
                }
            }
            Message::RequestDelete(id) => self.deleting = Some(id),
            Message::Delete(id) if self.deleting == Some(id) => {
                self.deleting = None;
                return Ok(Action::DeleteTask(id));
            }
            Message::Saved(request, result) => {
                if let Some(draft) = &mut self.draft
                    && draft.saving == Some(request)
                {
                    draft.saving = None;
                    match result {
                        Ok(()) => self.draft = None,
                        Err(error) => draft.error = Some(error),
                    }
                }
            }
            message => {
                let Some(draft) = self.draft.as_mut().filter(|draft| draft.saving.is_none()) else {
                    return Ok(Action::None);
                };
                if !matches!(message, Message::Save) {
                    draft.error = None;
                }
                match message {
                    Message::Title(value) => draft.title = value,
                    Message::Prompt(action) => draft.prompt.perform(action),
                    Message::Project(project) => {
                        draft.project = Some(project);
                        draft.thread = None;
                        draft.fresh_session = false;
                    }
                    Message::Thread(thread) => {
                        if thread.is_none() {
                            draft.fresh_session = false;
                        }
                        draft.thread = thread;
                    }
                    Message::FreshSession(value) => draft.fresh_session = value,
                    Message::Enabled(value) => draft.enabled = value,
                    Message::Model(model) => {
                        if draft.model.as_ref() != Some(&model) {
                            draft.options = TurnOptions::default();
                            draft.model = Some(model);
                        }
                    }
                    Message::Permissions(mode) => draft.options.permissions = Some(mode),
                    Message::Reasoning(value) => draft.options.reasoning_effort = value,
                    Message::Trigger(trigger) if trigger != draft.trigger => {
                        draft.trigger = trigger;
                        draft.value = match trigger {
                            Trigger::Fixed => "09:00",
                            Trigger::Interval => "60",
                            _ => "",
                        }
                        .to_owned();
                    }
                    Message::ScheduleValue(value) => draft.value = value,
                    Message::Weekday(day) => {
                        if let Some(index) = draft.weekdays.iter().position(|value| *value == day) {
                            if draft.weekdays.len() > 1 {
                                draft.weekdays.remove(index);
                            }
                        } else {
                            draft.weekdays.push(day);
                            draft.weekdays.sort_unstable();
                        }
                    }
                    Message::Save => match draft.settings() {
                        Ok(settings) => {
                            draft.error = None;
                            let request = Uuid::new_v4();
                            draft.saving = Some(request);
                            return Ok(Action::SaveTask(draft.id, request, Box::new(settings)));
                        }
                        Err(error) => {
                            draft.error = Some(error);
                            return Ok(Action::None);
                        }
                    },
                    _ => {}
                }
            }
        }
        Ok(Action::None)
    }

    pub(super) fn view<'a>(
        &'a self,
        backend: &'a Backend,
        cs: Colors,
    ) -> Element<'a, SettingsMessage> {
        let locale = i18n::current();
        let t = locale.settings();
        let common = locale.common();
        let projects = project_choices(backend);
        let project = projects
            .iter()
            .find(|choice| choice.id == self.project)
            .cloned();
        let can_create = backend.session.is_some() && !backend.workspace.projects.is_empty();
        let mut body = column![
            row![
                select(project, |choice: Choice| message(Message::Filter(
                    choice.id
                )))
                .options(projects)
                .wide(),
                iced::widget::Space::new().width(Fill),
                style::control_with(
                    row![
                        lucide::PLUS.sized(14),
                        style::ui_text(t.new_task).size(style::scaled(13.0))
                    ]
                    .spacing(5)
                    .align_y(Center),
                    ButtonStyle::Quiet,
                )
                .size(ButtonSize::Sm)
                .disabled(!can_create)
                .on_press_maybe(can_create.then(|| message(Message::New))),
            ]
            .align_y(Center)
            .padding([8, 10])
        ]
        .width(Fill);
        let mut tasks: Vec<_> = backend
            .workspace
            .scheduled_tasks
            .values()
            .filter(|task| {
                self.project
                    .as_ref()
                    .is_none_or(|project| task.project_id == *project)
            })
            .collect();
        tasks.sort_by_key(|task| (&task.title, task.id));
        if tasks.is_empty() {
            body = body.push(
                container(
                    style::ui_text(t.no_scheduled_tasks)
                        .size(style::scaled(13.0))
                        .color(cs.muted),
                )
                .padding(12),
            );
        }
        for task in tasks {
            let project = backend
                .workspace
                .projects
                .get(&task.project_id)
                .map_or(t.unavailable_project, |project| project.title.as_str());
            let state = match task.last_run_status {
                ScheduledRunStatus::Never if !task.enabled => common.disabled,
                ScheduledRunStatus::Never => t.task_waiting_first_run,
                ScheduledRunStatus::Running => t.task_running,
                ScheduledRunStatus::Succeeded => t.task_last_succeeded,
                ScheduledRunStatus::Failed => t.task_last_failed,
            };
            let (trigger, _, _) = schedule_fields(&task.schedule);
            let detail = format!("{project} · {trigger} · {state}");
            let controls = row![
                switch(task.enabled)
                    .disabled(backend.session.is_none())
                    .on_toggle(move |enabled| SettingsMessage::EnableTask(task.id, enabled)),
                style::control(t.run_now, ButtonStyle::Quiet)
                    .size(ButtonSize::Sm)
                    .disabled(
                        backend.session.is_none()
                            || task.last_run_status == ScheduledRunStatus::Running,
                    )
                    .on_press_maybe(
                        (backend.session.is_some()
                            && task.last_run_status != ScheduledRunStatus::Running)
                            .then_some(SettingsMessage::RunTask(task.id)),
                    ),
                style::icon_button(
                    lucide::PENCIL,
                    t.edit_task,
                    ButtonStyle::Quiet,
                    Some(message(Message::Edit(Box::new(task.clone()))))
                ),
                style::icon_button(
                    lucide::TRASH_2,
                    t.delete_task,
                    ButtonStyle::Quiet,
                    Some(message(Message::RequestDelete(task.id)))
                ),
            ]
            .align_y(Center)
            .spacing(6);
            body = body
                .push(separator())
                .push(setting(&task.title, detail, controls));
            if let Some(at) = &task.next_run_at {
                body = body.push(
                    container(
                        style::ui_text(locale.next_run_at(at))
                            .size(style::scaled(12.0))
                            .color(cs.muted),
                    )
                    .padding([2, 10]),
                );
            }
            if let Some(error) = &task.last_run_error {
                body = body.push(
                    container(
                        style::ui_text(error)
                            .size(style::scaled(12.0))
                            .color(cs.danger),
                    )
                    .padding([2, 10]),
                );
            }
            if let Some(thread) = task
                .last_thread
                .as_ref()
                .filter(|id| backend.workspace.threads.contains_key(*id))
            {
                body = body.push(
                    container(
                        style::control(t.open_last_run, ButtonStyle::Quiet)
                            .size(ButtonSize::Sm)
                            .on_press(SettingsMessage::OpenThread(thread.clone())),
                    )
                    .padding([2, 8]),
                );
            }
        }
        group(t.page_scheduled_tasks, body)
    }

    pub(super) fn overlay<'a>(
        &'a self,
        base: Element<'a, SettingsMessage>,
        backend: &'a Backend,
        cs: Colors,
        height: f32,
    ) -> Element<'a, SettingsMessage> {
        let locale = i18n::current();
        let t = locale.settings();
        let common = locale.common();
        let close = message(Message::Close);
        if let Some(id) = self.deleting
            && let Some(task) = backend.workspace.scheduled_tasks.get(&id)
        {
            return dialog(base, true)
                .title(t.delete_task)
                .description(locale.delete_task_description(&task.title))
                .on_close(close.clone())
                .footer(
                    row![
                        style::control(common.cancel, ButtonStyle::Quiet).on_press(close),
                        style::control(common.delete, ButtonStyle::Destructive)
                            .on_press(message(Message::Delete(id))),
                    ]
                    .spacing(8),
                )
                .into();
        }
        let Some(draft) = self.draft.as_ref() else {
            return base;
        };
        let enabled = draft.saving.is_none() && backend.session.is_some();
        let validation = draft.validate(backend);
        let submit = enabled && validation.is_ok();
        let form = container(scrolling::vertical(
            draft.view(backend, cs, enabled),
            |scroll| scroll,
        ))
        .max_height((height - 130.0).max(100.0));
        dialog(base, true)
            .width(560.0)
            .title(if draft.id.is_some() {
                t.edit_task
            } else {
                t.new_task
            })
            .on_close(close.clone())
            .content(form)
            .footer(
                row![
                    style::control(common.cancel, ButtonStyle::Quiet)
                        .disabled(draft.saving.is_some())
                        .on_press_maybe(draft.saving.is_none().then_some(close)),
                    style::control(
                        if draft.id.is_some() {
                            t.save_task
                        } else {
                            t.create_task
                        },
                        ButtonStyle::Primary
                    )
                    .disabled(!submit)
                    .on_press_maybe(submit.then(|| message(Message::Save))),
                ]
                .spacing(8),
            )
            .into()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Choice {
    id: Option<String>,
    label: String,
}

impl fmt::Display for Choice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.label)
    }
}

fn project_choices(backend: &Backend) -> Vec<Choice> {
    let mut projects: Vec<_> = backend.workspace.projects.values().collect();
    projects.sort_by_key(|project| (&project.title, &project.id));
    std::iter::once(Choice {
        id: None,
        label: i18n::settings().all_projects.to_owned(),
    })
    .chain(projects.into_iter().map(|project| Choice {
        id: Some(project.id.clone()),
        label: project.title.clone(),
    }))
    .collect()
}

fn message(value: Message) -> SettingsMessage {
    SettingsMessage::Scheduled(value)
}

impl Draft {
    fn view<'a>(
        &'a self,
        backend: &'a Backend,
        cs: Colors,
        enabled: bool,
    ) -> Element<'a, SettingsMessage> {
        let locale = i18n::current();
        let t = locale.settings();
        let common = locale.common();
        let projects: Vec<_> = project_choices(backend)
            .into_iter()
            .filter(|choice| choice.id.is_some())
            .collect();
        let project = projects
            .iter()
            .find(|choice| choice.id == self.project)
            .cloned();
        let mut threads = vec![Choice {
            id: None,
            label: t.new_thread_each_run.to_owned(),
        }];
        threads.extend(
            backend
                .workspace
                .threads
                .values()
                .filter(|thread| {
                    self.project.as_deref() == Some(thread.project_id.as_str())
                        && !thread.is_side_chat()
                        && thread.metadata.archived_at.is_none()
                })
                .map(|thread| Choice {
                    id: Some(thread.id.clone()),
                    label: thread.title.clone(),
                }),
        );
        let thread = threads
            .iter()
            .find(|choice| choice.id == self.thread)
            .cloned();
        let bound_instance = self.bound_instance(backend);
        let models = ModelOption::available_for(
            backend.providers.as_ref(),
            self.project.as_deref(),
            bound_instance,
        );
        let model = self
            .model
            .as_ref()
            .filter(|selection| {
                models.is_empty()
                    || models.iter().any(|option| option.selection == **selection)
                    || bound_instance.is_none_or(|id| selection.instance_id == id)
            })
            .map(|model| ModelOption::selected(&models, model));
        let catalog = self
            .model
            .as_ref()
            .and_then(|model| backend.providers.as_ref()?.get(&model.instance_id));
        let schedule_invalid = matches!(
            self.trigger,
            Trigger::Fixed if !self.value.trim().is_empty() && !valid_time_of_day(self.value.trim())
        );
        let mut body = column![
            self.error.as_deref().map(|error| {
                container(
                    style::ui_text(error)
                        .size(style::scaled(12.5))
                        .color(cs.danger),
                )
                .padding([6, 10])
                .width(Fill)
                .style(move |_| container::Style {
                    background: Some(cs.danger.scale_alpha(0.08).into()),
                    border: iced::border::rounded(6)
                        .width(1)
                        .color(cs.danger.scale_alpha(0.35)),
                    ..Default::default()
                })
            }),
            setting(
                t.runs_on_title,
                t.runs_on_desc,
                style::ui_text(
                    backend
                        .session
                        .as_ref()
                        .map_or(t.local_environment, |session| session
                            .environment()
                            .name
                            .as_str())
                )
                .size(style::scaled(13.0))
                .color(cs.muted),
            ),
            style::ui_text(t.project_name_label).size(style::scaled(13.0)),
            input(t.project_name_label, &self.title)
                .on_input(|value| message(Message::Title(value)))
                .width(Fill),
            style::ui_text(t.project_label).size(style::scaled(13.0)),
            select(project, |choice: Choice| {
                message(Message::Project(choice.id.unwrap_or_default()))
            })
            .placeholder(t.select_project_placeholder)
            .options(projects)
            .disabled(self.id.is_some() || !enabled)
            .width(Fill),
            style::ui_text(t.destination_label).size(style::scaled(13.0)),
            select(thread, |choice: Choice| message(Message::Thread(choice.id)))
                .options(threads)
                .disabled(!enabled)
                .width(Fill),
            self.thread.is_some().then(|| setting(
                t.fresh_session_title,
                t.fresh_session_desc,
                switch(self.fresh_session)
                    .disabled(!enabled)
                    .on_toggle(|value| message(Message::FreshSession(value))),
            )),
            style::ui_text(t.prompt_label).size(style::scaled(13.0)),
            composition(
                text_editor(&self.prompt)
                    .placeholder(t.prompt_placeholder)
                    .height(92)
                    .size(style::scaled(13.0))
                    .font(style::ui_font())
                    .on_action(|action| message(Message::Prompt(action)))
            ),
            style::ui_text(t.model_title).size(style::scaled(13.0)),
            select(model, |option: ModelOption| message(Message::Model(
                option.selection
            )))
            .placeholder(t.select_model_placeholder)
            .options(models)
            .disabled(!enabled)
            .width(Fill),
        ]
        .spacing(8)
        .width(Fill);
        if let Some(catalog) = catalog {
            let permission = self.options.permissions.or_else(|| {
                let mode = catalog.driver.default_permission();
                catalog.driver.permissions().contains(&mode).then_some(mode)
            });
            body = body.push(setting(
                t.permissions_title,
                t.task_permissions_desc,
                select(
                    permission.map(PermissionOption),
                    |option: PermissionOption| message(Message::Permissions(option.0)),
                )
                .options(
                    catalog
                        .driver
                        .permissions()
                        .iter()
                        .copied()
                        .map(PermissionOption),
                )
                .placeholder(t.select_permissions_placeholder)
                .disabled(!enabled),
            ));
            if let Some(model) = self.model.as_ref().and_then(|selection| {
                catalog
                    .models
                    .iter()
                    .find(|model| model.slug == selection.model)
            }) && !model.reasoning_efforts.is_empty()
            {
                let levels = std::iter::once(Choice {
                    id: None,
                    label: t.model_default.to_owned(),
                })
                .chain(model.reasoning_efforts.iter().map(|level| Choice {
                    id: Some(level.clone()),
                    label: level.clone(),
                }))
                .collect::<Vec<_>>();
                let level = levels
                    .iter()
                    .find(|choice| choice.id == self.options.reasoning_effort)
                    .cloned();
                body = body.push(setting(
                    t.thinking_title,
                    t.task_thinking_desc,
                    select(level, |choice: Choice| {
                        message(Message::Reasoning(choice.id))
                    })
                    .options(levels)
                    .disabled(!enabled),
                ));
            }
        }
        let schedule: Element<'_, SettingsMessage> = match self.trigger {
            Trigger::Webhook => style::ui_text(t.runs_on_webhook)
                .color(cs.muted)
                .size(style::scaled(13.0))
                .into(),
            Trigger::Once => input("YYYY-MM-DD HH:MM", &self.value)
                .on_input(|value| message(Message::ScheduleValue(value)))
                .width(Fill)
                .into(),
            Trigger::Interval => row![
                input("60", &self.value)
                    .on_input(|value| message(Message::ScheduleValue(value)))
                    .width(110),
                style::ui_text(t.minutes_unit)
                    .color(cs.muted)
                    .size(style::scaled(13.0)),
            ]
            .spacing(8)
            .align_y(Center)
            .into(),
            Trigger::Fixed => {
                let mut days = row![].spacing(4).align_y(Center);
                for (day, label) in [
                    (1, t.weekday_mon),
                    (2, t.weekday_tue),
                    (3, t.weekday_wed),
                    (4, t.weekday_thu),
                    (5, t.weekday_fri),
                    (6, t.weekday_sat),
                    (0, t.weekday_sun),
                ] {
                    let variant = if self.weekdays.contains(&day) {
                        ButtonStyle::Primary
                    } else {
                        ButtonStyle::Quiet
                    };
                    days = days.push(
                        style::control(label, variant)
                            .size(ButtonSize::Sm)
                            .on_press_maybe(enabled.then(|| message(Message::Weekday(day)))),
                    );
                }
                column![
                    input("HH:MM", &self.value)
                        .invalid(schedule_invalid)
                        .on_input(|value| message(Message::ScheduleValue(value)))
                        .width(100),
                    days,
                ]
                .spacing(8)
                .into()
            }
        };
        body.push(style::ui_text(t.schedule_label).size(style::scaled(13.0)))
            .push(
                select(Some(self.trigger), |value| message(Message::Trigger(value)))
                    .options([Trigger::Fixed, Trigger::Once, Trigger::Interval])
                    .disabled(self.trigger == Trigger::Webhook || !enabled)
                    .width(Fill),
            )
            .push(schedule)
            .push(setting(
                common.enabled,
                t.disabled_tasks_stay_saved,
                switch(self.enabled)
                    .disabled(!enabled)
                    .on_toggle(|value| message(Message::Enabled(value))),
            ))
            .into()
    }
}
