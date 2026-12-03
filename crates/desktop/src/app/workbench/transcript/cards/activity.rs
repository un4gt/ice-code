use super::*;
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
    if let Some((integration, tool)) = item.integration() {
        return format!("Using {integration} · {tool}");
    }
    if item.is_read() {
        return "Reading files…".into();
    }
    match item.kind {
        ActivityKind::Reasoning => thought_preview(item).unwrap_or_else(|| "Thinking…".into()),
        ActivityKind::Command => format!(
            "Running {}",
            super::super::super::sidebar::short(display_command(&item.title), 64)
        ),
        ActivityKind::Edit => "Editing files…".into(),
        ActivityKind::Search => "Searching…".into(),
        ActivityKind::Plan => "Planning…".into(),
        ActivityKind::Tool => format!("Using {}", item.title),
        ActivityKind::Agent => item.title.clone(),
    }
}

// Condense the provider's PowerShell launcher in the live status only.
fn display_command(title: &str) -> &str {
    let Some((launcher, body)) = title.split_once(" -Command ") else {
        return title;
    };
    let launcher = launcher.to_ascii_lowercase();
    let executable = launcher.trim_start_matches('"');
    let executable = executable.split_once('"').map_or_else(
        || executable.split_whitespace().next().unwrap_or_default(),
        |(path, _)| path,
    );
    if !matches!(
        executable.rsplit(['/', '\\']).next(),
        Some("pwsh" | "pwsh.exe" | "powershell" | "powershell.exe")
    ) {
        return title;
    }
    let body = body.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = body.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) {
            return inner;
        }
    }
    body
}

pub(super) fn summary(items: &[&Activity]) -> String {
    let mut integrations = std::collections::BTreeSet::new();
    let mut read_paths = std::collections::BTreeSet::new();
    let (mut reads, mut commands, mut edits, mut searches, mut tools, mut agents, mut plans) =
        (0, 0, 0, 0, 0, 0, 0);
    for item in items {
        if let Some((server, _)) = item.integration() {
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
                ActivityKind::Reasoning => {}
            }
        }
    }
    let mut parts = integrations
        .into_iter()
        .map(|name| format!("used {name} integration"))
        .collect::<Vec<_>>();
    for (count, verb, noun, plural) in [
        (commands, "ran", "command", "commands"),
        (reads + read_paths.len(), "read", "file", "files"),
        (edits, "made", "edit", "edits"),
        (searches, "ran", "search", "searches"),
        (tools, "made", "tool call", "tool calls"),
        (agents, "ran", "agent action", "agent actions"),
        (plans, "updated", "plan", "plans"),
    ] {
        if count > 0 {
            parts.push(format!(
                "{verb} {count} {}",
                if count == 1 { noun } else { plural }
            ));
        }
    }
    let Some(last) = parts.pop() else {
        return items
            .iter()
            .rev()
            .find_map(|item| thought_preview(item))
            .unwrap_or_else(|| "Reasoning".into());
    };
    let mut title = match parts.len() {
        0 => last,
        1 => format!("{} and {last}", parts[0]),
        _ => format!("{}, and {last}", parts.join(", ")),
    };
    title[..1].make_ascii_uppercase();
    title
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
    let icon = match item.kind {
        ActivityKind::Reasoning => lucide::BRAIN,
        ActivityKind::Plan => lucide::LIST_CHECKS,
        ActivityKind::Command => lucide::TERMINAL,
        ActivityKind::Edit => lucide::FILE_DIFF,
        ActivityKind::Tool => lucide::WRENCH,
        ActivityKind::Search => lucide::SEARCH,
        ActivityKind::Agent => lucide::BOT,
    };
    let color = match item.status {
        ActivityStatus::Failed => cs.danger,
        ActivityStatus::Interrupted => cs.muted.scale_alpha(0.6),
        _ => cs.muted,
    };
    let title = thought_preview(item)
        .unwrap_or_else(|| super::super::super::sidebar::short(&item.title.replace('\n', " "), 85));
    let mut header = row![
        icon.sized(size).color(color),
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
    let Some(detail) = item.detail.as_deref() else {
        return container(header).padding([gap * 0.5, gap]).into();
    };
    let key = Disclosure::Activity(run, item.id.clone());
    let open = expanded.contains(&key);
    let arrow = if open {
        lucide::CHEVRON_DOWN
    } else {
        lucide::CHEVRON_RIGHT
    };
    header = header.push(arrow.sized(size).color(color));
    let toggle = change_row(header, Message::Toggle(key), gap);
    if !open {
        return toggle;
    }
    let body = match item.kind {
        ActivityKind::Command | ActivityKind::Tool | ActivityKind::Edit => {
            let title = if item.kind == ActivityKind::Command {
                "Output"
            } else {
                "Details"
            };
            let output = cards
                .selection
                .plain(detail, size, shadcn_iced::font::mono(), None);
            let scroll = crate::app::scrolling::vertical(output, |scroll| scroll.width(Fill));
            style::surface(
                column![
                    row![
                        text(title).size(size).color(cs.muted),
                        Space::new().width(Fill),
                        copy(detail, "Copy output")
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
            detail,
            size,
            cards.preferences.typography.chat_font.font(),
            Some(cs.muted),
        ),
    };
    column![
        toggle,
        container(body).padding(iced::Padding::ZERO.left(size + 2.0 * gap).bottom(gap))
    ]
    .into()
}

pub(super) fn animated(label: String, size: f32, colors: Colors) -> Element<'static, Message> {
    Element::new(LiveLabel {
        text: text(label).size(size).into(),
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
}
