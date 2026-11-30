use super::{Action, Composer, Context, Message, Service, model_picker};
use crate::app::{
    backend,
    style::{self, ButtonStyle, Colors},
};
use iced::{
    Element, Fill, Task,
    widget::{column, text, text_editor},
};
use std::sync::Arc;
use t3coder_core::provider::inventory::Inventory;
use uuid::Uuid;

pub(super) mod popup;

#[derive(Clone, Debug)]
pub(in crate::app) enum Event {
    Step(bool),
    Choose(usize),
    Accept,
    Close,
    Load(Uuid),
    Inventory(Uuid, Result<Inventory, String>),
    Files(Uuid, Result<Vec<String>, String>),
}

struct Choice {
    value: String,
    label: String,
    description: String,
    score: usize,
}

pub(super) struct Menu {
    token: String,
    request: Uuid,
    choices: Vec<Choice>,
    at_start: bool,
    compact: bool,
    fresh_session: bool,
    selected: usize,
    notice: Option<String>,
}

fn token(text: &text_editor::Content) -> Option<String> {
    let cursor = text.cursor();
    if cursor.selection.is_some() {
        return None;
    }
    let line = text.line(cursor.position.line)?;
    let (before, after) = line.text.split_at_checked(cursor.position.column)?;
    let token = before.rsplit(char::is_whitespace).next()?;
    let mut chars = token.chars();
    let prefix = chars.next()?;
    let query = chars.as_str();
    match prefix {
        '@' => {}
        '/' if !query.contains(['/', '\\'])
            && !after
                .split(char::is_whitespace)
                .next()
                .is_some_and(|s| s.contains(['/', '\\'])) => {}
        '$' | '￥' | '¥' | '€' | '£' if !is_amount(query) => {}
        _ => return None,
    }
    Some(token.to_owned())
}

fn is_amount(query: &str) -> bool {
    let number = query
        .trim_end_matches(['.', ',', ';', ':', '!', '?', ')'])
        .trim_end_matches(['k', 'K', 'm', 'M', 'b', 'B', 't', 'T']);
    number.chars().any(|c| c.is_ascii_digit())
        && number
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '_'))
}

impl Composer {
    pub(super) fn suggest(&mut self, context: Option<&Context<'_>>) -> Action {
        let Some(token) = token(&self.current().text) else {
            self.suggestions = None;
            return Action::None;
        };
        let cursor = self.current().text.cursor().position;
        let at_start = cursor.line == 0 && cursor.column == token.len();
        if self
            .suggestions
            .as_ref()
            .is_some_and(|m| m.token == token && m.at_start == at_start)
        {
            return Action::None;
        }
        let request = Uuid::new_v4();
        let file = token.starts_with('@');
        let mut menu = Menu {
            token,
            request,
            choices: Vec::new(),
            selected: 0,
            notice: None,
            at_start: false,
            compact: false,
            fresh_session: false,
        };
        let content = &self.current().text;
        menu.at_start = at_start;
        menu.compact = context.and_then(|ctx| ctx.thread).is_some_and(|t| {
            t.native_id.is_some() && !t.runs.last().is_some_and(|r| r.status.is_active())
        }) && self.current().files.is_empty()
            && content.text().trim() == menu.token;
        if file {
            menu.notice = Some("Searching files…".into());
        } else {
            if menu.token.starts_with('/') {
                menu.add("/model", "Switch response model for this thread");
                if menu.at_start {
                    if context.is_some_and(|ctx| ctx.side_chat) {
                        menu.add("/side", "Ask a side question in a new side chat");
                        menu.add("/btw", "Same as /side");
                    }
                    if context.and_then(|ctx| ctx.thread).is_some_and(|t| {
                        t.runs
                            .last()
                            .is_some_and(|r| r.approvals.is_empty() && r.questions.is_empty())
                    }) {
                        menu.fresh_session = true;
                        menu.add(
                            "/clear",
                            "Start a fresh session; earlier messages stay visible",
                        );
                    }
                }
            }
            menu.notice = Some("Loading provider commands and skills…".into());
        }
        self.suggestions = Some(menu);
        Action::Task(Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(120)).await },
            move |()| Message::Suggest(Event::Load(request)),
        ))
    }

    pub(super) fn update_suggestions(
        &mut self,
        event: Event,
        context: Option<Context<'_>>,
    ) -> Action {
        let Some(menu) = &mut self.suggestions else {
            return Action::None;
        };
        match event {
            Event::Close => self.suggestions = None,
            Event::Step(forward) if !menu.choices.is_empty() => {
                let n = menu.choices.len();
                menu.selected = if forward {
                    (menu.selected + 1) % n
                } else {
                    (menu.selected + n - 1) % n
                };
                let y = self.suggestions.as_ref().map_or(0.0, |m| {
                    m.selected as f32 / n.saturating_sub(1).max(1) as f32
                });
                return Action::Task(iced::widget::operation::snap_to(
                    "composer-suggestions",
                    iced::widget::scrollable::RelativeOffset { x: 0.0, y },
                ));
            }
            Event::Inventory(request, result) if menu.request == request => match result {
                Ok(inventory) => {
                    menu.notice = None;
                    menu.extend(inventory, context.is_some_and(|ctx| ctx.slash_skills));
                }
                Err(error) => menu.notice = Some(error),
            },
            Event::Load(request) if menu.request == request && !menu.token.starts_with('@') => {
                let Some(ctx) = context else {
                    menu.notice = Some("Workspace unavailable".into());
                    return Action::None;
                };
                let Some(cwd) = ctx.directory.map(ToOwned::to_owned) else {
                    menu.notice = Some("Workspace unavailable".into());
                    return Action::None;
                };
                let instance = ctx
                    .picker()
                    .and_then(|picker| self.current().selection.request(picker))
                    .map(|(model, _)| model.instance_id)
                    .or_else(|| ctx.thread.map(|thread| thread.model.instance_id.clone()))
                    .or_else(|| ctx.catalog?.get("codex").map(|c| c.instance_id.clone()));
                let Some(instance) = instance else {
                    if let Some(menu) = &mut self.suggestions {
                        menu.notice = Some("Provider unavailable".into());
                    }
                    return Action::None;
                };
                let task = match ctx.service {
                    Service::Local(session) => {
                        let session = session.clone();
                        Task::future(
                            async move { session.composer_inventory(&instance, &cwd).await },
                        )
                    }
                    Service::Remote(remote) => {
                        let remote = remote.clone();
                        Task::future(async move {
                            let result = remote
                                .request(
                                    "server.refreshProviders",
                                    serde_json::json!({"instanceId":instance,"cwd":cwd}),
                                )
                                .await?;
                            let snapshot = result["providers"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .find(|p| p["instanceId"] == instance)
                                .and_then(|p| p["workspaceSnapshots"].as_array())
                                .and_then(|rows| {
                                    rows.iter().find(|row| row["cwd"].as_str() == cwd.to_str())
                                })
                                .ok_or_else(|| {
                                    std::io::Error::other(
                                        "Remote provider omitted workspace commands and skills",
                                    )
                                })?;
                            Ok(serde_json::from_value(snapshot.clone())?)
                        })
                    }
                };
                return Action::Task(task.map(move |r| {
                    Message::Suggest(Event::Inventory(request, r.map_err(|e| e.to_string())))
                }));
            }
            Event::Load(request) if menu.request == request => {
                let Some((ctx, target)) = context.zip(self.active.as_ref()) else {
                    menu.notice = Some("Workspace unavailable".into());
                    return Action::None;
                };
                let query = menu.token[1..].to_owned();
                let task = match ctx.service {
                    Service::Local(_) => {
                        let Some(root) = ctx.directory.map(ToOwned::to_owned) else {
                            menu.notice = Some("Workspace unavailable".into());
                            return Action::None;
                        };
                        Task::future(backend::blocking(move || {
                            t3coder_core::workspace::reference_files(&root, &query)
                        }))
                    }
                    Service::Remote(remote) => {
                        let remote = remote.clone();
                        let payload = serde_json::json!({"projectId":target.project,"threadId":target.thread,"query":query});
                        Task::future(async move {
                            let v = remote
                                .request("workspace.referenceFiles", payload)
                                .await
                                .map_err(|e| e.to_string())?;
                            serde_json::from_value(v).map_err(|e| e.to_string())
                        })
                    }
                };
                return Action::Task(task.map(move |r| Message::Suggest(Event::Files(request, r))));
            }
            Event::Files(request, result) if menu.request == request => match result {
                Ok(files) => {
                    menu.choices = files
                        .into_iter()
                        .map(|value| Choice {
                            label: value.clone(),
                            value,
                            description: String::new(),
                            score: 0,
                        })
                        .collect();
                    menu.notice = None;
                }
                Err(error) => menu.notice = Some(error),
            },
            Event::Choose(_) | Event::Accept => {
                let index = if let Event::Choose(i) = event {
                    i
                } else {
                    menu.selected
                };
                let Some(choice) = menu.choices.get(index).map(|item| item.value.clone()) else {
                    return Action::None;
                };
                let immediate = choice == "/model"
                    || choice == "/usage-limits"
                    || (choice == "/clear" && menu.fresh_session);
                let original = menu.token.clone();
                self.suggestions = None;
                let Some(draft) = self.edit() else {
                    return Action::None;
                };
                if token(&draft.text).as_ref() != Some(&original) {
                    return Action::None;
                }
                let mut cursor = draft.text.cursor();
                let mut end = cursor.position;
                cursor.position.column -= original.len();
                if !immediate
                    && draft
                        .text
                        .line(end.line)
                        .and_then(|l| l.text.get(end.column..).map(|s| s.starts_with(' ')))
                        .unwrap_or(false)
                {
                    end.column += 1;
                }
                cursor.selection = Some(end);
                draft.text.move_to(cursor);
                if original.starts_with('@') {
                    let label = choice
                        .replace('\\', "\\\\")
                        .replace('[', "\\[")
                        .replace(']', "\\]");
                    let path = choice
                        .split('/')
                        .map(|part| {
                            const PATH_SEGMENT: &percent_encoding::AsciiSet =
                                &percent_encoding::NON_ALPHANUMERIC
                                    .remove(b'.')
                                    .remove(b'-')
                                    .remove(b'_')
                                    .remove(b'~');
                            percent_encoding::utf8_percent_encode(part, PATH_SEGMENT).to_string()
                        })
                        .collect::<Vec<_>>()
                        .join("/");
                    let link = format!("[{label}](<{path}>) ");
                    draft
                        .text
                        .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                            Arc::new(link),
                        )));
                    return Action::Task(self.focus());
                }
                if !immediate {
                    let value = choice
                        .strip_prefix("/skill:")
                        .map(|name| ["$", name].concat())
                        .unwrap_or(choice);
                    draft
                        .text
                        .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                            Arc::new(format!("{value} ")),
                        )));
                    return Action::Task(self.focus());
                }
                draft
                    .text
                    .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
                return match choice.as_str() {
                    "/usage-limits" => {
                        draft.command_notice =
                            context.as_ref().and_then(|ctx| ctx.usage_limits(draft));
                        Action::Task(self.focus())
                    }
                    "/clear" => {
                        draft.fresh_context = true;
                        Action::Task(self.focus())
                    }
                    "/model" => {
                        self.update(Message::ModelPicker(model_picker::Message::Toggle), context)
                    }
                    _ => Action::None,
                };
            }
            _ => {}
        }
        Action::None
    }
}

fn match_rank(value: &str, query: &str, fuzzy: bool) -> Option<usize> {
    let value = value.to_lowercase();
    if value == query {
        return Some(0);
    }
    if value.starts_with(query) {
        return Some(2);
    }
    if value
        .split(['-', '_', '/', ' '])
        .any(|part| part.starts_with(query))
    {
        return Some(4);
    }
    if value.contains(query) {
        return Some(6);
    }
    let mut chars = value.chars();
    (fuzzy && query.chars().all(|needle| chars.any(|c| c == needle))).then_some(100)
}

impl Menu {
    pub(super) fn has_choices(&self) -> bool {
        !self.choices.is_empty()
    }
    fn add(&mut self, label: &str, description: &str) {
        self.add_item(label, label, description);
    }

    fn add_item(&mut self, value: &str, label: &str, description: &str) {
        if self
            .choices
            .iter()
            .any(|item| item.value.eq_ignore_ascii_case(value))
        {
            return;
        }
        let query: String = self
            .token
            .chars()
            .skip(1)
            .collect::<String>()
            .to_lowercase();
        let name = value
            .strip_prefix("/skill:")
            .unwrap_or_else(|| value.trim_start_matches(['/', '$']));
        let skill_query = if value.starts_with("/skill:") {
            query.strip_prefix("skill:").unwrap_or(&query)
        } else {
            &query
        };
        let score = if query.is_empty() {
            0
        } else {
            let matched = [
                match_rank(name, skill_query, true),
                match_rank(label, skill_query, true).map(|s| s + 1),
                match_rank(description, skill_query, false).map(|s| s + 20),
            ]
            .into_iter()
            .flatten()
            .min();
            match matched {
                Some(score) => score,
                None if value.starts_with("/skill:") && "skill".starts_with(&query) => usize::MAX,
                None => return,
            }
        };
        let choice = Choice {
            value: value.into(),
            label: label.into(),
            description: description.into(),
            score,
        };
        let at = if query.is_empty() {
            self.choices.len()
        } else {
            self.choices
                .partition_point(|item| (item.score, &item.value) <= (score, &choice.value))
        };
        self.choices.insert(at, choice);
    }

    fn extend(&mut self, inventory: Inventory, slash_skills: bool) {
        let slash = self.token.starts_with('/');
        if slash && self.at_start {
            for cmd in inventory.slash_commands {
                if (cmd.name == "compact" && !self.compact)
                    || (slash_skills
                        && inventory
                            .skills
                            .iter()
                            .any(|s| s.name.eq_ignore_ascii_case(&cmd.name)))
                {
                    continue;
                }
                self.add(
                    &format!("/{}", cmd.name),
                    cmd.description
                        .as_deref()
                        .or_else(|| cmd.input.as_ref().map(|i| i.hint.as_str()))
                        .unwrap_or("Run provider command"),
                );
            }
        }
        if !slash || slash_skills {
            for skill in inventory.skills {
                let prefix = if slash { "/skill:" } else { "$" };
                let value = format!("{prefix}{}", skill.name);
                let label = if slash {
                    &value
                } else {
                    skill.display_name.as_deref().unwrap_or(&skill.name)
                };
                self.add_item(
                    &value,
                    label,
                    skill
                        .short_description
                        .as_deref()
                        .or(skill.description.as_deref())
                        .unwrap_or("Run provider skill"),
                );
            }
        }
    }
    pub(super) fn view(&self, cs: Colors) -> Element<'_, Message> {
        let mut list = column![].spacing(2);
        if self.choices.is_empty() || self.notice.is_some() {
            list = list.push(
                text(
                    self.notice
                        .as_deref()
                        .unwrap_or(if self.token.starts_with('@') {
                            "No matching files"
                        } else if self.token.starts_with('/') {
                            "No matching command"
                        } else {
                            "No skills found. Try / to browse provider commands."
                        }),
                )
                .size(12),
            );
        }
        for (index, choice) in self.choices.iter().enumerate() {
            let mut label = iced::widget::row![text(&choice.label).size(style::TEXT_SIZE)]
                .spacing(8)
                .width(Fill);
            if !choice.description.is_empty() {
                label = label.push(
                    text(&choice.description)
                        .size(style::TEXT_SIZE)
                        .color(cs.muted)
                        .wrapping(text::Wrapping::None),
                );
            }
            list = list.push(
                style::control_with(
                    label,
                    if index == self.selected {
                        ButtonStyle::Selected
                    } else {
                        ButtonStyle::Quiet
                    },
                )
                .size(shadcn_iced::button::Size::Xs)
                .width(Fill)
                .on_press(Message::Suggest(Event::Choose(index))),
            );
        }
        style::surface(
            iced::widget::container(iced::widget::scrollable(list).id("composer-suggestions"))
                .max_height(196),
            cs.surface,
            6.0,
        )
        .padding(4)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skills_and_commands_follow_the_trigger_and_the_client_setting()
    -> Result<(), Box<dyn std::error::Error>> {
        let inventory: Inventory = serde_json::from_value(serde_json::json!({
            "slashCommands": [{"name":"review"}, {"name":"goal"}, {"name":"compact"}, {"name":"clear"}],
            "skills": [{"name":"review","displayName":"Code Review","enabled":true,"path":"skills/review"}]
        }))?;
        for (input, enabled, expected) in [
            (
                "/",
                true,
                vec!["/model", "/goal", "/clear", "/skill:review"],
            ),
            ("/", false, vec!["/model", "/review", "/goal", "/clear"]),
            ("Discuss /", true, vec!["/model", "/skill:review"]),
            ("Discuss $Code", false, vec!["$review"]),
            ("费用 $20", true, vec![]),
            ("/src/lib.rs", true, vec![]),
        ] {
            let mut composer = Composer::default();
            composer.select(Some("project"), None);
            composer
                .edit()
                .ok_or("missing draft")?
                .text
                .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                    Arc::new(input.into()),
                )));
            let _ = composer.suggest(None);
            let Some(menu) = composer.suggestions.as_mut() else {
                assert!(expected.is_empty(), "{input}");
                continue;
            };
            menu.extend(inventory.clone(), enabled);
            assert_eq!(
                menu.choices
                    .iter()
                    .map(|c| c.value.as_str())
                    .collect::<Vec<_>>(),
                expected,
                "{input}"
            );
            if let Some(index) = menu
                .choices
                .iter()
                .position(|c| c.value.ends_with("review"))
            {
                let _ = composer.update_suggestions(Event::Choose(index), None);
                let output = composer.current().text.text();
                let expected = if enabled || input.contains('$') {
                    "$review "
                } else {
                    "/review "
                };
                assert!(output.ends_with(expected), "{output}");
            }
        }
        Ok(())
    }

    #[test]
    fn accepting_a_file_replaces_only_the_token_after_chinese_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut composer = Composer::default();
        composer.select(Some("project"), None);
        let draft = composer.edit().ok_or("missing draft")?;
        draft
            .text
            .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                Arc::new("请看 @Cargo.toml".into()),
            )));
        assert_eq!(token(&draft.text).as_deref(), Some("@Cargo.toml"));
        composer.suggestions = Some(Menu {
            token: "@Cargo.toml".into(),
            choices: vec![Choice {
                value: "Cargo.toml".into(),
                label: "Cargo.toml".into(),
                description: String::new(),
                score: 0,
            }],
            at_start: false,
            compact: false,
            fresh_session: false,
            selected: 0,
            notice: None,
            request: Uuid::new_v4(),
        });
        let _ = composer.update_suggestions(Event::Accept, None);
        let text = composer.current().text.text();
        assert!(text.starts_with("请看 [Cargo.toml]("), "{text}");
        assert!(!text.contains('@'));
        assert!(composer.suggestions.is_none());
        Ok(())
    }
}
