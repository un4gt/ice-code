use super::{Action, Composer, Context, Message, Service, model_picker};
use crate::{
    i18n,
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel},
};
use ice::provider::inventory::{Inventory, Skill};
use ice_ui::Element;
use iced::widget::{container, row};
use iced::{
    Fill, Task,
    widget::{column, text, text_editor},
};
use shadcn_iced::icon::lucide;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(super) mod popup;

const INVENTORY_CACHE_TTL: Duration = Duration::from_secs(300);
const INVENTORY_CACHE_LIMIT: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CacheKey {
    instance_id: String,
    cwd: PathBuf,
}

struct CachedInventory {
    inventory: Inventory,
    checked_at: String,
    fetched_at: Instant,
}

#[derive(Default)]
pub(super) struct InventoryCache {
    entries: HashMap<CacheKey, CachedInventory>,
    in_flight: HashSet<CacheKey>,
}

impl InventoryCache {
    fn get(&self, key: &CacheKey, checked_at: &str) -> Option<(&Inventory, bool)> {
        let entry = self.entries.get(key)?;
        let fresh =
            entry.fetched_at.elapsed() < INVENTORY_CACHE_TTL && entry.checked_at == checked_at;
        Some((&entry.inventory, fresh))
    }

    fn insert(&mut self, key: CacheKey, inventory: Inventory, checked_at: String) {
        self.in_flight.remove(&key);
        if self.entries.len() >= INVENTORY_CACHE_LIMIT
            && !self.entries.contains_key(&key)
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.fetched_at)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(
            key,
            CachedInventory {
                inventory,
                checked_at,
                fetched_at: Instant::now(),
            },
        );
    }

    fn finish_error(&mut self, key: &CacheKey) {
        self.in_flight.remove(key);
    }

    fn begin_fetch(&mut self, key: &CacheKey) -> bool {
        self.in_flight.insert(key.clone())
    }

    pub(super) fn skills(&self) -> impl Iterator<Item = (&CacheKey, &Skill)> {
        self.entries
            .iter()
            .flat_map(|(key, entry)| entry.inventory.skills.iter().map(move |skill| (key, skill)))
    }
}

impl CacheKey {
    pub(super) fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub(super) fn cwd(&self) -> &Path {
        &self.cwd
    }
}

#[derive(Clone, Debug)]
pub enum Event {
    Step(bool),
    Choose(usize),
    Accept,
    Close,
    Load(Uuid),
    Inventory(CacheKey, String, Result<Inventory, String>),
    Files(Uuid, Result<Vec<String>, String>),
    ResolveSkills(
        super::Target,
        CacheKey,
        String,
        Uuid,
        Result<Inventory, String>,
    ),
}

#[derive(Clone)]
struct Choice {
    value: String,
    label: String,
    description: String,
    skill: Option<Skill>,
    score: usize,
}

#[derive(Clone)]
pub(super) struct Menu {
    token: String,
    request: Uuid,
    inventory_key: Option<CacheKey>,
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

fn inventory(
    service: Service<'_>,
    instance: String,
    cwd: std::path::PathBuf,
) -> Task<std::io::Result<Inventory>> {
    match service {
        Service::Local(session) => {
            let session = session.to_owned_service();
            Task::future(async move { session.composer_inventory(&instance, &cwd).await })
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
                    .and_then(|rows| rows.iter().find(|row| row["cwd"].as_str() == cwd.to_str()))
                    .ok_or_else(|| {
                        std::io::Error::other(
                            "Remote provider omitted workspace commands and skills",
                        )
                    })?;
                Ok(serde_json::from_value(snapshot.clone())?)
            })
        }
    }
}

impl Composer {
    fn provider_instance(&self, ctx: &Context<'_>) -> Option<String> {
        ctx.picker()
            .and_then(|picker| self.current().selection.request(picker))
            .map(|(model, _)| model.instance_id)
            .or_else(|| ctx.thread.map(|thread| thread.model.instance_id.clone()))
            .or_else(|| ctx.catalog?.get("codex").map(|c| c.instance_id.clone()))
    }

    fn provider_checked_at(&self, ctx: &Context<'_>, instance: &str) -> String {
        ctx.catalog
            .and_then(|catalog| catalog.get(instance))
            .map(|entry| entry.checked_at.clone())
            .unwrap_or_default()
    }

    fn fetch_inventory_task(
        &mut self,
        ctx: &Context<'_>,
        key: CacheKey,
        checked_at: String,
    ) -> Option<Task<Message>> {
        if !self.inventory_cache.begin_fetch(&key) {
            return None;
        }
        let task = inventory(ctx.service, key.instance_id.clone(), key.cwd.clone());
        Some(task.map(move |result| {
            Message::Suggest(Event::Inventory(
                key.clone(),
                checked_at.clone(),
                result.map_err(|e| e.to_string()),
            ))
        }))
    }

    pub(super) fn after_text_edit(
        &mut self,
        context: Option<&Context<'_>>,
        resolve_skills: bool,
    ) -> Action {
        let suggestions = self.suggest(context);
        if !resolve_skills {
            return suggestions;
        }
        let Some((ctx, target)) = context.zip(self.active.clone()) else {
            return suggestions;
        };
        let Some((instance, cwd)) = self.provider_instance(ctx).zip(ctx.directory) else {
            return suggestions;
        };
        let key = CacheKey {
            instance_id: instance.clone(),
            cwd: cwd.to_owned(),
        };
        let checked_at = self.provider_checked_at(ctx, &instance);
        if let Some((cached, true)) = self.inventory_cache.get(&key, &checked_at) {
            let skills = cached.skills.clone();
            if let Some(draft) = self.edit() {
                draft.text.resolve(&skills);
                if draft.text.at_mark_end() {
                    self.suggestions = None;
                }
            }
            return suggestions;
        }
        let Some(draft) = self.edit() else {
            return suggestions;
        };
        let request = Uuid::new_v4();
        draft.skill_request = Some(request);
        let task = inventory(ctx.service, instance, cwd.to_owned()).map(move |result| {
            Message::Suggest(Event::ResolveSkills(
                target.clone(),
                key.clone(),
                checked_at.clone(),
                request,
                result.map_err(|e| e.to_string()),
            ))
        });
        if let Action::Task(menu) = suggestions {
            Action::Task(Task::batch([menu, task]))
        } else {
            Action::Task(task)
        }
    }

    pub(super) fn suggest(&mut self, context: Option<&Context<'_>>) -> Action {
        let text = &self.current().text;
        let Some(token) = token(text).filter(|_| !text.is_recalled() && !text.at_mark_end()) else {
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
        let selected_instance = context.and_then(|ctx| self.provider_instance(ctx));
        let inventory_key = (!file)
            .then(|| {
                selected_instance
                    .as_ref()
                    .zip(context.and_then(|ctx| ctx.directory))
                    .map(|(instance_id, cwd)| CacheKey {
                        instance_id: instance_id.clone(),
                        cwd: Path::to_path_buf(cwd),
                    })
            })
            .flatten();
        let mut menu = Menu {
            token,
            request,
            inventory_key: inventory_key.clone(),
            choices: Vec::new(),
            selected: 0,
            notice: None,
            at_start,
            compact: false,
            fresh_session: false,
        };
        let content = &self.current().text;
        menu.compact = context.and_then(|ctx| ctx.thread).is_some_and(|t| {
            t.native_id.is_some()
                && selected_instance.as_deref() == Some(t.model.instance_id.as_str())
                && !t.runs.last().is_some_and(|r| r.status.is_active())
        }) && self.current().files.is_empty()
            && content.text().trim() == menu.token;
        let ct = i18n::composer();
        if file {
            menu.notice = Some(ct.searching_files.into());
            self.suggestions = Some(menu);
            return Action::Task(Task::perform(
                async { tokio::time::sleep(Duration::from_millis(120)).await },
                move |()| Message::Suggest(Event::Load(request)),
            ));
        }

        menu.add_builtins(context);

        let Some(ctx) = context else {
            menu.notice = Some(ct.loading_commands_and_skills.into());
            self.suggestions = Some(menu);
            return Action::None;
        };
        let Some(key) = inventory_key else {
            menu.notice = Some(if ctx.directory.is_none() {
                ct.workspace_unavailable.into()
            } else {
                ct.provider_unavailable.into()
            });
            self.suggestions = Some(menu);
            return Action::None;
        };

        let checked_at = self.provider_checked_at(ctx, &key.instance_id);
        let slash_skills = ctx.slash_skills;
        if let Some((cached, fresh)) = self.inventory_cache.get(&key, &checked_at) {
            menu.extend(cached.clone(), slash_skills);
            self.suggestions = Some(menu);
            if fresh {
                return Action::None;
            }
            return self
                .fetch_inventory_task(ctx, key, checked_at)
                .map_or(Action::None, Action::Task);
        }

        menu.notice = Some(ct.loading_commands_and_skills.into());
        self.suggestions = Some(menu);
        self.fetch_inventory_task(ctx, key, checked_at)
            .map_or(Action::None, Action::Task)
    }

    pub(super) fn update_suggestions(
        &mut self,
        event: Event,
        context: Option<Context<'_>>,
    ) -> Action {
        if let Event::ResolveSkills(target, key, checked_at, request, result) = event {
            if let Ok(inventory) = result {
                self.inventory_cache
                    .insert(key.clone(), inventory.clone(), checked_at);
                if self.active.as_ref() == Some(&target)
                    && context
                        .as_ref()
                        .and_then(|ctx| self.provider_instance(ctx))
                        .as_deref()
                        == Some(key.instance_id.as_str())
                    && let Some(draft) = self.drafts.get_mut(&target)
                    && draft.skill_request == Some(request)
                {
                    draft.text.resolve(&inventory.skills);
                    if draft.text.at_mark_end() {
                        self.suggestions = None;
                    }
                }
            }
            return Action::None;
        }
        if let Event::Inventory(key, checked_at, result) = event {
            match result {
                Ok(inventory) => {
                    self.inventory_cache
                        .insert(key.clone(), inventory.clone(), checked_at);
                    if let Some(menu) = &mut self.suggestions
                        && menu.inventory_key.as_ref() == Some(&key)
                    {
                        let previous_value =
                            menu.choices.get(menu.selected).map(|c| c.value.clone());
                        menu.choices.clear();
                        menu.add_builtins(context.as_ref());
                        menu.extend(inventory, context.is_some_and(|ctx| ctx.slash_skills));
                        menu.notice = None;
                        menu.selected = previous_value
                            .and_then(|val| menu.choices.iter().position(|c| c.value == val))
                            .unwrap_or(0);
                    }
                }
                Err(error) => {
                    self.inventory_cache.finish_error(&key);
                    if let Some(menu) = &mut self.suggestions
                        && menu.inventory_key.as_ref() == Some(&key)
                        && menu.notice.is_some()
                    {
                        menu.notice = Some(error);
                    }
                }
            }
            return Action::None;
        }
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
                    self.widget_id("composer-suggestions"),
                    iced::widget::scrollable::RelativeOffset { x: 0.0, y },
                ));
            }
            Event::Load(request) if menu.request == request && menu.token.starts_with('@') => {
                let ct = i18n::composer();
                let Some((ctx, target)) = context.zip(self.active.as_ref()) else {
                    menu.notice = Some(ct.workspace_unavailable.into());
                    return Action::None;
                };
                let query = menu.token[1..].to_owned();
                let task = match ctx.service {
                    Service::Local(_) => {
                        let Some(root) = ctx.directory.map(ToOwned::to_owned) else {
                            menu.notice = Some(ct.workspace_unavailable.into());
                            return Action::None;
                        };
                        Task::future(ice_desktop_platform::blocking(move || {
                            ice::workspace::reference_files(&root, &query)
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
                            skill: None,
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
                let Some(item) = menu.choices.get(index) else {
                    return Action::None;
                };
                let choice = item.value.clone();
                let skill = item.skill.clone();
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
                draft.text.checkpoint();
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
                    draft.text.insert_file(cursor.position, choice);
                    return Action::Task(self.focus());
                }
                if !immediate {
                    if let Some(skill) = skill {
                        draft.text.insert_skill(cursor.position, skill);
                        return Action::Task(self.focus());
                    }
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

fn skill_source(skill: &Skill) -> (&'static str, shadcn_iced::Icon) {
    let ct = i18n::composer();
    let path = skill.path.replace('\\', "/");
    if path.contains("/.codex/plugins/") || path.contains("/.agents/plugins/") {
        return (ct.skill_source_app, lucide::BLOCKS);
    }
    match skill
        .scope
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "repo" | "repository" => (ct.skill_source_repo, lucide::FOLDER),
        "workspace" | "project" | "local" => (ct.skill_source_project, lucide::FOLDER),
        "user" | "personal" => (ct.skill_source_personal, lucide::USER_ROUND),
        "system" => (ct.skill_source_system, lucide::SETTINGS),
        _ => (ct.skill_source_provider, lucide::PACKAGE),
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

    fn add_builtins(&mut self, context: Option<&Context<'_>>) {
        let ct = i18n::composer();
        if self.token.starts_with('/') {
            self.add("/model", ct.cmd_model_desc);
            if self.at_start {
                if context.is_some_and(|ctx| ctx.side_chat) {
                    self.add("/side", ct.cmd_side_desc);
                    self.add("/btw", ct.cmd_btw_desc);
                }
                if context.and_then(|ctx| ctx.thread).is_some_and(|t| {
                    t.runs
                        .last()
                        .is_some_and(|r| r.approvals.is_empty() && r.questions.is_empty())
                }) {
                    self.fresh_session = true;
                    self.add("/clear", ct.cmd_clear_desc);
                }
            }
        }
    }

    fn add(&mut self, label: &str, description: &str) {
        self.add_item(label, label, description, None);
    }

    fn add_item(&mut self, value: &str, label: &str, description: &str, skill: Option<&Skill>) {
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
            skill: skill.cloned(),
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

    fn extend(&mut self, mut inventory: Inventory, slash_skills: bool) {
        let ct = i18n::composer();
        inventory
            .skills
            .retain(|s| s.enabled && s.user_invocable != Some(false));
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
                        .unwrap_or(ct.run_provider_command),
                );
            }
        }
        if !slash || slash_skills {
            for skill in inventory.skills {
                let prefix = if slash { "/skill:" } else { "$" };
                let value = format!("{prefix}{}", skill.name);
                let name = skill.display_name.as_deref().unwrap_or(&skill.name);
                let label = if slash {
                    format!("/skill:{name}")
                } else {
                    name.to_owned()
                };
                self.add_item(
                    &value,
                    &label,
                    skill
                        .short_description
                        .as_deref()
                        .or(skill.description.as_deref())
                        .unwrap_or(ct.run_provider_skill),
                    Some(&skill),
                );
            }
        }
    }
    pub(super) fn view(&self, scroll_id: iced::widget::Id, cs: Colors) -> Element<'_, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let mut list = column![].spacing(2);
        if self.choices.is_empty() || self.notice.is_some() {
            list = list.push(
                text(
                    self.notice
                        .as_deref()
                        .unwrap_or(if self.token.starts_with('@') {
                            ct.no_matching_files
                        } else if self.token.starts_with('/') {
                            ct.no_matching_command
                        } else {
                            ct.no_skills_found
                        }),
                )
                .size(style::text_xs()),
            );
        }
        let item_size = style::text_sm();
        let item_height = (item_size * 1.45).round();
        for (index, choice) in self.choices.iter().enumerate() {
            let content = iced::widget::responsive(move |size| {
                let name = ice_ui::ellipsized::sized_label(
                    &choice.label,
                    Some(cs.text),
                    iced::Shrink,
                    item_size,
                );
                if choice.description.is_empty() {
                    return name;
                }
                row![
                    container(name).max_width(size.width * 0.45),
                    ice_ui::ellipsized::sized_label(
                        &choice.description,
                        Some(cs.muted),
                        Fill,
                        item_size
                    ),
                ]
                .align_y(iced::Center)
                .spacing(8)
                .into()
            });
            let mut label = row![container(content).width(Fill).height(item_height)]
                .width(Fill)
                .spacing(8)
                .align_y(iced::Center);
            if let Some(skill) = &choice.skill {
                let (source, icon) = skill_source(skill);
                let source = if self.token.starts_with('/') {
                    source.into()
                } else {
                    locale.skill_badge(source)
                };
                label = label.push(
                    container(
                        row![
                            icon.sized(12).color(cs.muted),
                            text(source).size(style::text_2xs()).color(cs.muted)
                        ]
                        .spacing(3)
                        .align_y(iced::Center),
                    )
                    .padding([1, 5])
                    .style(move |_| container::Style {
                        background: Some(cs.surface_subtle.into()),
                        border: iced::Border::default()
                            .rounded(Radius::XS)
                            .width(1.0)
                            .color(cs.border_subtle),
                        ..Default::default()
                    }),
                );
            }
            let description = choice
                .skill
                .as_ref()
                .and_then(|s| s.description.as_deref())
                .unwrap_or(&choice.description);
            let button = style::control_with(
                label,
                if index == self.selected {
                    ButtonStyle::Selected
                } else {
                    ButtonStyle::Quiet
                },
            )
            .size(shadcn_iced::button::Size::Sm)
            .width(Fill)
            .on_press(Message::Suggest(Event::Choose(index)));
            let item: Element<'_, Message> = if description.is_empty() {
                button.into()
            } else {
                super::skill_text::hint(button, description)
            };
            list = list.push(item);
        }
        style::elevated_surface_alpha(
            iced::widget::container(crate::scrolling::smooth(
                iced::widget::scrollable(list).id(scroll_id),
            ))
            .max_height(196),
            cs.elevated,
            cs.border,
            Radius::LG,
            ShadowLevel::Floating,
            cs.dark,
            cs.opacity,
        )
        .padding(5)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skill_badges_use_the_provider_scope_and_prioritize_plugin_paths()
    -> Result<(), serde_json::Error> {
        for (path, scope, expected) in [
            (
                r"C:\Users\a\.codex\plugins\cache\app\SKILL.md",
                "user",
                "App",
            ),
            ("/home/a/.agents/plugins/demo/SKILL.md", "system", "App"),
            ("SKILL.md", "user", "Personal"),
            ("SKILL.md", "System", "System"),
            ("SKILL.md", "workspace", "Project"),
            ("SKILL.md", "repository", "Repo"),
            ("SKILL.md", "", "Provider"),
        ] {
            let skill: Skill = serde_json::from_value(
                serde_json::json!({"enabled":true,"name":"demo","path":path,"scope":scope}),
            )?;
            assert_eq!(skill_source(&skill).0, expected);
        }
        Ok(())
    }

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
                let output = composer.current().text.prompt();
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
            inventory_key: None,
            choices: vec![Choice {
                value: "crates/desktop/Cargo.toml".into(),
                label: "Cargo.toml".into(),
                description: String::new(),
                skill: None,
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
        assert_eq!(text, "请看 \u{2003}Cargo.toml ");
        assert_eq!(
            composer.current().text.prompt(),
            "请看 [Cargo.toml](crates/desktop/Cargo.toml) "
        );
        assert!(composer.suggestions.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn cached_inventory_serves_slash_menu_immediately_across_clear_and_retype()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice::{
            orchestration::{ProviderModel, Workspace},
            provider::{ProviderCatalog, ProviderDriver},
        };
        use ice_code_server::local::Session;
        use std::collections::BTreeMap;

        let dir = tempfile::tempdir()?;
        let session = Session::open(dir.path())?;
        let workspace = Workspace::default();
        let mut catalogs = BTreeMap::new();
        catalogs.insert(
            "codex".to_owned(),
            ProviderCatalog {
                instance_id: "codex".into(),
                display_name: "Codex".into(),
                driver: ProviderDriver::Codex,
                enabled: true,
                project_enabled: BTreeMap::new(),
                custom_models: Vec::new(),
                command: None,
                instance_settings: None,
                runtime: Default::default(),
                models: vec![ProviderModel {
                    slug: "gpt-5".into(),
                    name: "GPT-5".into(),
                    is_default: true,
                    reasoning_efforts: Vec::new(),
                    default_reasoning_effort: None,
                    supports_fast: false,
                    fast_service_tier: None,
                }],
                installed: true,
                available: true,
                checked_at: "2026-12-07T00:00:00Z".into(),
                error: None,
            },
        );
        fn make_ctx<'a>(
            session: &'a Session,
            catalogs: &'a BTreeMap<String, ProviderCatalog>,
            workspace: &'a Workspace,
            dir: &'a Path,
        ) -> Context<'a> {
            Context {
                service: Service::Local(session),
                catalog: Some(catalogs),
                thread: None,
                favorites: &[],
                side_chat: false,
                follow_up_behavior: ice_desktop_client::preferences::FollowUpBehavior::Queue,
                slash_skills: true,
                title_model: None,
                directory: Some(dir),
                defaults: model_picker::Defaults::new(workspace, None),
            }
        }

        let mut composer = Composer::default();
        composer.select(Some("project"), None);
        let set_input = |composer: &mut Composer, value: &str| {
            let Some(draft) = composer.edit() else {
                return;
            };
            draft.text = super::super::skill_text::DraftText::default();
            if !value.is_empty() {
                draft
                    .text
                    .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                        Arc::new(value.into()),
                    )));
            }
        };

        // Cold open: starts async fetch and shows loading notice.
        set_input(&mut composer, "/");
        let ctx = make_ctx(&session, &catalogs, &workspace, dir.path());
        assert!(matches!(composer.suggest(Some(&ctx)), Action::Task(_)));
        assert!(
            composer
                .suggestions
                .as_ref()
                .and_then(|m| m.notice.as_ref())
                .is_some()
        );

        // Deliver inventory response -> populates cache & clears loading notice.
        let inv: Inventory = serde_json::from_value(serde_json::json!({
            "slashCommands": [{"name": "goal", "description": "Set a goal"}],
            "skills": [{"name": "review", "displayName": "Code Review", "enabled": true, "path": "skills/review"}]
        }))?;
        let key = CacheKey {
            instance_id: "codex".into(),
            cwd: dir.path().to_path_buf(),
        };
        let _ = composer.update_suggestions(
            Event::Inventory(key.clone(), "2026-12-07T00:00:00Z".into(), Ok(inv)),
            Some(make_ctx(&session, &catalogs, &workspace, dir.path())),
        );
        let menu = composer.suggestions.as_ref().ok_or("missing menu")?;
        assert!(menu.notice.is_none());
        assert!(menu.choices.iter().any(|c| c.value == "/goal"));
        assert!(menu.choices.iter().any(|c| c.value == "/skill:review"));

        // Clear input -> closes menu.
        set_input(&mut composer, "");
        assert!(matches!(
            composer.suggest(Some(&make_ctx(&session, &catalogs, &workspace, dir.path()))),
            Action::None
        ));
        assert!(composer.suggestions.is_none());

        // Re-type `/` -> served instantaneously from cache with NO loading notice & NO task!
        set_input(&mut composer, "/");
        assert!(matches!(
            composer.suggest(Some(&make_ctx(&session, &catalogs, &workspace, dir.path()))),
            Action::None
        ));
        let reopened = composer
            .suggestions
            .as_ref()
            .ok_or("missing reopened menu")?;
        assert!(reopened.notice.is_none());
        assert!(reopened.choices.iter().any(|c| c.value == "/goal"));
        assert!(reopened.choices.iter().any(|c| c.value == "/skill:review"));

        // Continue typing `/go` -> client-side filtered instantaneously with NO loading notice!
        set_input(&mut composer, "/go");
        assert!(matches!(
            composer.suggest(Some(&make_ctx(&session, &catalogs, &workspace, dir.path()))),
            Action::None
        ));
        let filtered = composer
            .suggestions
            .as_ref()
            .ok_or("missing filtered menu")?;
        assert!(filtered.notice.is_none());
        assert_eq!(
            filtered
                .choices
                .iter()
                .map(|c| c.value.as_str())
                .collect::<Vec<_>>(),
            vec!["/goal"]
        );

        // When provider checked_at advances, stale cache still renders immediately without loading
        // flash while triggering a background refresh.
        if let Some(entry) = catalogs.get_mut("codex") {
            entry.checked_at = "2026-12-07T00:05:00Z".into();
        }
        set_input(&mut composer, "/");
        assert!(matches!(
            composer.suggest(Some(&make_ctx(&session, &catalogs, &workspace, dir.path()))),
            Action::Task(_)
        ));
        let stale = composer.suggestions.as_ref().ok_or("missing stale menu")?;
        assert!(stale.notice.is_none());
        assert!(stale.choices.iter().any(|c| c.value == "/goal"));
        Ok(())
    }
}
