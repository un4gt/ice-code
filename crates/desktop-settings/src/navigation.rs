use std::sync::LazyLock;

use ice_ui::Element;
use ice_ui::input::input;
use iced::{
    Border, Color, Fill, Length, Task, border,
    widget::{Id, Image, column, container, operation, row, scrollable::AbsoluteOffset},
};
use shadcn_iced::{button::Size as ButtonSize, icon::lucide, kbd::kbd};

use super::{Message, Page, rem, text_sm, text_xs, ui_font_medium, ui_font_semibold, ui_text};
use crate::{
    brand::SvgMask,
    i18n::{self, Locale},
    scrolling,
    style::{self, ButtonStyle, Colors, Radius},
};

pub(super) const CONTENT: Id = Id::new("settings-content");
pub const SEARCH: Id = Id::new("settings-search");

pub(super) fn sidebar_width() -> f32 {
    rem(15.0)
}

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
        &[
            Page::Advanced,
            Page::Maintenance,
            Page::Labs,
            Page::About,
            Page::Archive,
        ],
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

const fn row_with_keywords(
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
            row_with_keywords(
                "Chat background",
                |l| l.settings().chat_background,
                "wallpaper background image opacity chat 图片 壁纸 背景 透明度",
            ),
            row_entry("Color mode", |l| l.settings().color_mode_group),
            row_with_keywords(
                "Display language",
                |l| l.settings().language_title,
                "language lang locale english chinese 中文 简体中文 语言",
            ),
            row_entry("Thread details", |l| l.settings().thread_details_title),
            row_with_keywords(
                "Animations",
                |l| l.settings().animations_title,
                "animation animations motion transition reduce 动画 动效 过渡",
            ),
            row_entry("Chat width", |l| l.settings().chat_width_title),
            row_with_keywords(
                "Interface font",
                |l| l.settings().ui_font_title,
                "ui interface font sidebar panel settings 界面 字体 侧边栏 面板 设置",
            ),
            row_with_keywords(
                "Interface font size",
                |l| l.settings().ui_font_size_title,
                "ui interface font size sidebar panel settings 界面 字号 大小 侧边栏 面板 设置",
            ),
            row_entry("Chat font", |l| l.settings().chat_font_title),
            row_entry("Chat font size", |l| l.settings().chat_font_size_title),
            row_entry("Input font", |l| l.settings().input_font_title),
            row_entry("Input font size", |l| l.settings().input_font_size_title),
            row_with_keywords(
                "Terminal font",
                |l| l.settings().terminal_font_title,
                "terminal monospace nerd font shell 终端 等宽 字体 图标",
            ),
            row_entry("Word wrap", |l| l.settings().word_wrap_title),
            row_with_keywords(
                "Render math",
                |l| l.settings().render_math_title,
                "math latex equations ratex 数学 公式 渲染",
            ),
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
        Page::Projects,
        &[row_with_keywords(
            "Default projects directory",
            |l| l.settings().default_projects_dir_title,
            "default project folder base directory home path 默认 项目 目录 路径",
        )],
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
        Page::Access,
        &[
            row_with_keywords(
                "Network access",
                |l| l.settings().network_access_title,
                "network access lan sharing remote port host 局域网 网络 访问 共享 端口",
            ),
            row_with_keywords(
                "Trusted public address",
                |l| l.settings().public_origin_title,
                "https origin reverse proxy tunnel frp 公网 域名 隧道 反向代理",
            ),
            #[cfg(windows)]
            row_with_keywords(
                "WSL backend",
                |l| l.settings().wsl_backend_title,
                "wsl linux distro backend 后端 发行版",
            ),
            row_with_keywords(
                "MCP URL",
                |l| l.settings().mcp_url_title,
                "mcp endpoint url http server client 接口 地址",
            ),
            row_with_keywords(
                "Authorized clients",
                |l| l.settings().authorized_clients_title,
                "clients pairing link revoke token mcp 客户端 配对 链接 授权",
            ),
        ],
    ),
    (
        Page::Advanced,
        &[row_with_keywords(
            "Rendering engine",
            |l| l.settings().render_engine_title,
            "renderer backend gpu cpu wgpu tiny-skia tiny skia cpui 图形 后端 显卡",
        )],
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
            row_with_keywords(
                "Desktop log level",
                |l| l.settings().log_level_title,
                "diagnostics log level trace debug rust_log 日志 级别 诊断 调试 跟踪",
            ),
            row_with_keywords(
                "Desktop memory diagnostics",
                |l| l.settings().memory_diagnostics_title,
                "cache memory sampling usage rss 日志 内存 采样 缓存 占用",
            ),
            row_with_keywords(
                "Desktop logs",
                |l| l.settings().log_folder_title,
                "logs folder 日志 文件夹",
            ),
            row_entry("Configuration file", |l| l.settings().config_file_title),
        ],
    ),
    (
        Page::About,
        &[
            row_entry("Version", |l| l.settings().version_title),
            row_with_keywords(
                "Command line",
                |l| l.settings().cli_command_title,
                "cli command ice terminal path install uninstall 命令行 终端 安装 卸载",
            ),
            row_entry("Update track", |l| l.settings().update_track_title),
            row_entry("Desktop updates", |l| l.settings().desktop_updates_title),
            row_entry("Open source licenses", |l| l.settings().page_licenses),
        ],
    ),
];

fn matches_bilingual(query: &str, en: &str, zh: &str, key: &str, keywords: &str) -> bool {
    if query.is_empty() {
        return false;
    }
    let en = en.to_lowercase();
    let zh = zh.to_lowercase();
    let key = key.to_lowercase();
    let keywords = keywords.to_lowercase();
    query.split_whitespace().all(|word| {
        en.contains(word) || zh.contains(word) || key.contains(word) || keywords.contains(word)
    })
}

pub(super) fn search(query: &str) -> impl Iterator<Item = SearchResult> + use<> {
    let query = query.trim().to_lowercase();
    let locale = i18n::current();
    SECTIONS
        .iter()
        .flat_map(|(_, pages)| pages.iter().copied())
        .flat_map(move |page| {
            let rows = ROWS
                .iter()
                .find_map(|(candidate, rows)| (page == *candidate).then_some(*rows))
                .unwrap_or_default();
            let page_entry = std::iter::once((
                SearchResult {
                    page,
                    key: page.name_in(Locale::En),
                    title: page.name_in(locale),
                },
                page.name_in(Locale::En),
                page.name_in(Locale::ZhCn),
                "",
            ));
            let row_entries = rows.iter().copied().map(move |row| {
                (
                    SearchResult {
                        page,
                        key: row.key,
                        title: (row.title)(locale),
                    },
                    (row.title)(Locale::En),
                    (row.title)(Locale::ZhCn),
                    row.keywords,
                )
            });
            page_entry.chain(row_entries)
        })
        .filter_map(move |(result, en, zh, keywords)| {
            matches_bilingual(&query, en, zh, result.key, keywords).then_some(result)
        })
}

pub(super) fn sidebar(page: Page, query: &str, cs: Colors) -> Element<'_, Message> {
    let locale = i18n::current();
    let t = locale.settings();
    let common = locale.common();
    let search_box = row![
        lucide::SEARCH.sized(13.5).color(cs.faint),
        input(common.search, query)
            .id(SEARCH)
            .text_size(text_sm())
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
    let search_stroke = if query.is_empty() {
        cs.border_subtle
    } else {
        cs.accent.scale_alpha(0.6)
    };
    let search_box =
        style::bordered_surface(search_box, cs.surface_subtle, search_stroke, Radius::SM)
            .height(rem(2.25))
            .align_y(iced::Center)
            .padding([0, 8]);
    let body = if query.trim().is_empty() {
        column(SECTIONS.iter().map(|(heading, pages)| {
            let mut group = column![].spacing(rem(0.125));
            if let Some(heading) = heading {
                group = group.push(
                    container(
                        ui_text(heading.label(locale))
                            .size(text_xs())
                            .font(ui_font_semibold())
                            .color(cs.faint),
                    )
                    .padding([0.0, rem(0.625)]),
                );
            }
            for target in *pages {
                let selected =
                    *target == page || (*target == Page::About && page == Page::Licenses);
                let ink = if selected { cs.text } else { cs.muted };
                let mut label = ui_text(target.name())
                    .size(text_sm())
                    .color(ink)
                    .width(Fill);
                if selected {
                    label = label.font(ui_font_medium());
                }
                group = group.push(
                    style::control_with(
                        row![icon(*target, if selected { cs.accent } else { ink }), label]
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
        .spacing(rem(0.85))
    } else {
        let mut results = search(query).peekable();
        if results.peek().is_none() {
            column![
                container(
                    ui_text(t.no_matching_settings)
                        .size(text_sm())
                        .color(cs.muted)
                )
                .padding(8)
            ]
        } else {
            column(results.map(|result| {
                let page_name = result.page.name();
                let label = column![
                    ui_text(result.title).size(text_sm()),
                    (result.title != page_name)
                        .then(|| ui_text(page_name).size(text_xs()).color(cs.muted)),
                ]
                .width(Fill);
                style::control_with(
                    row![icon(result.page, cs.muted), label]
                        .spacing(8)
                        .align_y(iced::Center),
                    ButtonStyle::Plain,
                )
                .width(Fill)
                .height(Length::Shrink)
                .padding([5.0, rem(0.625)])
                .on_press(Message::Reveal(result.page, result.key))
                .into()
            }))
            .spacing(3)
        }
    };
    let left_radius = (super::DIALOG_RADIUS - 1.0).max(0.0);
    container(
        column![
            search_box,
            scrolling::vertical(body, |scroll| scroll
                .id("settings-sidebar-scroll")
                .height(Fill))
        ]
        .padding(rem(0.5))
        .spacing(7),
    )
    .width(sidebar_width() - 1.0)
    .height(Fill)
    .clip(true)
    .style(move |_| container::Style {
        background: Some(cs.sidebar.into()),
        border: Border {
            radius: border::Radius {
                top_left: left_radius,
                top_right: 0.0,
                bottom_right: 0.0,
                bottom_left: left_radius,
            },
            ..Border::default()
        },
        ..Default::default()
    })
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
        Page::Advanced => lucide::SLIDERS_HORIZONTAL,
        Page::Maintenance => lucide::WRENCH,
        Page::Labs => lucide::FLASK_CONICAL,
        Page::About | Page::Licenses => lucide::INFO,
        Page::Archive => lucide::ARCHIVE,
        Page::Snapshots => {
            static SNAPSHOT_ICON: LazyLock<SvgMask> = LazyLock::new(|| {
                SvgMask::from_svg(include_bytes!("../../../assets/settings/snapshot.svg"), 32)
            });
            return Image::new(SNAPSHOT_ICON.tinted("settings/snapshot", color))
                .width(rem(1.0))
                .height(rem(1.0))
                .opacity(color.a.clamp(0.0, 1.0))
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
