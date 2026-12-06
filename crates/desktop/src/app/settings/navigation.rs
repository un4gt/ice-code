use iced::{
    Color, Element, Fill, Task,
    widget::{Id, column, container, operation, row, scrollable::AbsoluteOffset, svg, text},
};
use shadcn_iced::{button::Size as ButtonSize, icon::lucide, input::input, kbd::kbd};

use super::{Message, Page, TEXT_SM, TEXT_XS, rem};
use crate::app::{
    i18n::Locale,
    scrolling,
    style::{self, ButtonStyle, Colors},
};

pub(super) const CONTENT: Id = Id::new("settings-content");
pub(in crate::app) const SEARCH: Id = Id::new("settings-search");
pub(super) const SIDEBAR_WIDTH: f32 = rem(15.0);

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
enum SectionHeading {
    Agents,
    Code,
    Connections,
}

impl SectionHeading {
    const fn label(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self {
            Self::Agents => t.section_agents,
            Self::Code => t.section_code,
            Self::Connections => t.section_connections,
        }
    }
}

const SECTIONS: &[(Option<SectionHeading>, &[Page])] = &[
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
        Some(SectionHeading::Agents),
        &[
            Page::Providers,
            Page::Threads,
            Page::Browser,
            Page::Devices,
            Page::ScheduledTasks,
        ],
    ),
    (
        Some(SectionHeading::Code),
        &[
            Page::Projects,
            Page::Languages,
            Page::SourceControl,
            Page::Worktrees,
        ],
    ),
    (
        Some(SectionHeading::Connections),
        &[Page::Environments, Page::Access],
    ),
    (
        None,
        &[Page::Maintenance, Page::Labs, Page::About, Page::Archive],
    ),
];

#[derive(Clone, Copy)]
pub(super) struct SearchResult {
    pub(super) page: Page,
    pub(super) key: &'static str,
    pub(super) title: &'static str,
}

#[derive(Clone, Copy)]
struct Row {
    key: &'static str,
    title: fn(Locale) -> &'static str,
    keywords: &'static str,
}

const fn row_entry(key: &'static str, title: fn(Locale) -> &'static str) -> Row {
    Row {
        key,
        title,
        keywords: "",
    }
}

const fn row_entry_with_keywords(
    key: &'static str,
    title: fn(Locale) -> &'static str,
    keywords: &'static str,
) -> Row {
    Row {
        key,
        title,
        keywords,
    }
}

const ROWS: &[(Page, &[Row])] = &[
    (
        Page::General,
        &[
            row_entry_with_keywords(
                "Display language",
                |l| l.settings().language_title,
                "language english 语言 中文 简体中文",
            ),
            row_entry("Project grouping", |l| l.settings().project_grouping_title),
            row_entry("Project order", |l| l.settings().project_order_title),
            row_entry("Working section", |l| l.settings().working_section_title),
            row_entry("User message timestamps", |l| {
                l.settings().user_timestamps_title
            }),
            row_entry("In-app notifications", |l| {
                l.settings().in_app_notifications_title
            }),
            row_entry("Thread notifications", |l| {
                l.settings().thread_notifications_title
            }),
            row_entry("Time format", |l| l.settings().time_format_title),
            row_entry("Unpin confirmation", |l| {
                l.settings().unpin_confirmation_title
            }),
            row_entry("Archive confirmation", |l| {
                l.settings().archive_confirmation_title
            }),
            row_entry("Delete confirmation", |l| {
                l.settings().delete_confirmation_title
            }),
        ],
    ),
    (
        Page::Appearance,
        &[
            row_entry("Themes", |l| l.settings().themes_group),
            row_entry("Color mode", |l| l.settings().color_mode_group),
            row_entry("Thread details", |l| l.settings().thread_details_title),
            row_entry("Chat width", |l| l.settings().chat_width_title),
            row_entry("Chat font", |l| l.settings().chat_font_title),
            row_entry("Chat font size", |l| l.settings().chat_font_size_title),
            row_entry("Input font", |l| l.settings().input_font_title),
            row_entry("Input font size", |l| l.settings().input_font_size_title),
            row_entry("Word wrap", |l| l.settings().word_wrap_title),
        ],
    ),
    (
        Page::Chat,
        &[
            row_entry("Send shortcut", |l| l.settings().send_shortcut_title),
            row_entry("Advanced", |l| l.settings().advanced_group),
            row_entry("Show skills in slash menu", |l| {
                l.settings().slash_skills_title
            }),
            row_entry("Follow-ups", |l| l.settings().follow_ups_group),
            row_entry("Follow-up behavior", |l| {
                l.settings().follow_up_behavior_title
            }),
        ],
    ),
    (
        Page::Providers,
        &[
            row_entry("Thread title model", |l| {
                l.providers().thread_title_model_title
            }),
            row_entry("Status", |l| l.providers().status_title),
            row_entry("Display name", |l| l.providers().display_name_title),
            row_entry("Binary path", |l| l.providers().binary_path_title),
            row_entry("Include other provider usage", |l| {
                l.providers().include_other_usage_title
            }),
        ],
    ),
    (
        Page::Threads,
        &[
            row_entry("Settings scope", |l| l.settings().settings_scope_title),
            row_entry("Model", |l| l.settings().model_title),
            row_entry("Fallback model", |l| l.settings().fallback_model_title),
            row_entry("Workspace", |l| l.settings().workspace_label),
            row_entry("Permissions", |l| l.settings().permissions_title),
            row_entry("Thinking", |l| l.settings().thinking_title),
            row_entry("Auto-settle inactive threads", |l| {
                l.settings().auto_settle_title
            }),
        ],
    ),
    (
        Page::SourceControl,
        &[
            row_entry("Review guides (beta)", |l| l.settings().review_guides_title),
            row_entry("Commit and pull request writing", |l| {
                l.settings().writing_title
            }),
            row_entry("Custom instructions", |l| {
                l.settings().custom_instructions_title
            }),
        ],
    ),
    (
        Page::Worktrees,
        &[
            row_entry("Start from remote", |l| {
                l.settings().start_from_remote_title
            }),
            row_entry("Worktree location", |l| {
                l.settings().worktree_location_title
            }),
        ],
    ),
    (
        Page::Languages,
        &[
            row_entry("Built-in languages", |l| {
                l.settings().languages_builtin_group
            }),
            row_entry("Downloadable languages", |l| {
                l.settings().languages_downloadable_group
            }),
        ],
    ),
    (
        Page::Maintenance,
        &[
            row_entry("Provider update checks", |l| {
                l.settings().provider_update_checks_title
            }),
            row_entry("Background activity", |l| {
                l.settings().background_activity_title
            }),
            row_entry("Configuration file", |l| l.settings().config_file_title),
        ],
    ),
    (
        Page::About,
        &[
            row_entry("Version", |l| l.settings().version_title),
            row_entry("Update track", |l| l.settings().update_track_title),
            row_entry("Desktop updates", |l| l.settings().desktop_updates_title),
            row_entry("Open source licenses", |l| l.settings().page_licenses),
        ],
    ),
];

pub(super) fn search(query: &str, locale: Locale) -> impl Iterator<Item = SearchResult> + use<> {
    let query = query.trim().to_lowercase();
    SECTIONS
        .iter()
        .flat_map(|(_, pages)| pages.iter().copied())
        .flat_map(move |page| {
            let rows = ROWS
                .iter()
                .find_map(|(candidate, rows)| (page == *candidate).then_some(*rows))
                .unwrap_or_default();
            let page_entry = (
                page.name(Locale::En),
                page.name(locale),
                page.name(Locale::En),
                "",
            );
            std::iter::once(page_entry)
                .chain(rows.iter().map(move |row| {
                    (
                        row.key,
                        (row.title)(locale),
                        (row.title)(Locale::En),
                        row.keywords,
                    )
                }))
                .map(move |(key, title, english, keywords)| {
                    (SearchResult { page, key, title }, english, keywords)
                })
        })
        .filter(move |(result, english, keywords)| {
            !query.is_empty()
                && query.split_whitespace().all(|word| {
                    result.title.to_lowercase().contains(word)
                        || english.to_lowercase().contains(word)
                        || result.key.to_lowercase().contains(word)
                        || keywords.to_lowercase().contains(word)
                })
        })
        .map(|(result, _, _)| result)
}

pub(super) fn sidebar(page: Page, query: &str, cs: Colors, locale: Locale) -> Element<'_, Message> {
    let common = locale.common();
    let settings = locale.settings();
    let search_box = row![
        lucide::SEARCH.sized(rem(1.0)).color(cs.muted),
        input(common.search, query)
            .id(SEARCH)
            .text_size(TEXT_SM)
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
                common.clear_search,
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
            let mut group = column![].spacing(rem(0.25));
            if let Some(heading) = heading {
                group = group.push(
                    container(text(heading.label(locale)).size(TEXT_XS).color(cs.muted))
                        .padding([0.0, rem(0.5)]),
                );
            }
            for target in *pages {
                let selected =
                    *target == page || (*target == Page::About && page == Page::Licenses);
                let ink = if selected { cs.text } else { cs.muted };
                group = group.push(
                    style::control_with(
                        row![
                            icon(*target, ink),
                            text(target.name(locale))
                                .size(TEXT_SM)
                                .color(ink)
                                .width(Fill),
                        ]
                        .spacing(rem(0.5))
                        .align_y(iced::Center),
                        if selected {
                            ButtonStyle::Selected
                        } else {
                            ButtonStyle::Plain
                        },
                    )
                    .size(ButtonSize::Xs)
                    .padding_x(rem(0.625))
                    .width(Fill)
                    .on_press(Message::Page(*target)),
                );
            }
            group.into()
        }))
        .spacing(rem(1.0))
    } else {
        let mut results = search(query, locale).peekable();
        if results.peek().is_none() {
            column![
                container(
                    text(settings.no_matching_settings)
                        .size(TEXT_SM)
                        .color(cs.muted)
                )
                .padding(8)
            ]
        } else {
            column(results.map(|result| {
                let page_name = result.page.name(locale);
                let label = column![
                    text(result.title).size(TEXT_SM),
                    (result.title != page_name)
                        .then(|| text(page_name).size(TEXT_XS).color(cs.muted)),
                ]
                .width(Fill);
                style::control_with(
                    row![icon(result.page, cs.muted), label]
                        .spacing(8)
                        .align_y(iced::Center),
                    ButtonStyle::Plain,
                )
                .width(Fill)
                .padding_x(rem(0.625))
                .on_press(Message::Reveal(result.page, result.key))
                .into()
            }))
            .spacing(3)
        }
    };
    style::surface(
        column![
            search_box,
            scrolling::vertical(body, |scroll| scroll
                .id("settings-sidebar-scroll")
                .height(Fill))
        ]
        .padding(rem(0.5))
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
            .width(rem(1.0))
            .height(rem(1.0))
            .style(move |_, _| svg::Style { color: Some(color) })
            .into();
        }
    };
    icon.sized(rem(1.0)).color(color).into()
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
