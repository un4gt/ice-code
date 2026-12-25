use ice_ui::{
    input::input,
    scrolling,
    style::{self, ButtonStyle, Colors},
};
use iced::{
    Center, Element, Fill, Shrink,
    widget::{Column, Space, column, container, row},
};
use shadcn_iced::{button::Size, dialog::dialog, icon::lucide};

use super::{Dialog, Event, Operation, Phase, i18n};

impl Dialog {
    pub(in crate::app) fn view(&self, cs: Colors) -> Element<'_, Event> {
        let wt = i18n::workbench();
        let common = i18n::common();
        let choosing = matches!(self.phase, Phase::Choosing);
        let saving = matches!(self.phase, Phase::Saving);
        let (title, hint, confirm) = match &self.operation {
            Operation::Import { .. } => {
                let linked = self
                    .candidate()
                    .is_some_and(|candidate| candidate.thread_id.is_some());
                let action = if linked {
                    common.open
                } else if saving {
                    wt.import_busy
                } else {
                    wt.import_action
                };
                (wt.import_title, wt.import_hint, action)
            }
            Operation::Migrate { waiting, .. } => (
                wt.migrate_title,
                wt.migrate_hint,
                if saving {
                    wt.migrate_busy
                } else if self.preview.as_ref().is_some_and(|p| p.existing.is_some()) {
                    common.open
                } else if *waiting {
                    wt.migration_after_turn
                } else {
                    wt.migrate_action
                },
            ),
        };
        let mut content = column![
            style::ui_text(self.summary.as_str())
                .size(style::text_sm())
                .font(style::ui_font_medium())
        ]
        .spacing(10)
        .width(Fill);
        match self.phase {
            Phase::Scanning => {
                content = content.push(style::ui_text(wt.import_scanning).color(cs.muted))
            }
            Phase::Opening(_) => {
                content = content.push(style::ui_text(wt.session_opening).color(cs.muted))
            }
            Phase::TimedOut => {
                content =
                    content.push(style::ui_text(wt.session_timeout).color(cs.warning_foreground))
            }
            Phase::Saving | Phase::Choosing => {
                let (list, has_choices) = self.choices(cs);
                if has_choices {
                    content = content.push(
                        input(wt.session_search, &self.search)
                            .icon(lucide::SEARCH)
                            .on_input(Event::Search),
                    );
                }
                content = content.push(
                    container(scrolling::vertical(list, |scroll| {
                        scroll.width(Fill).height(Shrink)
                    }))
                    .max_height(310.0)
                    .width(Fill),
                );
            }
        }
        if let Operation::Migrate { probe, .. } = &self.operation
            && self.selected.is_some()
            && self.error.is_none()
        {
            if let Some(preview) = &self.preview {
                let model = &preview.target.model;
                let description = if preview.existing.is_some() {
                    wt.import_linked
                } else {
                    wt.migration_model
                };
                let mut label = format!("{description} · {} / {}", model.instance_id, model.model);
                if preview.existing.is_none() && model != &probe.model {
                    label = format!(
                        "{}\n{} → {}",
                        wt.migration_fallback, probe.model.model, model.model
                    );
                    content = content.push(style::ui_text(label).color(cs.warning_foreground));
                } else {
                    content = content.push(style::ui_text(label).size(style::text_sm()));
                }
            } else {
                content = content.push(style::ui_text(wt.migration_checking).color(cs.muted));
            }
        }
        if let Some(error) = &self.error {
            content = content.push(
                style::ui_text(error.as_str())
                    .size(style::text_sm())
                    .color(cs.warning_foreground),
            );
        }
        dialog(Space::new().width(Fill).height(Fill), true)
            .width(570.0)
            .title(title)
            .description(hint)
            .content(content)
            .footer_buttons(move |fill| {
                let width = if fill { Fill } else { Shrink };
                let close = style::control(common.close, ButtonStyle::Plain)
                    .size(Size::Sm)
                    .width(width)
                    .on_press_maybe((!saving).then_some(Event::Close));
                let mut buttons = vec![close.into()];
                if choosing && matches!(self.operation, Operation::Import { .. }) {
                    buttons.push(
                        style::control(common.refresh, ButtonStyle::Outline)
                            .size(Size::Sm)
                            .width(width)
                            .on_press(Event::Refresh)
                            .into(),
                    );
                }
                if choosing || saving {
                    buttons.push(
                        style::control(confirm, ButtonStyle::Primary)
                            .size(Size::Sm)
                            .width(width)
                            .on_press_maybe(self.can_submit().then_some(Event::Submit))
                            .into(),
                    );
                }
                buttons
            })
            .on_close(Event::Close)
            .into()
    }

    fn choices(&self, cs: Colors) -> (Column<'_, Event>, bool) {
        let wt = i18n::workbench();
        let query = self.search.trim().to_lowercase();
        let mut matched = false;
        let mut items = Column::new().width(Fill).spacing(4);
        let mut add =
            |items: Column<'static, Event>, index, title: String, detail: String, path: String| {
                if !query.is_empty()
                    && ![&title, &detail, &path]
                        .iter()
                        .any(|value| value.to_lowercase().contains(&query))
                {
                    return items;
                }
                matched = true;
                let selected = self.selected == Some(index);
                let label = column![
                    style::ui_text(title)
                        .font(style::ui_font_medium())
                        .size(style::text_sm())
                        .color(cs.text),
                    (!detail.is_empty()).then(|| style::ui_text(detail)
                        .size(style::text_xs())
                        .color(cs.muted)),
                    style::ui_text(path).size(style::text_xs()).color(cs.muted),
                ]
                .spacing(3)
                .width(Fill);
                let item = row![
                    label,
                    selected.then(|| lucide::CHECK.sized(16).color(cs.text))
                ]
                .spacing(6)
                .align_y(Center);
                let button = style::control_with(
                    item,
                    if selected {
                        ButtonStyle::Selected
                    } else {
                        ButtonStyle::Plain
                    },
                )
                .width(Fill)
                .height(Shrink)
                .padding([6, 8])
                .on_press_maybe(
                    matches!(self.phase, Phase::Choosing).then_some(Event::Select(index)),
                );
                items.push(button)
            };
        let (has_choices, empty) = match &self.operation {
            Operation::Import {
                scan: Some(scan), ..
            } => {
                for warning in &scan.warnings {
                    items = items.push(
                        style::ui_text(warning.clone())
                            .size(style::text_xs())
                            .color(cs.warning_foreground),
                    );
                }
                for (index, candidate) in scan.candidates.iter().enumerate() {
                    let mut detail =
                        format!("{} · {}", candidate.instance_id, candidate.updated_at);
                    if candidate.thread_id.is_some() {
                        detail.push_str(" · ");
                        detail.push_str(wt.import_linked);
                    }
                    items = add(
                        items,
                        index,
                        candidate.title.clone(),
                        detail,
                        candidate.cwd.display().to_string(),
                    );
                }
                (!scan.candidates.is_empty(), wt.import_empty)
            }
            Operation::Import { scan: None, .. } => return (items, false),
            Operation::Migrate { destinations, .. } => {
                for (index, project) in destinations.iter().enumerate() {
                    items = add(
                        items,
                        index,
                        project.label.clone(),
                        String::new(),
                        project.root.display().to_string(),
                    );
                }
                (!destinations.is_empty(), wt.migrate_empty)
            }
        };
        if !matched {
            items = items.push(
                style::ui_text(if has_choices {
                    wt.session_no_match
                } else {
                    empty
                })
                .size(style::text_sm())
                .color(cs.muted),
            );
        }
        (items, has_choices)
    }
}
