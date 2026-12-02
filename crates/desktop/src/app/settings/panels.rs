use iced::{
    Center, Element, Fill,
    widget::{column, container, row, text, text_editor},
};
use shadcn_iced::{
    button::Size as ButtonSize,
    icon::lucide,
    input::input,
    select::{Size as SelectSize, select},
    separator::separator,
    switch::switch,
};
use t3coder_core::environment::WritingStyleMode;

use super::{EnvironmentChange, Message, Page, Settings, group, setting};
use crate::app::{
    backend::Backend,
    style::{self, ButtonStyle, Colors},
    updater::{self, Channel},
};

pub(super) fn view<'a>(
    page: Page,
    settings: &'a Settings,
    backend: &'a Backend,
    cs: Colors,
) -> Element<'a, Message> {
    match page {
        Page::Diffs => diffs(settings),
        Page::Browser => group(
            "Links",
            setting(
                "Open links in",
                "Web links open with the operating system’s browser.",
                text("Default browser").size(13).color(cs.muted),
            ),
        ),
        Page::Worktrees => worktrees(backend),
        Page::Environments => environments(settings, backend, cs),
        Page::Access => group(
            "This machine",
            setting(
                "Network access",
                "The desktop uses the local service on this machine.",
                text("Local only").size(13).color(cs.muted),
            ),
        ),
        Page::Maintenance => maintenance(settings, backend),
        Page::Labs => labs(settings),
        Page::About => about(settings, cs),
        Page::Licenses => group(
            "T3 Code",
            container(
                text(include_str!("../../../../../LICENSE.t3code"))
                    .size(12)
                    .font(iced::Font::MONOSPACE),
            )
            .padding(12),
        ),
        Page::Archive => archive(settings, backend, cs),
        _ => unreachable!("settings page has a dedicated view"),
    }
}

pub(super) fn placeholder(page: Page, cs: Colors) -> Element<'static, Message> {
    let label = match page {
        Page::Voice => "Voice settings will appear here.",
        Page::Snapshots => "SnapShot settings will appear here.",
        Page::Devices => "Device settings will appear here.",
        _ => unreachable!("expected a reserved settings page"),
    };
    group(page.name(), note(label, cs))
}

fn note(text_value: &str, cs: Colors) -> Element<'_, Message> {
    container(text(text_value).size(13).color(cs.muted))
        .padding([12, 10])
        .into()
}

fn diffs(settings: &Settings) -> Element<'_, Message> {
    column![
        group(
            "Diffs",
            setting(
                "Diff layout",
                "Show additions and removals in the same column or side by side.",
                super::diff_layout_select(settings.preferences.diff_layout),
            ),
        ),
        group(
            "Pull requests",
            setting(
                "Open pull requests in Ice Code",
                "Show matching pull requests beside the conversation.",
                switch(settings.preferences.pull_requests_in_app)
                    .on_toggle(Message::PullRequestsInApp),
            ),
        ),
    ]
    .spacing(24)
    .into()
}

pub(super) fn projects(backend: &Backend, cs: Colors) -> Element<'_, Message> {
    let mut projects: Vec<_> = backend.workspace.projects.values().collect();
    projects.sort_by_key(|project| (&project.title, &project.id));
    let mut body = column![];
    if projects.is_empty() {
        body = body.push(note("No projects", cs));
    }
    for project in projects {
        let edit = style::control("Details", ButtonStyle::Quiet)
            .size(ButtonSize::Sm)
            .on_press(Message::SelectProject(Box::new(project.clone())));
        body = body.push(setting(
            &project.title,
            project.root.to_string_lossy(),
            edit,
        ));
    }
    group("Project overview", body)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WritingStyle(WritingStyleMode);

impl std::fmt::Display for WritingStyle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self.0 {
            WritingStyleMode::RepoConventions => "Repository conventions",
            WritingStyleMode::ConventionalCommits => "Conventional Commits",
            WritingStyleMode::Custom => "Custom",
        })
    }
}

pub(super) fn source_control<'a>(
    settings: &'a Settings,
    backend: &'a Backend,
) -> Element<'a, Message> {
    let writing = &backend
        .workspace
        .environment_preferences
        .source_control_writing_style;
    group(
        "Writing",
        column![
            setting(
                "Commit and pull request writing",
                "Share these instructions with agents that write commits and pull requests.",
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
                .width(180)
                .disabled(backend.session.is_none())
                .size(SelectSize::Sm),
            ),
            (writing.mode == WritingStyleMode::Custom).then(|| {
                if let Some(draft) = &settings.writing_draft {
                    let changed = draft.text().trim() != writing.custom_instructions;
                    container(
                        column![
                            text("Custom instructions").size(13),
                            shadcn_iced::primitive::composition(
                                text_editor(draft)
                                    .height(92)
                                    .size(13)
                                    .placeholder(
                                        "Describe your commit and pull request conventions"
                                    )
                                    .on_action(Message::Writing)
                            ),
                            row![
                                style::control("Done", ButtonStyle::Quiet)
                                    .size(ButtonSize::Sm)
                                    .on_press(Message::CancelWriting),
                                style::control("Save", ButtonStyle::Primary)
                                    .size(ButtonSize::Sm)
                                    .on_press_maybe(
                                        (changed && backend.session.is_some())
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
                    setting(
                        "Custom instructions",
                        "Instructions for commit messages and pull requests.",
                        style::control("Edit", ButtonStyle::Quiet)
                            .size(ButtonSize::Sm)
                            .on_press_maybe(backend.session.is_some().then(|| {
                                Message::EditWriting(writing.custom_instructions.clone())
                            })),
                    )
                }
            }),
            separator(),
            setting(
                "Follow pull request templates",
                "Use the repository template when drafting a pull request.",
                switch(writing.follow_change_request_templates)
                    .disabled(backend.session.is_none())
                    .on_toggle(
                        |value| Message::Environment(EnvironmentChange::FollowTemplates(value))
                    ),
            ),
        ],
    )
}

fn worktrees(backend: &Backend) -> Element<'_, Message> {
    let prefs = &backend.workspace.environment_preferences;
    let path = prefs
        .worktree_directory
        .clone()
        .or_else(|| Some(backend.session.as_ref()?.data_directory().join("worktrees")));
    let writable = backend.session.is_some();
    group(
        "Creation",
        column![
            setting(
                "Start from remote",
                "Fetch the remote base before creating a worktree.",
                switch(prefs.new_worktrees_start_from_origin)
                    .disabled(backend.session.is_none())
                    .on_toggle(|enabled| Message::Environment(
                        EnvironmentChange::StartWorktreeFromRemote(enabled)
                    )),
            ),
            separator(),
            setting(
                "Worktree location",
                path.map_or_else(
                    || "Local data directory".into(),
                    |path| path.display().to_string()
                ),
                row![
                    style::icon_button(
                        lucide::ROTATE_CCW,
                        "Reset worktree location",
                        ButtonStyle::Quiet,
                        (writable && prefs.worktree_directory.is_some()).then_some(
                            Message::Environment(EnvironmentChange::WorktreeDirectory(None))
                        ),
                    ),
                    style::control("Browse…", ButtonStyle::Quiet)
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
    backend: &'a Backend,
    cs: Colors,
) -> Element<'a, Message> {
    let body = match &backend.session {
        Some(session) => column![
            setting(
                "Local environment",
                format!("{} · {}", session.environment().name, std::env::consts::OS),
                text("Connected").color(cs.success).size(13),
            ),
            separator(),
            setting(
                "Version",
                "Local environment version.",
                text(env!("CARGO_PKG_VERSION")).size(13).color(cs.muted),
            ),
        ],
        None => column![note("Waiting for the local environment", cs)],
    };
    group(
        "Environments",
        body.push(separator())
            .push(settings.provider_editor.connection()),
    )
}

fn maintenance<'a>(settings: &'a Settings, backend: &'a Backend) -> Element<'a, Message> {
    let open_config = style::control("Open file", ButtonStyle::Quiet)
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
            "Updates",
            setting(
                "Provider update checks",
                "Check for provider updates in the background.",
                switch(
                    backend
                        .workspace
                        .environment_preferences
                        .enable_provider_update_checks
                )
                .disabled(backend.session.is_none())
                .on_toggle(|enabled| Message::Environment(
                    EnvironmentChange::ProviderUpdateChecks(enabled)
                )),
            ),
        ),
        group(
            "Background activity",
            setting(
                "Background activity",
                "Choose how frequently the local service checks for changes.",
                super::background_profile_select(backend),
            ),
        ),
        group(
            "Diagnostics",
            column![
                setting(
                    "Configuration file",
                    settings.config.path().display().to_string(),
                    open_config
                ),
                backend.session.as_ref().map(|session| {
                    let directory = session.data_directory();
                    setting(
                        "Data location",
                        directory.display().to_string(),
                        style::control("Open folder", ButtonStyle::Quiet)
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
    group(
        "Beta",
        setting(
            "Boring sidebar (group by project)",
            "Group conversations under their project in the sidebar.",
            switch(settings.preferences.group_threads).on_toggle(Message::GroupThreads),
        ),
    )
}

fn about(settings: &Settings, cs: Colors) -> Element<'_, Message> {
    let updates = &settings.desktop_updates;
    let action = updates.action().map(Message::DesktopUpdate);
    column![
        group(
            "App",
            setting(
                "Version",
                "Ice Code Desktop",
                text(updater::VERSION).size(13).color(cs.muted),
            ),
        ),
        group(
            "Updates",
            column![
                setting(
                    "Update track",
                    "Choose which releases Ice Code Desktop checks for.",
                    select(Some(updates.channel()), Message::UpdateChannel)
                        .options([Channel::Nightly, Channel::Stable])
                        .disabled(!updates.can_change_channel())
                        .width(145)
                        .size(SelectSize::Sm),
                ),
                separator(),
                setting(
                    "Desktop updates",
                    updates.description(),
                    row![
                        updates.notes_url().map(|_| style::control(
                            "Release notes",
                            ButtonStyle::Quiet
                        )
                        .size(ButtonSize::Sm)
                        .on_press(Message::OpenReleaseNotes)),
                        style::control(updates.label(), ButtonStyle::Quiet)
                            .size(ButtonSize::Sm)
                            .disabled(action.is_none())
                            .on_press_maybe(action),
                    ]
                    .spacing(6),
                )
            ],
        ),
        group(
            "Legal",
            setting(
                "Open source licenses",
                "View the license for the T3 Code reference implementation.",
                style::control("View license", ButtonStyle::Quiet)
                    .size(ButtonSize::Sm)
                    .on_press(Message::Page(Page::Licenses)),
            ),
        ),
    ]
    .spacing(24)
    .into()
}

fn archive<'a>(settings: &'a Settings, backend: &'a Backend, cs: Colors) -> Element<'a, Message> {
    let query = settings.archive_query.trim().to_lowercase();
    let mut content = column![
        container(
            input("Search archived threads", &settings.archive_query)
                .on_input(Message::ArchiveQuery)
                .width(Fill)
        )
        .padding([8, 10])
    ];
    let mut threads: Vec<_> = backend
        .workspace
        .threads
        .values()
        .filter(|thread| thread.metadata.archived_at.is_some() && !thread.is_side_chat())
        .filter(|thread| thread.title.to_lowercase().contains(&query))
        .collect();
    threads.sort_by(|a, b| b.metadata.archived_at.cmp(&a.metadata.archived_at));
    if threads.is_empty() {
        content = content.push(note("No archived threads", cs));
    }
    for thread in threads {
        let project = backend
            .workspace
            .projects
            .get(&thread.project_id)
            .map_or("Unavailable project", |project| project.title.as_str());
        let controls = if settings.delete_thread.as_deref() == Some(&thread.id) {
            row![
                style::control("Cancel", ButtonStyle::Quiet).on_press(Message::CancelDelete),
                style::control("Delete permanently", ButtonStyle::Primary)
                    .on_press(Message::ConfirmDelete),
            ]
        } else {
            row![
                style::control("Open", ButtonStyle::Quiet)
                    .on_press(Message::OpenThread(thread.id.clone())),
                style::icon_button(
                    lucide::ARCHIVE_RESTORE,
                    "Restore thread",
                    ButtonStyle::Quiet,
                    Some(Message::RestoreThread(thread.id.clone())),
                ),
                style::icon_button(
                    lucide::TRASH_2,
                    "Delete thread",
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
    group("Archived threads", content)
}
