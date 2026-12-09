use std::{
    cmp::Reverse,
    collections::BTreeMap,
    path::{Component, Path},
};

use ice::orchestration::{Project, Thread, ThreadSection, Workspace};
use ice_code_server::local::{ProviderCatalogs, ProviderDriver};
use iced::{
    Center, Element, Fill, Length, Padding, border,
    widget::{Space, button::Status, column, container, row, text},
};
use shadcn_iced::{
    Icon,
    button::Size,
    icon::lucide,
    kbd::kbd,
    primitive::{Pressable, focus::Ring},
    separator::separator,
    tokens,
};
use time::OffsetDateTime;

use super::{picker, sidebar};
use crate::app::{
    brand, i18n, scrolling,
    settings::{ProjectOrder, keybindings::Keybindings},
    style::{self, ButtonStyle, Colors},
};

const MAX_WIDTH: f32 = 700.0;
const RECENT_PROJECTS: usize = 6;
const RECENT_THREADS: usize = 4;

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    OpenPicker(picker::Source),
    SelectProject(String),
    SelectThread(String),
    ConfigureProviders,
    Retry,
}

pub(super) struct Props<'a> {
    pub(super) workspace: &'a Workspace,
    pub(super) providers: Option<&'a ProviderCatalogs>,
    pub(super) keybindings: &'a Keybindings,
    pub(super) project_order: ProjectOrder,
    pub(super) connecting: bool,
    pub(super) requested: Option<&'a Path>,
    pub(super) error: Option<&'a str>,
    pub(super) can_retry: bool,
    pub(super) remote: bool,
    pub(super) cs: Colors,
}

pub(super) fn view<'a>(props: Props<'a>) -> Element<'a, Message> {
    let cs = props.cs;
    let dark = style::is_dark(cs.background);
    let wt = i18n::workbench();

    if props.error.is_none() && (props.connecting || props.requested.is_some()) {
        let subtitle = if let Some(path) = props.requested {
            let folder = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty());
            match folder {
                Some(name) => format!("{} · {name}", wt.opening_workspace),
                None => wt.opening_workspace.to_owned(),
            }
        } else {
            wt.home_connecting.to_owned()
        };
        let status = column![
            brand_tile(dark, cs),
            style::ui_text(wt.open_workspace)
                .size(style::scaled(18.0))
                .font(style::ui_font_semibold())
                .color(cs.text),
            style::ui_text(subtitle)
                .size(style::text_sm())
                .color(cs.muted),
        ]
        .spacing(10)
        .align_x(Center);
        return container(status).center(Fill).into();
    }

    let now = OffsetDateTime::now_utc();
    let projects = sidebar::ordered_projects(props.workspace, props.project_order, now, None);
    let mut thread_counts = BTreeMap::<&str, usize>::new();
    let mut recent_threads = Vec::<(&Thread, &Project, OffsetDateTime)>::new();
    for thread in props.workspace.threads.values().filter(|thread| {
        !thread.is_side_chat()
            && !thread.is_subagent()
            && thread.metadata.archived_at.is_none()
            && props.workspace.projects.contains_key(&thread.project_id)
    }) {
        *thread_counts.entry(thread.project_id.as_str()).or_insert(0) += 1;
        if !matches!(
            thread.section(now, false),
            ThreadSection::Archived | ThreadSection::Snoozed
        ) && let Some(project) = props.workspace.projects.get(&thread.project_id)
        {
            recent_threads.push((thread, project, thread.activity_at(now)));
        }
    }
    recent_threads.sort_by_key(|(_, _, at)| Reverse(*at));
    recent_threads.truncate(RECENT_THREADS);

    let mut page = column![hero(dark, cs)].spacing(24).width(Fill);

    if let Some(error) = props.error {
        page = page.push(error_banner(error, props.can_retry, cs));
    }

    page = page.push(quick_actions(cs));

    if !projects.is_empty() {
        page = page.push(recent_projects_section(&projects, &thread_counts, cs));
    }

    if !recent_threads.is_empty() {
        page = page.push(recent_threads_section(
            &recent_threads,
            props.providers,
            now,
            cs,
        ));
    }

    if let Some(footer) = footer_strip(props.providers, props.keybindings, props.remote, cs) {
        page = page.push(footer);
    }

    let body = container(container(page).max_width(MAX_WIDTH).width(Fill))
        .center_x(Fill)
        .padding(Padding::new(32.0).top(44.0).bottom(40.0));

    scrolling::vertical(body, |scroll| scroll.width(Fill).height(Fill))
}

fn brand_tile<'a>(dark: bool, cs: Colors) -> Element<'a, Message> {
    let fill = style::mix_color(cs.surface_raised, cs.accent, if dark { 0.14 } else { 0.08 });
    let edge = style::mix_color(cs.line, cs.accent, if dark { 0.34 } else { 0.28 });
    container(brand::mark(dark, 24))
        .center(44)
        .style(move |_| container::Style {
            background: Some(fill.into()),
            border: border::rounded(11.0).width(1).color(edge),
            ..Default::default()
        })
        .into()
}

fn hero<'a>(dark: bool, cs: Colors) -> Element<'a, Message> {
    let wt = i18n::workbench();
    row![
        brand_tile(dark, cs),
        column![
            style::ui_text(wt.open_workspace)
                .size(style::scaled(20.0))
                .font(style::ui_font_semibold())
                .color(cs.text),
            style::ui_text(wt.home_subtitle)
                .size(style::text_sm())
                .color(cs.muted),
        ]
        .spacing(4)
        .width(Fill),
    ]
    .spacing(14)
    .align_y(Center)
    .width(Fill)
    .into()
}

fn error_banner<'a>(error: &'a str, can_retry: bool, cs: Colors) -> Element<'a, Message> {
    let mut banner = row![
        lucide::CIRCLE_ALERT.sized(15).color(cs.danger),
        style::ui_text(error)
            .size(style::text_size())
            .color(cs.danger)
            .width(Fill),
    ]
    .spacing(10)
    .align_y(Center);
    if can_retry {
        banner = banner.push(
            style::control(i18n::common().retry, ButtonStyle::Outline)
                .size(Size::Sm)
                .on_press(Message::Retry),
        );
    }
    container(banner)
        .padding([10, 14])
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(cs.danger.scale_alpha(0.08).into()),
            border: border::rounded(9.0)
                .width(1)
                .color(cs.danger.scale_alpha(0.35)),
            ..Default::default()
        })
        .into()
}

fn quick_actions<'a>(cs: Colors) -> Element<'a, Message> {
    let wt = i18n::workbench();
    let pt = i18n::panels();
    row![
        action_card(
            lucide::FOLDER_OPEN,
            wt.add_project,
            wt.home_action_local_desc,
            true,
            Message::OpenPicker(picker::Source::Local),
            cs,
        ),
        action_card(
            lucide::FOLDER_PLUS,
            pt.picker_new_project,
            wt.home_action_new_desc,
            false,
            Message::OpenPicker(picker::Source::New),
            cs,
        ),
        action_card(
            lucide::GIT_BRANCH,
            pt.picker_repo_url,
            wt.home_action_clone_desc,
            false,
            Message::OpenPicker(picker::Source::Clone),
            cs,
        ),
    ]
    .spacing(10)
    .width(Fill)
    .into()
}

fn action_card<'a>(
    icon: Icon,
    title: &'static str,
    description: &'static str,
    primary: bool,
    message: Message,
    cs: Colors,
) -> Element<'a, Message> {
    let dark = style::is_dark(cs.background);
    let badge_bg = if primary {
        cs.accent.scale_alpha(if dark { 0.18 } else { 0.13 })
    } else {
        cs.surface
    };
    let badge_fg = if primary { cs.accent } else { cs.muted };
    let icon_badge = container(icon.sized(15).color(badge_fg))
        .center(28)
        .style(move |_| container::Style {
            background: Some(badge_bg.into()),
            border: border::rounded(7.0),
            ..Default::default()
        });
    let top = row![
        icon_badge,
        Space::new().width(Fill),
        lucide::ARROW_UP_RIGHT
            .sized(13)
            .color(if primary { cs.accent } else { cs.muted }),
    ]
    .align_y(Center);
    let body = column![
        top,
        style::ui_text(title)
            .size(style::text_sm())
            .font(style::ui_font_semibold())
            .color(cs.text),
        style::ui_text(description)
            .size(style::scaled(11.5))
            .color(cs.muted),
    ]
    .spacing(6)
    .width(Fill);

    let rest_bg = if primary {
        style::mix_color(cs.surface_raised, cs.accent, if dark { 0.10 } else { 0.05 })
    } else {
        cs.surface_raised
    };
    let hover_bg = if primary {
        style::mix_color(cs.surface_raised, cs.accent, if dark { 0.17 } else { 0.11 })
    } else {
        style::mix_color(cs.surface_raised, cs.selected, 0.45)
    };
    let rest_border = if primary {
        style::mix_color(cs.line, cs.accent, if dark { 0.42 } else { 0.36 })
    } else {
        cs.line
    };
    let hover_border = if primary {
        cs.accent
    } else {
        style::mix_color(cs.line, cs.accent, 0.42)
    };

    Pressable::new(container(body).padding([12, 14]).width(Fill))
        .width(Fill)
        .height(Length::Shrink)
        .style(move |_, status| {
            let active = matches!(status, Status::Hovered | Status::Pressed);
            iced::widget::button::Style {
                background: Some(if active { hover_bg } else { rest_bg }.into()),
                border: border::rounded(10.0).width(1).color(if active {
                    hover_border
                } else {
                    rest_border
                }),
                text_color: cs.text,
                ..Default::default()
            }
        })
        .ring(focus_ring)
        .on_press(message)
        .into()
}

fn recent_projects_section<'a>(
    projects: &[&'a Project],
    thread_counts: &BTreeMap<&str, usize>,
    cs: Colors,
) -> Element<'a, Message> {
    let wt = i18n::workbench();
    let mut grid = column![section_heading(wt.home_recent_projects, cs)]
        .spacing(8)
        .width(Fill);

    for pair in projects
        .iter()
        .take(RECENT_PROJECTS)
        .copied()
        .collect::<Vec<_>>()
        .chunks(2)
    {
        let mut line = row![].spacing(10).width(Fill);
        for project in pair {
            let count = thread_counts.get(project.id.as_str()).copied().unwrap_or(0);
            line = line.push(project_card(project, count, cs));
        }
        if pair.len() == 1 {
            line = line.push(Space::new().width(Fill));
        }
        grid = grid.push(line);
    }

    grid.into()
}

fn project_card<'a>(project: &'a Project, threads: usize, cs: Colors) -> Element<'a, Message> {
    let locale = i18n::current();
    let mut top = row![
        style::project_icon(&project.title),
        style::ellipsized::label(&project.title, cs.text, Fill),
    ]
    .spacing(8)
    .align_y(Center);
    if threads > 0 {
        top = top.push(
            style::ui_text(locale.home_project_threads(threads))
                .size(style::scaled(11.0))
                .color(cs.muted)
                .wrapping(text::Wrapping::None),
        );
    }
    let path = compact_path(&project.root);
    let content = column![
        top,
        container(
            style::ui_text(path)
                .size(style::scaled(11.0))
                .color(cs.muted)
                .wrapping(text::Wrapping::None),
        )
        .width(Fill)
        .clip(true),
    ]
    .spacing(5)
    .width(Fill);

    let hover_bg = style::mix_color(cs.surface_raised, cs.selected, 0.45);
    let hover_border = style::mix_color(cs.line, cs.accent, 0.4);
    Pressable::new(container(content).padding([10, 12]).width(Fill))
        .width(Fill)
        .style(move |_, status| {
            let active = matches!(status, Status::Hovered | Status::Pressed);
            iced::widget::button::Style {
                background: Some(if active { hover_bg } else { cs.surface_raised }.into()),
                border: border::rounded(9.0).width(1).color(if active {
                    hover_border
                } else {
                    cs.line
                }),
                text_color: cs.text,
                ..Default::default()
            }
        })
        .ring(focus_ring)
        .on_press(Message::SelectProject(project.id.clone()))
        .into()
}

fn recent_threads_section<'a>(
    threads: &[(&'a Thread, &'a Project, OffsetDateTime)],
    providers: Option<&'a ProviderCatalogs>,
    now: OffsetDateTime,
    cs: Colors,
) -> Element<'a, Message> {
    let locale = i18n::current();
    let wt = locale.workbench();
    let mut list = column![].width(Fill);
    for (index, &(thread, project, activity)) in threads.iter().enumerate() {
        if index > 0 {
            list = list.push(separator());
        }
        let active = thread.runs.last().filter(|run| run.status.is_active());
        let elapsed = locale.relative_elapsed((now - activity).whole_seconds(), active.is_some());
        let provider_id = active.map_or(thread.model.instance_id.as_str(), |run| {
            run.model.instance_id.as_str()
        });
        let driver = providers
            .and_then(|catalogs| catalogs.get(provider_id))
            .map(|catalog| catalog.driver)
            .or_else(|| fallback_driver(provider_id));
        let marker: Element<'a, Message> = if active.is_some() || thread.metadata.unread {
            lucide::CIRCLE.sized(7).color(cs.accent).into()
        } else {
            lucide::MESSAGE_SQUARE.sized(13).color(cs.muted).into()
        };
        let project_chip = container(
            style::ui_text(sidebar::short(&project.title, 20))
                .size(style::scaled(11.0))
                .color(cs.muted)
                .wrapping(text::Wrapping::None),
        )
        .padding([2, 7])
        .style(move |_| container::Style {
            background: Some(cs.surface.into()),
            border: border::rounded(5.0),
            ..Default::default()
        });
        let row_content = row![
            container(marker).center_x(14),
            style::ellipsized::label(&thread.title, cs.text, Fill),
            project_chip,
            style::ui_text(elapsed)
                .size(style::scaled(11.0))
                .color(if active.is_some() {
                    cs.accent
                } else {
                    cs.muted
                })
                .wrapping(text::Wrapping::None),
            brand::provider_icon(driver, cs.muted, 13),
        ]
        .spacing(8)
        .align_y(Center)
        .width(Fill);

        let hover_bg = style::mix_color(cs.surface_raised, cs.selected, 0.5);
        let item = Pressable::new(container(row_content).padding([9, 12]).width(Fill))
            .width(Fill)
            .style(move |_, status| {
                let hovered = matches!(status, Status::Hovered | Status::Pressed);
                iced::widget::button::Style {
                    background: hovered.then(|| hover_bg.into()),
                    text_color: cs.text,
                    ..Default::default()
                }
            })
            .ring(focus_ring)
            .on_press(Message::SelectThread(thread.id.clone()));
        list = list.push(item);
    }

    let frame = container(list)
        .width(Fill)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(cs.surface_raised.into()),
            border: border::rounded(10.0).width(1).color(cs.line),
            ..Default::default()
        });

    column![section_heading(wt.home_recent_threads, cs), frame]
        .spacing(8)
        .width(Fill)
        .into()
}

fn footer_strip<'a>(
    providers: Option<&'a ProviderCatalogs>,
    keybindings: &'a Keybindings,
    remote: bool,
    cs: Colors,
) -> Option<Element<'a, Message>> {
    let locale = i18n::current();
    let wt = locale.workbench();
    let mut rows = column![].spacing(10).width(Fill);
    let mut has_agents = false;

    if !remote && let Some(catalogs) = providers {
        let mut ready = catalogs
            .values()
            .filter(|catalog| catalog.enabled && catalog.available)
            .collect::<Vec<_>>();
        ready.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        let total = catalogs.values().filter(|catalog| catalog.enabled).count();

        let mut agent_line = row![
            style::ui_text(wt.home_agents_title)
                .size(style::scaled(11.5))
                .font(style::ui_font_medium())
                .color(cs.muted),
        ]
        .spacing(8)
        .align_y(Center);

        if ready.is_empty() {
            agent_line = agent_line.push(
                style::ui_text(wt.home_agents_empty)
                    .size(style::scaled(11.5))
                    .color(cs.muted),
            );
        } else {
            for catalog in ready.iter().take(4) {
                let chip = container(
                    row![
                        brand::provider_icon(Some(catalog.driver), cs.text, 12),
                        style::ui_text(catalog.display_name.clone())
                            .size(style::scaled(11.0))
                            .color(cs.text)
                            .wrapping(text::Wrapping::None),
                        lucide::CIRCLE.sized(6).color(cs.success),
                    ]
                    .spacing(5)
                    .align_y(Center),
                )
                .padding([3, 8])
                .style(move |_| container::Style {
                    background: Some(cs.surface_raised.into()),
                    border: border::rounded(6.0).width(1).color(cs.line),
                    ..Default::default()
                });
                agent_line = agent_line.push(chip);
            }
            if ready.len() > 4 || ready.len() < total {
                agent_line = agent_line.push(
                    style::ui_text(locale.home_agents_ready(ready.len(), total.max(ready.len())))
                        .size(style::scaled(11.0))
                        .color(cs.muted),
                );
            }
        }

        agent_line = agent_line.push(Space::new().width(Fill)).push(
            style::control(wt.home_agents_configure, ButtonStyle::Quiet)
                .size(Size::Xs)
                .on_press(Message::ConfigureProviders),
        );
        rows = rows.push(agent_line);
        has_agents = true;
    }

    let shortcuts = [
        ("command-palette", wt.home_shortcut_palette),
        ("open-project", wt.home_shortcut_open),
        ("terminal", wt.home_shortcut_terminal),
    ]
    .into_iter()
    .filter_map(|(id, label)| keybindings.chord_for(id).map(|chord| (chord, label)))
    .collect::<Vec<_>>();

    if !shortcuts.is_empty() {
        if has_agents {
            rows = rows.push(separator());
        }
        let mut hints = row![
            style::ui_text(wt.home_shortcuts_title)
                .size(style::scaled(11.5))
                .font(style::ui_font_medium())
                .color(cs.muted),
        ]
        .spacing(12)
        .align_y(Center);
        for (chord, label) in shortcuts {
            hints = hints.push(
                row![
                    kbd(chord),
                    style::ui_text(label)
                        .size(style::scaled(11.5))
                        .color(cs.muted),
                ]
                .spacing(5)
                .align_y(Center),
            );
        }
        rows = rows.push(hints);
    } else if !has_agents {
        return None;
    }

    Some(
        container(rows)
            .padding([11, 14])
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(cs.surface.scale_alpha(0.65).into()),
                border: border::rounded(10.0).width(1).color(cs.line),
                ..Default::default()
            })
            .into(),
    )
}

fn section_heading<'a>(label: &'static str, cs: Colors) -> Element<'a, Message> {
    style::ui_text(label)
        .size(style::scaled(11.5))
        .font(style::ui_font_medium())
        .color(cs.muted)
        .into()
}

fn focus_ring(theme: &iced::Theme, _: Status, focused: bool) -> Option<Ring> {
    let theme = tokens(theme);
    focused.then(|| Ring {
        color: theme.palette.ring.scale_alpha(0.5),
        width: 2.0,
        radius: theme.radius_md().into(),
    })
}

fn fallback_driver(instance_id: &str) -> Option<ProviderDriver> {
    match instance_id {
        "codex" => Some(ProviderDriver::Codex),
        "claude" => Some(ProviderDriver::Claude),
        "opencode" => Some(ProviderDriver::OpenCode),
        "pi" => Some(ProviderDriver::Pi),
        "antigravity" => Some(ProviderDriver::Antigravity),
        _ => None,
    }
}

fn compact_path(path: &Path) -> String {
    let parts = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            Component::Prefix(prefix) => Some(prefix.as_os_str().to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>();
    if parts.len() <= 3 {
        return path.display().to_string();
    }
    let tail = &parts[parts.len() - 3..];
    format!("…/{}", tail.join("/"))
}
