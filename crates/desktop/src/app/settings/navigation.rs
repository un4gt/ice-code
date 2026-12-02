use iced::{
    Color, Element, Fill, Task,
    widget::{Id, column, container, operation, row, scrollable::AbsoluteOffset, svg, text},
};
use shadcn_iced::{button::Size as ButtonSize, icon::lucide, input::input, kbd::kbd};

use super::{Message, Page};
use crate::app::{
    scrolling,
    style::{self, ButtonStyle, Colors},
};

pub(super) const CONTENT: Id = Id::new("settings-content");
pub(in crate::app) const SEARCH: Id = Id::new("settings-search");
pub(super) const SIDEBAR_WIDTH: f32 = 240.0;

#[cfg(test)]
mod tests;

const SECTIONS: &[(Option<&str>, &[Page])] = &[
    (
        None,
        &[
            Page::General,
            Page::Appearance,
            Page::Chat,
            Page::Diffs,
            Page::Keybindings,
            Page::Voice,
            Page::Snapshots,
        ],
    ),
    (
        Some("Agents"),
        &[
            Page::Providers,
            Page::Threads,
            Page::Browser,
            Page::Devices,
            Page::ScheduledTasks,
        ],
    ),
    (
        Some("Code"),
        &[
            Page::Projects,
            Page::Languages,
            Page::SourceControl,
            Page::Worktrees,
        ],
    ),
    (Some("Connections"), &[Page::Environments, Page::Access]),
    (
        None,
        &[Page::Maintenance, Page::Labs, Page::About, Page::Archive],
    ),
];

#[derive(Clone, Copy)]
pub(super) struct SearchResult {
    pub(super) page: Page,
    pub(super) title: &'static str,
}

const ROWS: &[(Page, &[&str])] = &[
    (
        Page::General,
        &[
            "Project grouping",
            "Project order",
            "Working section",
            "User message timestamps",
            "In-app notifications",
            "Thread notifications",
            "Time format",
            "Unpin confirmation",
            "Archive confirmation",
            "Delete confirmation",
        ],
    ),
    (
        Page::Appearance,
        &[
            "Themes",
            "Color mode",
            "Thread details",
            "Chat width",
            "Chat font",
            "Chat font size",
            "Input font",
            "Input font size",
            "Word wrap",
        ],
    ),
    (
        Page::Chat,
        &[
            "Send shortcut",
            "Advanced",
            "Show skills in slash menu",
            "Follow-ups",
            "Follow-up behavior",
        ],
    ),
    (
        Page::Providers,
        &[
            "Thread title model",
            "Status",
            "Display name",
            "Binary path",
            "Include other provider usage",
        ],
    ),
    (
        Page::Threads,
        &[
            "Settings scope",
            "Model",
            "Fallback model",
            "Workspace",
            "Permissions",
            "Thinking",
            "Auto-settle inactive threads",
        ],
    ),
    (
        Page::SourceControl,
        &[
            "Review guides (beta)",
            "Commit and pull request writing",
            "Custom instructions",
        ],
    ),
    (Page::Worktrees, &["Start from remote", "Worktree location"]),
    (
        Page::Languages,
        &["Built-in languages", "Downloadable languages"],
    ),
    (
        Page::Maintenance,
        &[
            "Provider update checks",
            "Background activity",
            "Configuration file",
        ],
    ),
    (
        Page::About,
        &[
            "Version",
            "Update track",
            "Desktop updates",
            "Open source licenses",
        ],
    ),
];

pub(super) fn search(query: &str) -> impl Iterator<Item = SearchResult> + use<> {
    let query = query.trim().to_lowercase();
    SECTIONS
        .iter()
        .flat_map(|(_, pages)| pages.iter().copied())
        .flat_map(|page| {
            let rows = ROWS
                .iter()
                .find_map(|(candidate, rows)| (page == *candidate).then_some(*rows))
                .unwrap_or_default();
            [page.name()]
                .into_iter()
                .chain(rows.iter().copied())
                .map(move |title| SearchResult { page, title })
        })
        .filter(move |result| {
            !query.is_empty()
                && query
                    .split_whitespace()
                    .all(|word| result.title.to_lowercase().contains(word))
        })
}

pub(super) fn sidebar(page: Page, query: &str, cs: Colors) -> Element<'_, Message> {
    let search_box = row![
        lucide::SEARCH.sized(15).color(cs.muted),
        input("Search", query)
            .id(SEARCH)
            .chromeless(true)
            .padding([4, 0])
            .on_input(Message::Search)
            .on_submit(Message::SubmitSearch)
            .width(Fill),
        if query.is_empty() {
            container(kbd("/")).into()
        } else {
            style::icon_button(
                lucide::X,
                "Clear search",
                ButtonStyle::Quiet,
                Some(Message::Search(String::new())),
            )
        }
    ]
    .align_y(iced::Center)
    .spacing(8);
    let search_box = container(search_box).padding([2, 8]);
    let body = if query.trim().is_empty() {
        column(SECTIONS.iter().map(|(heading, pages)| {
            let mut group = column![].spacing(4);
            if let Some(heading) = heading {
                group =
                    group.push(container(text(*heading).size(12).color(cs.muted)).padding([2, 7]));
            }
            for target in *pages {
                let selected =
                    *target == page || (*target == Page::About && page == Page::Licenses);
                let ink = if selected { cs.text } else { cs.muted };
                group = group.push(
                    style::control_with(
                        row![
                            icon(*target, ink),
                            text(target.name()).size(14).color(ink).width(Fill),
                        ]
                        .spacing(9)
                        .align_y(iced::Center),
                        if selected {
                            ButtonStyle::Selected
                        } else {
                            ButtonStyle::Plain
                        },
                    )
                    .size(ButtonSize::Default)
                    .padding_x(10.0)
                    .width(Fill)
                    .on_press(Message::Page(*target)),
                );
            }
            group.into()
        }))
        .spacing(16)
    } else {
        let mut results = search(query).peekable();
        if results.peek().is_none() {
            column![container(text("No matching settings").size(13).color(cs.muted)).padding(8)]
        } else {
            column(results.map(|result| {
                let label = column![
                    text(result.title).size(13),
                    (result.title != result.page.name())
                        .then(|| text(result.page.name()).size(11).color(cs.muted)),
                ]
                .width(Fill);
                style::control_with(
                    row![icon(result.page, cs.muted), label]
                        .spacing(8)
                        .align_y(iced::Center),
                    ButtonStyle::Plain,
                )
                .width(Fill)
                .padding_x(10.0)
                .on_press(Message::Reveal(result.page, result.title))
                .into()
            }))
            .spacing(3)
        }
    };
    style::surface(
        column![
            search_box,
            scrolling::vertical(body, |scroll| scroll.height(Fill))
        ]
        .padding([8, 9])
        .spacing(7),
        cs.sidebar,
        0.0,
    )
    .width(SIDEBAR_WIDTH - 1.0)
    .height(Fill)
    .into()
}

fn icon(page: Page, color: Color) -> Element<'static, Message> {
    let icon = match page {
        Page::General => lucide::SETTINGS_2,
        Page::Appearance => lucide::PALETTE,
        Page::Chat => lucide::MESSAGE_SQUARE_TEXT,
        Page::Diffs => lucide::FILE_DIFF,
        Page::Keybindings => lucide::KEYBOARD,
        Page::Voice => lucide::MIC,
        Page::Providers => lucide::BOT,
        Page::Threads => lucide::MESSAGES_SQUARE,
        Page::Browser => lucide::GLOBE,
        Page::Devices => lucide::SMARTPHONE,
        Page::ScheduledTasks => lucide::CALENDAR_CLOCK,
        Page::Projects => lucide::PANELS_TOP_LEFT,
        Page::Languages => lucide::CODE_XML,
        Page::SourceControl => lucide::GIT_BRANCH,
        Page::Worktrees => lucide::FOLDER_TREE,
        Page::Environments => lucide::SERVER,
        Page::Access => lucide::SHIELD_CHECK,
        Page::Maintenance => lucide::WRENCH,
        Page::Labs => lucide::FLASK_CONICAL,
        Page::About | Page::Licenses => lucide::INFO,
        Page::Archive => lucide::ARCHIVE,
        Page::Snapshots => {
            return svg(svg::Handle::from_memory(
                include_bytes!("../../../../../assets/settings/snapshot.svg").as_slice(),
            ))
            .width(16)
            .height(16)
            .style(move |_, _| svg::Style { color: Some(color) })
            .into();
        }
    };
    icon.sized(16).color(color).into()
}

pub(super) fn row_id(title: &str) -> Id {
    Id::from(format!("settings-row/{title}"))
}

pub(super) fn scroll_to_top() -> Task<Message> {
    operation::scroll_to(CONTENT, AbsoluteOffset { x: 0.0, y: 0.0 })
}

pub(super) fn reveal(title: &'static str) -> Task<Message> {
    scrolling::locate(CONTENT, row_id(title)).then(|position| {
        operation::scroll_to(
            CONTENT,
            AbsoluteOffset {
                x: 0.0,
                y: position.unwrap_or_default(),
            },
        )
    })
}
