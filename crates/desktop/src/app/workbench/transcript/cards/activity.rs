use super::*;
use crate::app::i18n::workbench::transcript::{ActivityAction, ActivitySummary};
use iced::{
    Event, Length, Rectangle, Renderer, Theme,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer,
        widget::{Operation, Tree, tree},
    },
    widget::column,
    window,
};
use std::time::{Duration, Instant};

pub(super) fn thought_preview(item: &Activity) -> Option<String> {
    use pulldown_cmark::{Event, Parser};
    if item.kind != ActivityKind::Reasoning {
        return None;
    }
    let line = item
        .detail
        .as_deref()?
        .lines()
        .map(str::trim)
        .find(|s| !s.is_empty())?;
    let mut plain = String::new();
    for event in Parser::new(line) {
        if let Event::Text(s) | Event::Code(s) = event {
            plain.push_str(&s);
        }
    }
    let label = if plain.trim().is_empty() {
        line
    } else {
        plain.trim()
    };
    Some(super::super::super::sidebar::short(label, 120))
}

pub(super) fn current(item: &Activity) -> String {
    if let Some(label) = super::mcp_presentation::running_label(item) {
        return label;
    }
    let locale = i18n::current();
    let tt = locale.transcript();
    if let Some((integration, tool)) = item.integration() {
        return locale.activity_using_integration(integration, tool);
    }
    if item.is_read() {
        return tt.reading_files.into();
    }
    match item.kind {
        ActivityKind::Reasoning => thought_preview(item).unwrap_or_else(|| tt.thinking.into()),
        ActivityKind::Command => locale.activity_running(&super::super::super::sidebar::short(
            &single_line(display_command(&item.title)),
            64,
        )),
        ActivityKind::Edit => tt.editing_files.into(),
        ActivityKind::Search => tt.searching.into(),
        ActivityKind::Plan => tt.planning.into(),
        ActivityKind::Tool => locale.activity_using_tool(&super::super::super::sidebar::short(
            &single_line(&item.title),
            64,
        )),
        ActivityKind::Agent => super::super::super::sidebar::short(&single_line(&item.title), 64),
        ActivityKind::Compaction => tt.compacting_context.into(),
    }
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

// Condense the provider's shell launcher in single-line command previews.
fn display_command(title: &str) -> &str {
    for flag in [" -Command ", " -lc ", " -c ", " /c ", " /C "] {
        let Some((launcher, body)) = title.split_once(flag) else {
            continue;
        };
        let launcher_lower = launcher.to_ascii_lowercase();
        let executable = launcher_lower.trim_start_matches('"');
        let executable = executable.split_once('"').map_or_else(
            || executable.split_whitespace().next().unwrap_or_default(),
            |(path, _)| path,
        );
        let program = executable.rsplit(['/', '\\']).next();
        let matches_shell = match flag.trim() {
            "-Command" => matches!(
                program,
                Some("pwsh" | "pwsh.exe" | "powershell" | "powershell.exe")
            ),
            "-lc" | "-c" => matches!(
                program,
                Some("sh" | "bash" | "zsh" | "fish" | "bash.exe" | "sh.exe")
            ),
            "/c" | "/C" => matches!(program, Some("cmd" | "cmd.exe")),
            _ => false,
        };
        if !matches_shell {
            continue;
        }
        let body = body.trim();
        for quote in ['"', '\''] {
            if let Some(inner) = body.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) {
                return inner;
            }
        }
        return body;
    }
    title
}

pub(super) fn summary(items: &[&Activity]) -> String {
    let locale = i18n::current();
    let mut ice_actions: Vec<ActivityAction> = Vec::new();
    let mut integrations = std::collections::BTreeSet::new();
    let mut read_paths = std::collections::BTreeSet::new();
    let (mut reads, mut commands, mut edits, mut searches, mut tools, mut agents, mut plans) =
        (0, 0, 0, 0, 0, 0, 0);
    for item in items {
        if let Some((group, specific)) = super::mcp_presentation::summary_phrase(item) {
            if let Some(existing) = ice_actions
                .iter_mut()
                .find(|existing| existing.group == group)
            {
                existing.count += 1;
                if existing.count > 1 {
                    existing.specific = None;
                }
            } else {
                ice_actions.push(ActivityAction {
                    group,
                    count: 1,
                    specific,
                });
            }
        } else if let Some((server, _)) = item.integration() {
            integrations.insert(server);
        } else if item.is_read() {
            if item.read_paths.is_empty() {
                reads += 1;
            } else {
                read_paths.extend(&item.read_paths);
            }
        } else {
            match item.kind {
                ActivityKind::Command => commands += 1,
                ActivityKind::Edit => edits += 1,
                ActivityKind::Search => searches += 1,
                ActivityKind::Tool => tools += 1,
                ActivityKind::Agent => agents += 1,
                ActivityKind::Plan => plans += 1,
                ActivityKind::Reasoning | ActivityKind::Compaction => {}
            }
        }
    }
    locale
        .activity_summary(ActivitySummary {
            ice_actions,
            integrations: integrations.into_iter().collect(),
            commands,
            reads: reads + read_paths.len(),
            edits,
            searches,
            tools,
            agents,
            plans,
        })
        .unwrap_or_else(|| {
            items
                .iter()
                .rev()
                .find_map(|item| thought_preview(item))
                .unwrap_or_else(|| locale.transcript().reasoning_fallback.into())
        })
}

pub(super) fn entry<'a>(
    cards: &Cards<'_>,
    item: &'a Activity,
    run: Uuid,
    expanded: &HashSet<Disclosure>,
) -> Element<'a, Message> {
    let cs = cards.colors;
    let size = cards.preferences.typography.chat_size();
    let gap = size * 0.45;
    let mcp = super::mcp_presentation::entry_label(item);
    let color = match item.status {
        ActivityStatus::Failed => cs.danger,
        ActivityStatus::Interrupted => cs.muted.scale_alpha(0.6),
        _ => cs.muted,
    };
    let leading_icon: Element<'a, Message> = match mcp.as_ref().map(|(_, icon)| *icon) {
        Some(super::mcp_presentation::ToolIcon::Ice) => text("ICE")
            .size((size * 0.72).clamp(9.0, 11.0))
            .font(shadcn_iced::font::semibold())
            .color(color)
            .into(),
        Some(super::mcp_presentation::ToolIcon::Browser) => {
            lucide::GLOBE.sized(size).color(color).into()
        }
        Some(super::mcp_presentation::ToolIcon::PullRequest) => {
            lucide::GIT_PULL_REQUEST.sized(size).color(color).into()
        }
        Some(super::mcp_presentation::ToolIcon::Tool) => {
            lucide::WRENCH.sized(size).color(color).into()
        }
        None => {
            let icon = match item.kind {
                ActivityKind::Reasoning => lucide::BRAIN,
                ActivityKind::Plan => lucide::LIST_CHECKS,
                ActivityKind::Command => lucide::TERMINAL,
                ActivityKind::Edit => lucide::FILE_DIFF,
                ActivityKind::Tool => lucide::WRENCH,
                ActivityKind::Search => lucide::SEARCH,
                ActivityKind::Agent => lucide::BOT,
                ActivityKind::Compaction => lucide::MINIMIZE_2,
            };
            icon.sized(size).color(color).into()
        }
    };
    let full_command =
        (item.kind == ActivityKind::Command).then(|| display_command(&item.title).trim());
    let title = if let Some((label, _)) = mcp {
        super::super::super::sidebar::short(&single_line(&label), 85)
    } else if let Some(command) = full_command {
        super::super::super::sidebar::short(&single_line(command), 85)
    } else {
        thought_preview(item)
            .unwrap_or_else(|| super::super::super::sidebar::short(&single_line(&item.title), 85))
    };
    let command_truncated = full_command.is_some_and(|command| {
        command.contains('\n') || command.contains('\r') || title != command
    });
    let mut header = row![
        leading_icon,
        container(
            text(title)
                .size(size)
                .color(color)
                .wrapping(text::Wrapping::None)
        )
        .clip(true),
    ]
    .align_y(Center)
    .spacing(gap);
    let detail = item.detail.as_deref();
    if detail.is_none() && !command_truncated {
        return container(header).padding([gap * 0.5, gap]).into();
    }
    let key = Disclosure::Activity(run, item.id.clone());
    let open = expanded.contains(&key);
    let progress = cards.disclosures.progress(&key, open);
    let arrow = if open {
        lucide::CHEVRON_DOWN
    } else {
        lucide::CHEVRON_RIGHT
    };
    header = header.push(arrow.sized(size).color(color));
    let toggle = change_row(header, Message::Toggle(key), gap);
    if !open && progress <= 0.001 {
        return toggle;
    }
    let tt = i18n::transcript();
    let body: Element<'a, Message> = match item.kind {
        ActivityKind::Command => {
            let mut sections = column![].spacing(gap * 1.25).width(Fill);
            if command_truncated && let Some(command) = full_command {
                let command_text =
                    cards
                        .selection
                        .plain(command, size, shadcn_iced::font::mono(), None);
                let scroll =
                    crate::app::scrolling::vertical(command_text, |scroll| scroll.width(Fill));
                sections = sections.push(
                    column![
                        row![
                            text(tt.command).size(size).color(cs.muted),
                            Space::new().width(Fill),
                            copy(command, tt.copy_command),
                        ]
                        .align_y(Center),
                        container(scroll).max_height(180.0),
                    ]
                    .spacing(gap),
                );
            }
            if let Some(detail) = detail {
                let output = cards
                    .selection
                    .plain(detail, size, shadcn_iced::font::mono(), None);
                let scroll = crate::app::scrolling::vertical(output, |scroll| scroll.width(Fill));
                sections = sections.push(
                    column![
                        row![
                            text(tt.output).size(size).color(cs.muted),
                            Space::new().width(Fill),
                            copy(detail, tt.copy_output),
                        ]
                        .align_y(Center),
                        container(scroll).max_height(240.0),
                    ]
                    .spacing(gap),
                );
            }
            style::surface(sections, cs.muted.scale_alpha(0.055), gap)
                .padding(gap * 1.5)
                .into()
        }
        ActivityKind::Tool | ActivityKind::Edit => {
            let detail = detail.unwrap_or_default();
            let output = cards
                .selection
                .plain(detail, size, shadcn_iced::font::mono(), None);
            let scroll = crate::app::scrolling::vertical(output, |scroll| scroll.width(Fill));
            style::surface(
                column![
                    row![
                        text(tt.details).size(size).color(cs.muted),
                        Space::new().width(Fill),
                        copy(detail, tt.copy_output)
                    ]
                    .align_y(Center),
                    container(scroll).max_height(240.0),
                ]
                .spacing(gap),
                cs.muted.scale_alpha(0.055),
                gap,
            )
            .padding(gap * 1.5)
            .into()
        }
        _ => cards.selection.plain(
            detail.unwrap_or_default(),
            size,
            cards.preferences.typography.chat_font.font(),
            Some(cs.muted),
        ),
    };
    column![
        toggle,
        motion::collapse(
            progress,
            open,
            container(body).padding(iced::Padding::ZERO.left(size + 2.0 * gap).bottom(gap)),
        )
        .fade(true)
    ]
    .into()
}

pub(super) fn animated(label: String, size: f32, colors: Colors) -> Element<'static, Message> {
    Element::new(LiveLabel {
        text: text(label).size(size).wrapping(text::Wrapping::None).into(),
        colors,
    })
}

struct LiveLabel {
    text: Element<'static, Message>,
    colors: Colors,
}

impl Widget<Message, Theme, Renderer> for LiveLabel {
    fn tag(&self) -> tree::Tag {
        self.text.as_widget().tag()
    }
    fn state(&self) -> tree::State {
        self.text.as_widget().state()
    }
    fn size(&self) -> iced::Size<Length> {
        self.text.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.text.as_widget_mut().layout(tree, renderer, limits)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        op: &mut dyn Operation,
    ) {
        self.text
            .as_widget_mut()
            .operate(tree, layout, renderer, op);
    }
    fn update(
        &mut self,
        _: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && viewport.intersects(&layout.bounds())
        {
            shell.request_redraw_at(*now + Duration::from_millis(40));
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let draw = |renderer: &mut Renderer, color| {
            self.text.as_widget().draw(
                tree,
                renderer,
                theme,
                &renderer::Style { text_color: color },
                layout,
                cursor,
                viewport,
            )
        };
        draw(renderer, self.colors.muted);
        static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
        let phase = (START.elapsed().as_millis() % 1800) as f32 / 1800.0;
        let width = 32.0;
        let band = Rectangle {
            x: bounds.x - width + (bounds.width + width) * phase,
            width,
            ..bounds
        };
        if let Some(region) = clip.intersection(&band) {
            renderer.with_layer(region, |renderer| draw(renderer, self.colors.text));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_names_integrations_commands_and_distinct_read_files() {
        let item = |kind, title: &str, paths: &[&str]| Activity {
            id: title.into(),
            kind,
            title: title.into(),
            status: ActivityStatus::Completed,
            detail: None,
            read_paths: paths.iter().map(|p| (*p).to_owned()).collect(),
        };
        let mcp = item(ActivityKind::Tool, "mcp__realontext__search", &[]);
        let read = item(ActivityKind::Tool, "Read", &["a", "b", "a", "c", "d"]);
        let command = item(ActivityKind::Command, "cargo check", &[]);
        let reasoning = item(ActivityKind::Reasoning, "Reasoning", &[]);
        let mut public_thought = reasoning.clone();
        public_thought.detail = Some("**检查生成的图表**\n\n第二段摘要".into());
        assert_eq!(current(&public_thought), "检查生成的图表");
        assert_eq!(summary(&[&public_thought]), "检查生成的图表");
        assert_eq!(current(&reasoning), "Thinking…");
        let mut group = vec![&mcp, &mcp, &reasoning, &read];
        group.extend(std::iter::repeat_n(&command, 23));
        assert_eq!(
            summary(&group),
            "Used realontext integration, ran 23 commands, and read 4 files"
        );
        let historical = item(
            ActivityKind::Command,
            r#"pwsh.exe -Command "Get-Content Cargo.toml""#,
            &[],
        );
        assert_eq!(summary(&[&historical]), "Read 1 file");
    }

    #[test]
    fn multiline_commands_collapse_to_one_line_in_live_preview() {
        let multiline = Activity {
            id: "ps-1".into(),
            kind: ActivityKind::Command,
            title: "pwsh.exe -Command \"$root=(Get-Location).Path\r\n. ./scripts/_common.ps1\nImport-VisualStudioEnvironment\"".into(),
            status: ActivityStatus::Running,
            detail: None,
            read_paths: Vec::new(),
        };
        let label = current(&multiline);
        assert!(label.starts_with("Running $root=(Get-Location).Path"));
        assert!(!label.contains('\n') && !label.contains('\r'));
    }

    #[test]
    fn ice_mcp_tools_use_semantic_summaries_instead_of_generic_integration_labels() {
        let caps = Activity {
            id: "1".into(),
            kind: ActivityKind::Tool,
            title: "mcp__ice-code-direct__orchestrator_capabilities".into(),
            status: ActivityStatus::Completed,
            detail: None,
            read_paths: Vec::new(),
        };
        let read = Activity {
            id: "2".into(),
            kind: ActivityKind::Tool,
            title: "mcp__ice-code__ice_thread_read".into(),
            status: ActivityStatus::Completed,
            detail: Some(r#"{"thread":{"title":"测试 Pi DeepSeek V4.1 Flash 委派"}}"#.into()),
            read_paths: Vec::new(),
        };
        assert_eq!(
            summary(&[&caps]),
            "Checked orchestration capabilities 1 time"
        );
        assert_eq!(
            summary(&[&read]),
            "Read thread “测试 Pi DeepSeek V4.1 Flash 委派”"
        );
    }
}
