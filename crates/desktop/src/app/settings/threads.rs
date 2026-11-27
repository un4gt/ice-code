use std::fmt;

use iced::{Element, widget::column};
use shadcn_iced::{
    select::{Size, select},
    separator::separator,
    switch::switch,
};
use t3coder_core::{
    environment::{ThreadEnvironmentMode, ThreadModel},
    orchestration::{ModelSelection, TurnOptions},
};

use super::{
    Message, Settings, group,
    models::{ModelOption, PermissionOption},
    setting,
};
use crate::app::backend::Backend;

#[derive(Clone, Debug)]
pub(in crate::app) enum Change {
    Model(Option<String>, Option<ThreadModel>),
    Workspace(Option<String>, Option<ThreadEnvironmentMode>),
    Fallback(Option<ModelSelection>),
}

#[derive(Clone, PartialEq, Eq)]
enum Choice<T> {
    Default(&'static str),
    Override(T),
}

impl<T> Choice<T> {
    fn override_value(self) -> Option<T> {
        match self {
            Self::Default(_) => None,
            Self::Override(value) => Some(value),
        }
    }

    fn selected(value: Option<T>, default: &'static str) -> Self {
        value.map_or(Self::Default(default), Self::Override)
    }
}

impl<T: fmt::Display> fmt::Display for Choice<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default(label) => formatter.write_str(label),
            Self::Override(value) => value.fmt(formatter),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    id: Option<String>,
    name: String,
}

impl fmt::Display for Scope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WorkspaceMode(ThreadEnvironmentMode);

impl fmt::Display for WorkspaceMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.0 {
            ThreadEnvironmentMode::Local => "Local checkout",
            ThreadEnvironmentMode::Worktree => "New worktree",
        })
    }
}

pub(super) fn view<'a>(settings: &'a Settings, backend: &'a Backend) -> Element<'a, Message> {
    let environment = &backend.workspace.environment_preferences;
    let mut scopes = vec![Scope {
        id: None,
        name: backend.session.as_ref().map_or_else(
            || "Local environment".to_owned(),
            |session| session.environment().name.clone(),
        ),
    }];
    let mut projects: Vec<_> = backend.workspace.projects.values().collect();
    projects.sort_by_key(|project| (&project.title, &project.id));
    scopes.extend(projects.into_iter().map(|project| Scope {
        id: Some(project.id.clone()),
        name: project.title.clone(),
    }));
    let scope = scopes
        .iter()
        .find(|scope| scope.id == settings.thread_scope)
        .cloned();
    let project = settings
        .thread_scope
        .as_ref()
        .and_then(|id| backend.workspace.projects.get(id));
    let project_id = project.map(|project| project.id.clone());
    let editing_project = project.is_some();
    let disabled = backend.session.is_none();
    let model_default = if editing_project {
        "Inherit from environment"
    } else {
        "Provider default"
    };
    let workspace_default = if editing_project {
        "Inherit from environment"
    } else {
        "Default (local checkout)"
    };
    let project_model = project.and_then(|project| {
        project.default_model.clone().map(|selection| ThreadModel {
            selection,
            options: project.default_model_options.clone().unwrap_or_default(),
        })
    });
    let model = if editing_project {
        project_model
    } else {
        environment.default_thread_model.clone()
    };
    let inherited = model.as_ref().or(environment.default_thread_model.as_ref());
    let models = ModelOption::available(backend.providers.as_ref());
    let model_choice = |model: &ModelSelection| ModelOption::selected(&models, model);
    let choices = |label| {
        std::iter::once(Choice::Default(label)).chain(models.iter().cloned().map(Choice::Override))
    };
    let model_project = project_id.clone();
    let workspace_project = project_id.clone();
    let mut defaults = column![
        setting(
            "Settings scope",
            "Choose where these defaults apply.",
            select(scope, |scope: Scope| Message::ThreadScope(scope.id))
                .options(scopes)
                .width(215)
                .size(Size::Sm)
        ),
        separator(),
        setting(
            "Model",
            if editing_project {
                "Override the default model for this project."
            } else {
                "The default model used by new threads in this environment."
            },
            select(
                Some(Choice::selected(
                    model.as_ref().map(|model| model_choice(&model.selection)),
                    model_default
                )),
                move |choice: Choice<ModelOption>| Message::ThreadDefaults(Change::Model(
                    model_project.clone(),
                    choice.override_value().map(|model| ThreadModel {
                        selection: model.selection,
                        options: TurnOptions::default(),
                    }),
                )),
            )
            .options(choices(model_default))
            .disabled(disabled)
            .width(215)
            .size(Size::Sm),
        ),
        separator(),
        setting(
            "Workspace",
            if editing_project {
                "Override the default workspace for this project."
            } else {
                "Choose the checkout used by new threads."
            },
            select(
                Some(Choice::selected(
                    if editing_project {
                        project.and_then(|project| project.default_thread_env_mode)
                    } else {
                        environment.default_thread_env_mode
                    }
                    .map(WorkspaceMode),
                    workspace_default,
                )),
                move |choice: Choice<WorkspaceMode>| Message::ThreadDefaults(Change::Workspace(
                    workspace_project.clone(),
                    choice.override_value().map(|value| value.0),
                )),
            )
            .options([
                Choice::Default(workspace_default),
                Choice::Override(WorkspaceMode(ThreadEnvironmentMode::Local)),
                Choice::Override(WorkspaceMode(ThreadEnvironmentMode::Worktree)),
            ])
            .disabled(disabled)
            .width(215)
            .size(Size::Sm)
        ),
    ];
    if !editing_project {
        defaults = defaults.push(separator()).push(setting(
            "Fallback model",
            "Use this model when the preferred model is unavailable.",
            select(
                Some(Choice::selected(
                    environment.fallback_thread_model.as_ref().map(model_choice),
                    "Provider default",
                )),
                |choice: Choice<ModelOption>| {
                    Message::ThreadDefaults(Change::Fallback(
                        choice.override_value().map(|model| model.selection),
                    ))
                },
            )
            .options(choices("Provider default"))
            .disabled(disabled)
            .width(215)
            .size(Size::Sm),
        ));
    }
    if let Some(model) = inherited
        && let Some(catalog) = backend
            .providers
            .as_ref()
            .and_then(|catalogs| catalogs.get(&model.selection.instance_id))
    {
        let permissions_project = project_id.clone();
        let model = model.clone();
        let permissions_model = model.clone();
        defaults = defaults.push(separator()).push(setting(
            "Permissions",
            "Set the initial permission mode for the selected model.",
            select(
                Some(Choice::selected(
                    model.options.permissions.map(PermissionOption),
                    "Provider default",
                )),
                move |choice: Choice<PermissionOption>| {
                    let mut model = permissions_model.clone();
                    model.options.permissions = choice.override_value().map(|value| value.0);
                    Message::ThreadDefaults(Change::Model(permissions_project.clone(), Some(model)))
                },
            )
            .options(
                std::iter::once(Choice::Default("Provider default")).chain(
                    catalog
                        .driver
                        .permissions()
                        .iter()
                        .copied()
                        .map(|mode| Choice::Override(PermissionOption(mode))),
                ),
            )
            .disabled(disabled)
            .size(Size::Sm)
            .width(215),
        ));
        if let Some(entry) = catalog
            .models
            .iter()
            .find(|entry| entry.slug == model.selection.model)
            && !entry.reasoning_efforts.is_empty()
        {
            let current = Choice::selected(model.options.reasoning_effort.clone(), "Model default");
            defaults = defaults.push(separator()).push(setting(
                "Thinking",
                "Set the initial reasoning level for the selected model.",
                select(Some(current), move |choice: Choice<String>| {
                    let mut model = model.clone();
                    model.options.reasoning_effort = choice.override_value();
                    Message::ThreadDefaults(Change::Model(project_id.clone(), Some(model)))
                })
                .options(
                    std::iter::once(Choice::Default("Model default")).chain(
                        entry
                            .reasoning_efforts
                            .iter()
                            .cloned()
                            .map(Choice::Override),
                    ),
                )
                .disabled(disabled)
                .width(215)
                .size(Size::Sm),
            ));
        }
    }
    column![
        group("New threads", defaults),
        group(
            "Auto-settle",
            setting(
                "Auto-settle inactive threads",
                "Settle threads after 7 days without activity.",
                switch(settings.preferences.auto_settle_threads)
                    .on_toggle(Message::AutoSettleThreads),
            ),
        ),
    ]
    .spacing(24)
    .into()
}
