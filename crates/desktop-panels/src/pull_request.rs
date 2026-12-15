use ice_desktop_client::preferences::DiffLayout;
use std::collections::BTreeMap;

use ice_ui::Element;
use ice_workspace::{
    files::WorkspaceFiles,
    pull_request::{
        Candidate, Check, Checkout, Comment, CommitStatus, Error, File, Lookup, Page, PageEnd,
        Summary, Unavailable,
    },
};
use iced::{
    Center, Fill, Task, task,
    widget::{Space, column, container, row, scrollable},
};
use shadcn_iced::button::Size;

use crate::{
    i18n,
    style::{self, ButtonStyle, Colors},
};

use super::patch;

#[derive(Clone, Debug)]
pub enum Message {
    Refresh,
    MoreCandidates,
    Candidate(u64),
    ChooseCandidate,
    Section(Section),
    More(Section),
    MoreStatuses,
    File(usize),
    BackToFiles,
    OpenOnGitHub,
    Received {
        generation: u64,
        request: u64,
        result: Box<Received>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Summary,
    Discussion,
    Files,
    Checks,
}

impl Section {
    fn label(self) -> &'static str {
        let pt = i18n::panels();
        match self {
            Self::Summary => pt.pr_section_summary,
            Self::Discussion => pt.pr_section_discussion,
            Self::Files => pt.pr_section_files,
            Self::Checks => pt.pr_section_checks,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Received {
    Candidates(Result<Lookup, Error>),
    Summary(Result<Summary, Error>),
    Discussion(Result<Page<Comment>, Error>),
    Files(Result<Page<File>, Error>),
    Checks(Result<Page<Check>, Error>),
    Statuses(Result<Page<CommitStatus>, Error>),
    Patch(Result<Option<String>, Error>),
}

impl Received {
    fn error(&self) -> Option<&Error> {
        match self {
            Self::Candidates(result) => result.as_ref().err(),
            Self::Summary(result) => result.as_ref().err(),
            Self::Discussion(result) => result.as_ref().err(),
            Self::Files(result) => result.as_ref().err(),
            Self::Checks(result) => result.as_ref().err(),
            Self::Statuses(result) => result.as_ref().err(),
            Self::Patch(result) => result.as_ref().err(),
        }
    }
}

struct Pages<T> {
    items: Vec<T>,
    end: PageEnd,
    loading: bool,
    error: Option<Error>,
}

impl<T> Default for Pages<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            end: PageEnd::More(1),
            loading: false,
            error: None,
        }
    }
}

impl<T> Pages<T> {
    fn begin(&mut self) -> Option<u32> {
        let PageEnd::More(page) = self.end else {
            return None;
        };
        if self.loading {
            return None;
        }
        self.loading = true;
        self.error = None;
        Some(page)
    }

    fn receive(&mut self, result: Result<Page<T>, Error>) {
        self.loading = false;
        match result {
            Ok(page) => {
                self.items.extend(page.items);
                self.end = page.end;
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn footer(&self, empty: &'static str, next: Message, colors: Colors) -> Element<'_, Message> {
        let pt = i18n::panels();
        let mut content = column![].spacing(6);
        if self.loading {
            content = content.push(note(i18n::common().loading, colors));
        } else if let Some(error) = &self.error {
            content = content.push(problem(error, colors)).push(button(
                i18n::common().retry,
                next,
                ButtonStyle::Quiet,
            ));
        } else {
            content = match self.end {
                PageEnd::More(_) => content.push(button(pt.pr_load_more, next, ButtonStyle::Quiet)),
                PageEnd::Limited => content.push(note(pt.pr_list_incomplete, colors)),
                PageEnd::Complete if self.items.is_empty() => content.push(note(empty, colors)),
                PageEnd::Complete => content,
            };
        }
        content.into()
    }
}

#[derive(Default)]
struct Detail {
    candidate: Option<u64>,
    summary: Option<Result<Summary, Error>>,
    discussion: Pages<Comment>,
    files: Pages<File>,
    checks: Pages<Check>,
    statuses: Pages<CommitStatus>,
    file: Option<usize>,
    patch: Option<Result<Option<String>, Error>>,
    patch_request: Option<u64>,
    browser_error: bool,
}

#[derive(Default)]
pub struct Panel {
    generation: u64,
    project: String,
    checkout: Option<Checkout>,
    unavailable: Option<Unavailable>,
    candidates: Pages<Candidate>,
    section: Section,
    detail: Detail,
    request_id: u64,
    work: BTreeMap<u64, task::Handle>,
}

impl Panel {
    pub fn close(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Self::default()
        };
    }

    pub fn open(
        &mut self,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
    ) -> Task<Message> {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            project: project_id.to_owned(),
            ..Self::default()
        };
        self.load_candidates(session)
    }

    pub fn open_link(
        &mut self,
        session: &dyn ice::client::ProjectService,
        link: &url::Url,
    ) -> Option<Task<Message>> {
        let number = self.checkout.as_ref()?.pull_request_number(link)?;
        if self.candidates.loading
            || !self
                .candidates
                .items
                .iter()
                .any(|item| item.number == number)
        {
            return None;
        }
        Some(self.select_candidate(session, number))
    }

    pub fn update(
        &mut self,
        message: Message,
        session: &dyn ice::client::ProjectService,
        project_id: &str,
    ) -> Task<Message> {
        if self.project != project_id {
            return Task::none();
        }
        match message {
            Message::Refresh => {
                let section = self.section;
                let task = self.open(session, project_id);
                self.section = section;
                task
            }
            Message::MoreCandidates => self.load_candidates(session),
            Message::Candidate(number) => self.select_candidate(session, number),
            Message::ChooseCandidate => {
                self.generation = self.generation.wrapping_add(1);
                self.work.clear();
                self.detail = Detail::default();
                Task::none()
            }
            Message::Section(section) => {
                self.section = section;
                self.load_section(session, section, false)
            }
            Message::More(section) => self.load_section(session, section, true),
            Message::MoreStatuses => self.load_statuses(session),
            Message::File(index) => self.load_patch(session, index),
            Message::BackToFiles => {
                self.cancel_patch();
                self.detail.file = None;
                self.detail.patch = None;
                Task::none()
            }
            Message::OpenOnGitHub => {
                if let Some((checkout, summary)) = self.current() {
                    self.detail.browser_error = open::that_detached(summary.url(checkout)).is_err();
                }
                Task::none()
            }
            Message::Received {
                generation,
                request,
                result,
            } if generation == self.generation && self.work.remove(&request).is_some() => {
                self.receive(session, *result)
            }
            Message::Received { .. } => Task::none(),
        }
    }

    fn receive(
        &mut self,
        session: &dyn ice::client::ProjectService,
        result: Received,
    ) -> Task<Message> {
        if let Some(error @ (Error::CheckoutChanged | Error::PullChanged)) = result.error() {
            self.generation = self.generation.wrapping_add(1);
            self.work.clear();
            self.checkout = None;
            self.detail = Detail::default();
            self.candidates = Pages::default();
            self.candidates.receive(Err(error.clone()));
            self.candidates.end = PageEnd::Complete;
            return Task::none();
        }
        match result {
            Received::Candidates(Ok(Lookup::Unavailable(reason))) => {
                self.candidates.loading = false;
                self.unavailable = Some(reason);
            }
            Received::Candidates(Ok(Lookup::Published(checkout, mut page))) => {
                self.checkout = Some(*checkout);
                page.items.retain(|candidate| {
                    !self
                        .candidates
                        .items
                        .iter()
                        .any(|item| item.number == candidate.number)
                });
                self.candidates.receive(Ok(page));
                if let [candidate] = self.candidates.items.as_slice()
                    && self.candidates.end == PageEnd::Complete
                {
                    return self.select_candidate(session, candidate.number);
                }
            }
            Received::Candidates(Err(error)) => self.candidates.receive(Err(error)),
            Received::Summary(result) => {
                let loaded = result.is_ok();
                self.detail.summary = Some(result);
                if loaded {
                    return self.load_section(session, self.section, false);
                }
            }
            Received::Discussion(result) => self.detail.discussion.receive(result),
            Received::Files(result) => self.detail.files.receive(result),
            Received::Checks(result) => self.detail.checks.receive(result),
            Received::Statuses(result) => self.detail.statuses.receive(result),
            Received::Patch(result) => {
                self.detail.patch_request = None;
                self.detail.patch = Some(result);
            }
        }
        Task::none()
    }

    fn load_candidates(&mut self, session: &dyn ice::client::ProjectService) -> Task<Message> {
        let Some(page) = self.candidates.begin() else {
            return Task::none();
        };
        let checkout = self.checkout.clone();
        self.request(session, move |files| async move {
            Received::Candidates(
                async {
                    files?
                        .pull_request_candidates(checkout.as_ref().map(|checkout| (checkout, page)))
                        .await
                }
                .await,
            )
        })
    }

    fn select_candidate(
        &mut self,
        session: &dyn ice::client::ProjectService,
        number: u64,
    ) -> Task<Message> {
        if self.candidates.loading {
            return Task::none();
        }
        let (Some(checkout), Some(candidate)) = (
            self.checkout.clone(),
            self.candidates
                .items
                .iter()
                .find(|candidate| candidate.number == number)
                .cloned(),
        ) else {
            return Task::none();
        };
        self.generation = self.generation.wrapping_add(1);
        self.work.clear();
        self.detail = Detail {
            candidate: Some(number),
            ..Detail::default()
        };
        self.request(session, move |files| async move {
            Received::Summary(
                async { files?.pull_request_summary(&checkout, &candidate).await }.await,
            )
        })
    }

    fn current(&self) -> Option<(&Checkout, &Summary)> {
        Some((
            self.checkout.as_ref()?,
            self.detail.summary.as_ref()?.as_ref().ok()?,
        ))
    }

    fn load_section(
        &mut self,
        session: &dyn ice::client::ProjectService,
        section: Section,
        more: bool,
    ) -> Task<Message> {
        let Some((checkout, summary)) = self
            .current()
            .map(|(checkout, summary)| (checkout.clone(), summary.clone()))
        else {
            return Task::none();
        };
        let mut statuses = Task::none();
        let end = match section {
            Section::Summary => return Task::none(),
            Section::Discussion => self.detail.discussion.end,
            Section::Files => self.detail.files.end,
            Section::Checks => {
                if !more
                    && self.detail.statuses.end == PageEnd::More(1)
                    && self.detail.statuses.error.is_none()
                {
                    statuses = self.load_statuses(session);
                }
                self.detail.checks.end
            }
        };
        if !more && end != PageEnd::More(1) {
            return statuses;
        }
        let page = match section {
            Section::Summary => None,
            Section::Discussion if more || self.detail.discussion.error.is_none() => {
                self.detail.discussion.begin()
            }
            Section::Files if more || self.detail.files.error.is_none() => {
                self.detail.files.begin()
            }
            Section::Checks if more || self.detail.checks.error.is_none() => {
                self.detail.checks.begin()
            }
            _ => None,
        };
        let Some(page) = page else { return statuses };
        let task = self.request(session, move |files| async move {
            match section {
                Section::Summary => unreachable!("summary is loaded separately"),
                Section::Discussion => Received::Discussion(
                    async {
                        files?
                            .pull_request_comments(&checkout, &summary, page)
                            .await
                    }
                    .await,
                ),
                Section::Files => Received::Files(
                    async { files?.pull_request_files(&checkout, &summary, page).await }.await,
                ),
                Section::Checks => Received::Checks(
                    async { files?.pull_request_checks(&checkout, &summary, page).await }.await,
                ),
            }
        });
        Task::batch([task, statuses])
    }

    fn load_statuses(&mut self, session: &dyn ice::client::ProjectService) -> Task<Message> {
        let Some((checkout, summary)) = self
            .current()
            .map(|(checkout, summary)| (checkout.clone(), summary.clone()))
        else {
            return Task::none();
        };
        let Some(page) = self.detail.statuses.begin() else {
            return Task::none();
        };
        self.request(session, move |files| async move {
            Received::Statuses(
                async {
                    files?
                        .pull_request_statuses(&checkout, &summary, page)
                        .await
                }
                .await,
            )
        })
    }

    fn load_patch(
        &mut self,
        session: &dyn ice::client::ProjectService,
        index: usize,
    ) -> Task<Message> {
        let Some((checkout, summary)) = self
            .current()
            .map(|(checkout, summary)| (checkout.clone(), summary.clone()))
        else {
            return Task::none();
        };
        let Some(file) = self.detail.files.items.get(index).cloned() else {
            return Task::none();
        };
        self.detail.file = Some(index);
        self.detail.patch = None;
        self.cancel_patch();
        if !file.has_patch {
            self.detail.patch = Some(Ok(None));
            return Task::none();
        }
        let task = self.request(session, move |files| async move {
            Received::Patch(
                async { files?.pull_request_patch(&checkout, &summary, &file).await }.await,
            )
        });
        self.detail.patch_request = Some(self.request_id);
        task
    }

    fn cancel_patch(&mut self) {
        if let Some(request) = self.detail.patch_request.take() {
            self.work.remove(&request);
        }
    }

    fn request<F>(
        &mut self,
        session: &dyn ice::client::ProjectService,
        work: impl FnOnce(Result<WorkspaceFiles, Error>) -> F,
    ) -> Task<Message>
    where
        F: Future<Output = Received> + Send + 'static,
    {
        let generation = self.generation;
        self.request_id = self.request_id.wrapping_add(1);
        let request = self.request_id;
        let (task, handle) = Task::perform(
            work(
                session
                    .project_root(&self.project)
                    .map(WorkspaceFiles)
                    .map_err(|_| Error::Checkout("The project directory is unavailable.")),
            ),
            move |result| Message::Received {
                generation,
                request,
                result: Box::new(result),
            },
        )
        .abortable();
        self.work.insert(request, handle.abort_on_drop());
        task
    }

    pub fn view(&self, colors: Colors, layout: DiffLayout) -> Element<'_, Message> {
        let locale = i18n::current();
        let header = row![
            self.checkout
                .as_ref()
                .map(|checkout| note(locale.pr_branch(checkout.branch()), colors)),
            Space::new().width(Fill),
            button(
                locale.common().refresh,
                Message::Refresh,
                ButtonStyle::Quiet
            ),
        ]
        .spacing(6)
        .align_y(Center);
        let body = match self.detail.candidate {
            Some(number) => self.detail_view(number, colors, layout),
            None => scrolled(self.candidates_view(colors)),
        };
        container(column![header, body].spacing(8).height(Fill))
            .padding(12)
            .width(Fill)
            .height(Fill)
            .into()
    }

    fn candidates_view(&self, colors: Colors) -> Element<'_, Message> {
        if let Some(reason) = &self.unavailable {
            return note(reason.to_string(), colors).into();
        }
        let locale = i18n::current();
        let pt = locale.panels();
        let mut content = column![].spacing(8).width(Fill);
        if !self.candidates.items.is_empty() {
            content = content.push(
                style::ui_text(pt.pr_select_heading)
                    .size(style::scaled(14.0))
                    .font(style::ui_font_semibold())
                    .color(colors.text),
            );
        }
        for candidate in &self.candidates.items {
            content = content.push(
                style::control_with(
                    column![
                        style::ui_text(format!("#{} {}", candidate.number, candidate.title))
                            .size(style::scaled(13.0))
                            .color(colors.text),
                        note(locale.pr_into_base(&candidate.base_ref), colors),
                    ]
                    .spacing(3),
                    ButtonStyle::Plain,
                )
                .width(Fill)
                .disabled(self.candidates.loading)
                .on_press_maybe(
                    (!self.candidates.loading).then_some(Message::Candidate(candidate.number)),
                ),
            );
        }
        let next = if self.candidates.end == PageEnd::Complete {
            Message::Refresh
        } else {
            Message::MoreCandidates
        };
        content
            .push(self.candidates.footer(pt.pr_none_matching, next, colors))
            .into()
    }

    fn detail_view(&self, number: u64, colors: Colors, layout: DiffLayout) -> Element<'_, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let choose = (self.candidates.items.len() != 1 || self.candidates.end != PageEnd::Complete)
            .then(|| {
                button(
                    pt.pr_list_button,
                    Message::ChooseCandidate,
                    ButtonStyle::Quiet,
                )
            });
        let Some(result) = self.detail.summary.as_ref() else {
            return column![choose, note(locale.pr_loading(number), colors)]
                .spacing(8)
                .into();
        };
        let summary = match result {
            Ok(summary) => summary,
            Err(error) => {
                return column![
                    choose,
                    problem(error, colors),
                    button(
                        locale.common().retry,
                        Message::Candidate(number),
                        ButtonStyle::Quiet
                    )
                ]
                .spacing(8)
                .into();
            }
        };
        let tabs = row([
            Section::Summary,
            Section::Discussion,
            Section::Files,
            Section::Checks,
        ]
        .into_iter()
        .map(|section| {
            let variant = if self.section == section {
                ButtonStyle::Selected
            } else {
                ButtonStyle::Quiet
            };
            button(section.label(), Message::Section(section), variant)
        }))
        .spacing(2);
        let body = match self.section {
            Section::Summary => scrolled(self.summary_view(summary, colors)),
            Section::Discussion => scrolled(self.discussion_view(colors)),
            Section::Files => self.files_view(summary, colors, layout),
            Section::Checks => scrolled(self.checks_view(summary, colors)),
        };
        column![
            choose,
            style::ui_text(format!("#{number} {}", summary.title))
                .size(style::scaled(16.0))
                .font(style::ui_font_semibold())
                .color(colors.text),
            tabs,
            body,
        ]
        .spacing(9)
        .height(Fill)
        .into()
    }

    fn summary_view<'a>(&'a self, summary: &'a Summary, colors: Colors) -> Element<'a, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let branches = self.checkout.as_ref().map(|checkout| {
            format!(
                "{} → {}",
                checkout.published_branch(),
                checkout.target_branch(&summary.base_ref)
            )
        });
        column![
            style::ui_text(if summary.draft {
                pt.pr_open_draft
            } else {
                pt.pr_open
            })
            .size(style::scaled(13.0))
            .color(colors.success),
            branches.map(|branches| note(branches, colors)),
            note(
                locale.pr_author_updated(
                    summary.author.as_deref().unwrap_or(pt.pr_unknown_author),
                    &summary.updated_at,
                ),
                colors
            ),
            note(locale.pr_head(&summary.head_sha), colors),
            button(
                pt.pr_open_on_github,
                Message::OpenOnGitHub,
                ButtonStyle::Quiet
            ),
            self.detail.browser_error.then(|| {
                style::ui_text(pt.pr_browser_error)
                    .size(style::scaled(13.0))
                    .color(colors.danger)
            }),
            summary
                .body
                .as_deref()
                .filter(|body| !body.is_empty())
                .map(|body| {
                    style::ui_text(body)
                        .size(style::scaled(14.0))
                        .color(colors.text)
                }),
        ]
        .spacing(8)
        .into()
    }

    fn discussion_view(&self, colors: Colors) -> Element<'_, Message> {
        let pt = i18n::panels();
        let mut content = column![].spacing(12);
        for comment in &self.detail.discussion.items {
            content = content.push(
                column![
                    note(
                        format!(
                            "{} · {}",
                            comment.author.as_deref().unwrap_or(pt.pr_unknown_author),
                            comment.created_at
                        ),
                        colors
                    ),
                    style::ui_text(&comment.body)
                        .size(style::scaled(14.0))
                        .color(colors.text),
                ]
                .spacing(4),
            );
        }
        content
            .push(self.detail.discussion.footer(
                pt.pr_no_comments,
                Message::More(Section::Discussion),
                colors,
            ))
            .into()
    }

    fn files_view<'a>(
        &'a self,
        summary: &'a Summary,
        colors: Colors,
        layout: DiffLayout,
    ) -> Element<'a, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        if let Some(index) = self.detail.file
            && let Some(file) = self.detail.files.items.get(index)
        {
            let body: Element<'_, _> = match &self.detail.patch {
                None => note(pt.loading_patch, colors).into(),
                Some(Ok(Some(contents))) => patch::with_layout(contents, layout, colors).into(),
                Some(Ok(None)) => column![
                    note(pt.pr_patch_omitted, colors),
                    button(
                        pt.pr_open_on_github,
                        Message::OpenOnGitHub,
                        ButtonStyle::Quiet
                    ),
                    self.detail.browser_error.then(|| {
                        style::ui_text(pt.pr_browser_error)
                            .size(style::scaled(13.0))
                            .color(colors.danger)
                    }),
                ]
                .spacing(8)
                .into(),
                Some(Err(error)) => column![
                    problem(error, colors),
                    button(
                        locale.common().retry,
                        Message::File(index),
                        ButtonStyle::Quiet
                    )
                ]
                .spacing(8)
                .into(),
            };
            return column![
                button(
                    pt.pr_back_to_files,
                    Message::BackToFiles,
                    ButtonStyle::Quiet
                ),
                style::ui_text(&file.path).size(style::scaled(13.0)),
                body
            ]
            .spacing(7)
            .height(Fill)
            .into();
        }
        let mut content =
            column![note(locale.pr_changed_files(summary.changed_files), colors)].spacing(5);
        for (index, file) in self.detail.files.items.iter().enumerate() {
            let name = match &file.previous_path {
                Some(previous) => format!("{previous} → {}", file.path),
                None => file.path.clone(),
            };
            content = content.push(
                style::control_with(
                    column![
                        style::ui_text(name)
                            .size(style::scaled(13.0))
                            .color(colors.text),
                        note(
                            format!("{}  +{}  −{}", file.status, file.additions, file.deletions),
                            colors
                        ),
                    ]
                    .spacing(3),
                    ButtonStyle::Plain,
                )
                .width(Fill)
                .on_press(Message::File(index)),
            );
        }
        content = content.push(self.detail.files.footer(
            pt.no_changed_files,
            Message::More(Section::Files),
            colors,
        ));
        if self.detail.files.end == PageEnd::Limited {
            content = content.push(button(
                pt.pr_open_on_github,
                Message::OpenOnGitHub,
                ButtonStyle::Quiet,
            ));
        }
        scrolled(content.into())
    }

    fn checks_view<'a>(&'a self, summary: &'a Summary, colors: Colors) -> Element<'a, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let mut content = column![
            note(locale.pr_head(&summary.head_sha), colors),
            style::ui_text(pt.pr_check_runs)
                .size(style::scaled(14.0))
                .font(style::ui_font_semibold())
                .color(colors.text),
        ]
        .spacing(8);
        for check in &self.detail.checks.items {
            content = content.push(check_line(
                &check.name,
                check.conclusion.as_deref().unwrap_or(&check.status),
                colors,
            ));
        }
        content = content
            .push(self.detail.checks.footer(
                pt.pr_no_check_runs,
                Message::More(Section::Checks),
                colors,
            ))
            .push(
                style::ui_text(pt.pr_commit_statuses)
                    .size(style::scaled(14.0))
                    .font(style::ui_font_semibold())
                    .color(colors.text),
            );
        for status in &self.detail.statuses.items {
            content = content.push(
                column![
                    check_line(&status.context, &status.state, colors),
                    status
                        .description
                        .as_deref()
                        .map(|details| note(details, colors)),
                ]
                .spacing(3),
            );
        }
        content
            .push(self.detail.statuses.footer(
                pt.pr_no_commit_statuses,
                Message::MoreStatuses,
                colors,
            ))
            .into()
    }
}

fn scrolled(content: Element<'_, Message>) -> Element<'_, Message> {
    scrollable(content).width(Fill).height(Fill).into()
}

fn button<'a>(label: &'static str, action: Message, variant: ButtonStyle) -> Element<'a, Message> {
    style::control(label, variant)
        .size(Size::Sm)
        .text_size(style::scaled(12.0))
        .padding_x(6.0)
        .on_press(action)
        .into()
}

fn note<'a>(
    label: impl iced::widget::text::IntoFragment<'a>,
    colors: Colors,
) -> iced::widget::Text<'a> {
    style::ui_text(label)
        .size(style::scaled(12.0))
        .color(colors.muted)
}

fn problem(error: &Error, colors: Colors) -> iced::widget::Text<'static> {
    style::ui_text(error.to_string())
        .size(style::scaled(13.0))
        .color(colors.danger)
}

fn check_line<'a>(name: &'a str, state: &str, colors: Colors) -> Element<'a, Message> {
    let tone = match state {
        "success" => colors.success,
        "failure" | "error" | "action_required" | "timed_out" | "startup_failure" => colors.danger,
        "pending" | "queued" | "in_progress" | "waiting" | "requested" => colors.accent,
        _ => colors.muted,
    };
    row![
        style::ui_text(name)
            .size(style::scaled(13.0))
            .color(colors.text)
            .width(Fill),
        style::ui_text(i18n::current().pr_check_state(state))
            .size(style::scaled(12.0))
            .color(tone),
    ]
    .spacing(7)
    .into()
}
