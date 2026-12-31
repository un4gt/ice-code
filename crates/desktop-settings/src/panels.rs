use ice::environment::WritingStyleMode;
use ice_desktop_platform::updates::{Command, Phase};
use ice_ui::Element;
use ice_ui::{input::input, select::select};
use iced::{
    Center, Fill,
    widget::{column, container, row, text, text_editor},
};
use shadcn_iced::{button::Size as ButtonSize, icon::lucide, switch::switch};

use super::{
    EnvironmentChange, Message, Page, RenderEngine, Settings, group, group_keyed, separator,
    setting, setting_keyed,
};
use crate::{
    Channel, Context, i18n,
    style::{self, ButtonStyle, Colors},
};

pub(super) fn view<'a>(
    page: Page,
    settings: &'a Settings,
    backend: &Context<'a>,
    cs: Colors,
) -> Element<'a, Message> {
    let t = i18n::settings();
    match page {
        Page::Diffs => diffs(settings),
        Page::Browser => group(
            t.links_group,
            setting(
                t.open_links_in_title,
                t.open_links_in_desc,
                style::ui_text(t.default_browser)
                    .size(style::scaled(13.0))
                    .color(cs.muted),
            ),
        ),
        Page::Worktrees => worktrees(backend),
        Page::Environments => environments(settings, backend, cs),
        Page::Access => settings.sharing.view(backend, cs),
        Page::Advanced => advanced(settings),
        Page::Maintenance => maintenance(settings, backend),
        Page::Labs => labs(settings),
        Page::About => about(settings, cs),
        Page::Licenses => group(
            t.legal_group,
            container(
                text(include_str!("../../../LICENSE.t3code"))
                    .size(style::scaled(12.0))
                    .font(iced::Font::MONOSPACE),
            )
            .padding(12),
        ),
        Page::Archive => archive(settings, backend, cs),
        _ => unreachable!("settings page has a dedicated view"),
    }
}

pub(super) fn placeholder(page: Page, cs: Colors) -> Element<'static, Message> {
    let t = i18n::settings();
    let label = match page {
        Page::Voice => t.placeholder_voice,
        Page::Snapshots => t.placeholder_snapshots,
        Page::Devices => t.placeholder_devices,
        _ => unreachable!("expected a reserved settings page"),
    };
    group(page.name(), note(label, cs))
}

fn note(text_value: &str, cs: Colors) -> Element<'_, Message> {
    container(
        style::ui_text(text_value)
            .size(style::scaled(13.0))
            .color(cs.muted),
    )
    .padding([12, 10])
    .into()
}

fn diffs(settings: &Settings) -> Element<'_, Message> {
    let t = i18n::settings();
    column![
        group(
            t.diffs_group,
            setting(
                t.diff_layout_title,
                t.diff_layout_desc,
                super::diff_layout_select(settings.preferences.diff_layout),
            ),
        ),
        group(
            t.pull_requests_group,
            setting(
                t.open_prs_in_app_title,
                t.open_prs_in_app_desc,
                switch(settings.preferences.pull_requests_in_app)
                    .on_toggle(Message::PullRequestsInApp),
            ),
        ),
    ]
    .spacing(24)
    .into()
}

pub(super) fn default_projects_dir(settings: &Settings) -> Element<'_, Message> {
    let t = i18n::settings();
    let display = settings
        .default_projects_dir
        .as_deref()
        .filter(|path| !path.trim().is_empty())
        .unwrap_or(t.default_projects_dir_home);
    group(
        t.default_projects_dir_group,
        setting_keyed(
            "Default projects directory",
            t.default_projects_dir_title,
            display,
            row![
                style::icon_button(
                    lucide::ROTATE_CCW,
                    t.reset_default_projects_dir_tooltip,
                    ButtonStyle::Quiet,
                    settings
                        .default_projects_dir
                        .is_some()
                        .then_some(Message::ResetDefaultProjectsDir),
                ),
                style::control(t.browse_ellipsis, ButtonStyle::Quiet)
                    .size(ButtonSize::Sm)
                    .on_press(Message::ChooseDefaultProjectsDir),
            ]
            .spacing(6)
            .align_y(Center),
        ),
    )
}

pub(super) fn projects<'a>(backend: &Context<'a>, cs: Colors) -> Element<'a, Message> {
    let t = i18n::settings();
    let mut projects: Vec<_> = backend.workspace.projects.values().collect();
    projects.sort_by_key(|project| (&project.title, &project.id));
    let mut body = column![];
    if projects.is_empty() {
        body = body.push(note(t.no_projects, cs));
    }
    for project in projects {
        let edit = style::control(t.details_btn, ButtonStyle::Quiet)
            .size(ButtonSize::Sm)
            .on_press(Message::SelectProject(Box::new(project.clone())));
        body = body.push(setting(
            &project.title,
            project.root.to_string_lossy(),
            edit,
        ));
    }
    group(t.project_overview_group, body)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WritingStyle(WritingStyleMode);

impl std::fmt::Display for WritingStyle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let locale = i18n::current();
        let t = locale.settings();
        formatter.write_str(match self.0 {
            WritingStyleMode::RepoConventions => t.writing_repo_conventions,
            WritingStyleMode::ConventionalCommits => t.writing_conventional_commits,
            WritingStyleMode::Custom => locale.common().custom,
        })
    }
}

pub(super) fn source_control<'a>(
    settings: &'a Settings,
    backend: &Context<'a>,
) -> Element<'a, Message> {
    let locale = i18n::current();
    let t = locale.settings();
    let common = locale.common();
    let writing = &backend
        .workspace
        .environment_preferences
        .source_control_writing_style;
    group(
        t.writing_group,
        column![
            setting_keyed(
                "Commit and pull request writing",
                t.writing_title,
                t.writing_desc,
                select(Some(WritingStyle(writing.mode)), |WritingStyle(mode)| {
                    Message::Environment(EnvironmentChange::WritingStyle(mode))
                })
                .options(
                    [
                        WritingStyleMode::RepoConventions,
                        WritingStyleMode::ConventionalCommits,
                        WritingStyleMode::Custom
                    ]
                    .map(WritingStyle)
                )
                .wide()
                .disabled(backend.environment.is_none()),
            ),
            (writing.mode == WritingStyleMode::Custom).then(|| {
                if let Some(draft) = &settings.writing_draft {
                    let changed = draft.text().trim() != writing.custom_instructions;
                    container(
                        column![
                            style::ui_text(t.custom_instructions_title).size(style::scaled(13.0)),
                            shadcn_iced::primitive::composition(
                                text_editor(draft)
                                    .height(92)
                                    .size(style::scaled(13.0))
                                    .font(style::ui_font())
                                    .placeholder(t.custom_instructions_placeholder)
                                    .on_action(Message::Writing)
                            ),
                            row![
                                style::control(common.done, ButtonStyle::Quiet)
                                    .size(ButtonSize::Sm)
                                    .on_press(Message::CancelWriting),
                                style::control(common.save, ButtonStyle::Primary)
                                    .size(ButtonSize::Sm)
                                    .on_press_maybe(
                                        (changed && backend.environment.is_some())
                                            .then_some(Message::SaveWriting)
                                    ),
                            ]
                            .spacing(6),
                        ]
                        .spacing(8),
                    )
                    .padding([12, 10])
                    .into()
                } else {
                    setting_keyed(
                        "Custom instructions",
                        t.custom_instructions_title,
                        t.custom_instructions_desc,
                        style::control(common.edit, ButtonStyle::Quiet)
                            .size(ButtonSize::Sm)
                            .on_press_maybe(backend.environment.is_some().then(|| {
                                Message::EditWriting(writing.custom_instructions.clone())
                            })),
                    )
                }
            }),
            separator(),
            setting(
                t.follow_pr_templates_title,
                t.follow_pr_templates_desc,
                switch(writing.follow_change_request_templates)
                    .disabled(backend.environment.is_none())
                    .on_toggle(
                        |value| Message::Environment(EnvironmentChange::FollowTemplates(value))
                    ),
            ),
        ],
    )
}

fn worktrees<'a>(backend: &Context<'a>) -> Element<'a, Message> {
    let t = i18n::settings();
    let prefs = &backend.workspace.environment_preferences;
    let path = prefs
        .worktree_directory
        .clone()
        .or_else(|| Some(backend.userdata?.join("worktrees")));
    let writable = backend.environment.is_some();
    group(
        t.creation_group,
        column![
            setting_keyed(
                "Start from remote",
                t.start_from_remote_title,
                t.start_from_remote_desc,
                switch(prefs.new_worktrees_start_from_origin)
                    .disabled(backend.environment.is_none())
                    .on_toggle(|enabled| Message::Environment(
                        EnvironmentChange::StartWorktreeFromRemote(enabled)
                    )),
            ),
            separator(),
            setting_keyed(
                "Worktree location",
                t.worktree_location_title,
                path.map_or_else(
                    || t.local_data_directory.into(),
                    |path| path.display().to_string()
                ),
                row![
                    style::icon_button(
                        lucide::ROTATE_CCW,
                        t.reset_worktree_location_tooltip,
                        ButtonStyle::Quiet,
                        (writable && prefs.worktree_directory.is_some()).then_some(
                            Message::Environment(EnvironmentChange::WorktreeDirectory(None))
                        ),
                    ),
                    style::control(t.browse_ellipsis, ButtonStyle::Quiet)
                        .size(ButtonSize::Sm)
                        .on_press_maybe(writable.then_some(Message::ChooseWorktreeDirectory)),
                ]
                .spacing(6)
                .align_y(Center),
            ),
        ],
    )
}

fn environments<'a>(
    settings: &'a Settings,
    backend: &Context<'a>,
    cs: Colors,
) -> Element<'a, Message> {
    let t = i18n::settings();
    let body = match &backend.environment {
        Some(session) => column![
            setting(
                t.local_environment,
                format!("{} · {}", session.name, std::env::consts::OS),
                style::ui_text(t.connected)
                    .color(cs.success)
                    .size(style::scaled(13.0)),
            ),
            separator(),
            setting(
                t.version_title,
                t.local_env_version_desc,
                style::ui_text(env!("CARGO_PKG_VERSION"))
                    .size(style::scaled(13.0))
                    .color(cs.muted),
            ),
        ],
        None => column![note(t.waiting_local_env, cs)],
    };
    group(
        t.page_environments,
        body.push(separator())
            .push(settings.provider_editor.connection()),
    )
}

fn advanced(settings: &Settings) -> Element<'_, Message> {
    let locale = settings.locale();
    let t = locale.settings();
    let hint = if std::env::var("ICED_BACKEND").is_ok() {
        t.render_engine_override
    } else {
        t.render_engine_restart
    };
    let description = match iced_renderer::active_backend() {
        Some("cpui") => locale.render_engine_description("CPUI", hint),
        Some("tiny-skia") => locale.render_engine_description("Tiny Skia", hint),
        Some(api) => locale.render_engine_description(&format!("WGPU ({api})"), hint),
        None => hint.to_owned(),
    };
    group(
        t.graphics_group,
        setting_keyed(
            "Rendering engine",
            t.render_engine_title,
            description,
            select(
                Some(settings.preferences.render_engine),
                Message::RenderEngine,
            )
            .option(RenderEngine::Auto, t.render_engine_auto)
            .option(RenderEngine::Wgpu, "WGPU")
            .option(RenderEngine::TinySkia, "Tiny Skia")
            .option(RenderEngine::Cpui, t.render_engine_cpui)
            .wide(),
        ),
    )
}

fn maintenance<'a>(settings: &'a Settings, backend: &Context<'a>) -> Element<'a, Message> {
    use ice::logging::{self, LogLevel, Override};
    let t = i18n::settings();
    let log_description = match logging::override_source() {
        Some(Override::CommandLine) => t.log_level_cli,
        Some(Override::Environment) => t.log_level_env,
        None => t.log_level_desc,
    };
    let levels = [
        LogLevel::None,
        LogLevel::Error,
        LogLevel::Warn,
        LogLevel::Info,
        LogLevel::Debug,
        LogLevel::Trace,
    ];
    let mut log_level = select(Some(settings.preferences.log_level), Message::LogLevel);
    for (level, label) in levels.into_iter().zip(t.log_level_options) {
        log_level = log_level.option(level, label);
    }
    let open_config = style::control(t.open_file, ButtonStyle::Quiet)
        .size(ButtonSize::Sm)
        .on_press_maybe(
            settings
                .config
                .path()
                .is_file()
                .then(|| Message::OpenPath(settings.config.path().to_owned())),
        );
    column![
        group(
            t.updates_group,
            setting_keyed(
                "Provider update checks",
                t.provider_update_checks_title,
                t.provider_update_checks_desc,
                switch(
                    backend
                        .workspace
                        .environment_preferences
                        .enable_provider_update_checks
                )
                .disabled(backend.environment.is_none())
                .on_toggle(|enabled| Message::Environment(
                    EnvironmentChange::ProviderUpdateChecks(enabled)
                )),
            ),
        ),
        group_keyed(
            "Background activity",
            t.background_activity_title,
            setting(
                t.background_activity_title,
                t.background_activity_desc,
                super::background_profile_select(backend),
            ),
        ),
        group(
            t.diagnostics_group,
            column![
                setting_keyed(
                    "Desktop log level",
                    t.log_level_title,
                    log_description,
                    log_level.wide()
                ),
                setting_keyed(
                    "Desktop memory diagnostics",
                    t.memory_diagnostics_title,
                    t.memory_diagnostics_desc,
                    switch(settings.preferences.memory_diagnostics)
                        .on_toggle(Message::MemoryDiagnostics)
                ),
                settings.state_file.parent().map(|directory| {
                    let logs = logging::Component::Desktop(settings.preferences.log_level)
                        .directory(directory);
                    setting_keyed(
                        "Desktop logs",
                        t.log_folder_title,
                        logs.display().to_string(),
                        style::control(t.open_folder, ButtonStyle::Quiet)
                            .size(ButtonSize::Sm)
                            .on_press_maybe(logs.is_dir().then_some(Message::OpenPath(logs))),
                    )
                }),
                setting_keyed(
                    "Configuration file",
                    t.config_file_title,
                    settings.config.path().display().to_string(),
                    open_config
                ),
                backend.userdata.map(|directory| {
                    setting(
                        t.data_location_title,
                        directory.display().to_string(),
                        style::control(t.open_folder, ButtonStyle::Quiet)
                            .size(ButtonSize::Sm)
                            .on_press(Message::OpenPath(directory.to_owned())),
                    )
                }),
            ]
        ),
    ]
    .spacing(24)
    .into()
}

fn labs(settings: &Settings) -> Element<'_, Message> {
    let t = i18n::settings();
    group(
        t.beta_group,
        setting(
            t.boring_sidebar_title,
            t.boring_sidebar_desc,
            switch(settings.preferences.group_threads).on_toggle(Message::GroupThreads),
        ),
    )
}

fn about(settings: &Settings, cs: Colors) -> Element<'_, Message> {
    let locale = i18n::current();
    let t = locale.settings();
    let updates = &settings.desktop_updates;
    let notes = updates.notes_url().map(|_| {
        style::control(t.release_notes, ButtonStyle::Quiet)
            .size(ButtonSize::Sm)
            .on_press(Message::OpenReleaseNotes)
    });
    let controls: Element<'_, Message> = if updates.phase == Phase::Ready {
        column![
            row![
                style::control(locale.updates().update_later, ButtonStyle::Quiet)
                    .size(ButtonSize::Sm)
                    .on_press(Message::DesktopUpdate(Command::Later)),
                style::control(locale.updates().restart_now, ButtonStyle::Primary)
                    .size(ButtonSize::Sm)
                    .on_press(Message::DesktopUpdate(Command::RestartNow)),
            ]
            .spacing(6),
            notes,
        ]
        .align_x(iced::Right)
        .spacing(4)
        .into()
    } else {
        let action = updates.action().map(Message::DesktopUpdate);
        row![
            notes,
            style::control(updates.label(), ButtonStyle::Quiet)
                .size(ButtonSize::Sm)
                .disabled(action.is_none())
                .on_press_maybe(action),
        ]
        .spacing(6)
        .into()
    };
    column![
        group(
            t.app_group,
            column![
                setting_keyed(
                    "Version",
                    t.version_title,
                    t.ice_code_desktop,
                    style::ui_text(env!("CARGO_PKG_VERSION"))
                        .size(style::scaled(13.0))
                        .color(cs.muted),
                ),
                separator(),
                settings.cli_command.view(),
            ],
        ),
        group(
            t.updates_group,
            column![
                setting_keyed(
                    "Update track",
                    t.update_track_title,
                    t.update_track_desc,
                    select(Some(updates.channel()), Message::UpdateChannel)
                        .option(Channel::Nightly, locale.channel_label(Channel::Nightly))
                        .option(Channel::Stable, locale.channel_label(Channel::Stable))
                        .disabled(!updates.can_change_channel()),
                ),
                separator(),
                setting_keyed(
                    "Desktop updates",
                    t.desktop_updates_title,
                    updates.description(),
                    controls,
                )
            ],
        ),
        group(
            t.legal_group,
            setting_keyed(
                "Open source licenses",
                t.page_licenses,
                t.licenses_desc,
                style::control(t.view_license, ButtonStyle::Quiet)
                    .size(ButtonSize::Sm)
                    .on_press(Message::Page(Page::Licenses)),
            ),
        ),
    ]
    .spacing(24)
    .into()
}

fn archive<'a>(settings: &'a Settings, backend: &Context<'a>, cs: Colors) -> Element<'a, Message> {
    let locale = i18n::current();
    let t = locale.settings();
    let common = locale.common();
    let query = settings.archive_query.trim().to_lowercase();
    let mut content = column![
        container(
            input(t.search_archived_placeholder, &settings.archive_query)
                .on_input(Message::ArchiveQuery)
                .width(Fill)
        )
        .padding([8, 10])
    ];
    let mut threads: Vec<_> = backend
        .workspace
        .threads
        .values()
        .filter(|thread| {
            thread.metadata.archived_at.is_some() && !thread.is_side_chat() && !thread.is_subagent()
        })
        .filter(|thread| thread.title.to_lowercase().contains(&query))
        .collect();
    threads.sort_by(|a, b| b.metadata.archived_at.cmp(&a.metadata.archived_at));
    if threads.is_empty() {
        content = content.push(note(t.no_archived_threads, cs));
    }
    for thread in threads {
        let project = backend
            .workspace
            .projects
            .get(&thread.project_id)
            .map_or(t.unavailable_project, |project| project.title.as_str());
        let controls = if settings.delete_thread.as_deref() == Some(&thread.id) {
            row![
                style::control(common.cancel, ButtonStyle::Quiet).on_press(Message::CancelDelete),
                style::control(t.delete_permanently, ButtonStyle::Primary)
                    .on_press(Message::ConfirmDelete),
            ]
        } else {
            row![
                style::control(common.open, ButtonStyle::Quiet)
                    .on_press(Message::OpenThread(thread.id.clone())),
                style::icon_button(
                    lucide::ARCHIVE_RESTORE,
                    t.restore_thread_tooltip,
                    ButtonStyle::Quiet,
                    Some(Message::RestoreThread(thread.id.clone())),
                ),
                style::icon_button(
                    lucide::TRASH_2,
                    t.delete_thread_tooltip,
                    ButtonStyle::Quiet,
                    Some(Message::DeleteThread(thread.id.clone())),
                ),
            ]
        };
        content = content.push(separator()).push(setting(
            &thread.title,
            project,
            controls.spacing(6).align_y(Center),
        ));
    }
    group(t.archived_threads_group, content)
}
