use super::{Action, Composer, Message, i18n, popup, preedit, style};
use ice::prompt_context::{Citation, Reference};
use ice_desktop_client::typography::Typography;
use ice_ui::{
    Element,
    style::{ButtonStyle, Colors, Radius, ShadowLevel},
};
use iced::{
    Border, Center, Color, Fill, Pixels, Rectangle, Task,
    keyboard::{Key, key::Named},
    widget::{Space, column, row, text_editor},
};
use shadcn_iced::{
    button::Size,
    primitive::{composition, composition::is_composing},
    textarea,
};
use std::cell::Cell;

const FIELD: &str = "citation-comment";

#[derive(Debug, Clone)]
pub enum Event {
    Open(usize),
    Edit(text_editor::Action),
    Save,
    Cancel,
    Dismiss,
}

pub(super) struct Editor {
    index: usize,
    // The source can scroll away while the comment remains open. Only an
    // explicit Cancel during initial insertion should remove the reference.
    source: Option<Cell<Option<Rectangle>>>,
    content: text_editor::Content,
}

impl Composer {
    pub fn citation_source(&self) -> Option<ice_desktop_client::CitationSource<'_>> {
        let editor = self.citation.as_ref()?;
        let bounds = editor.source.as_ref()?;
        let Reference::Reply(citation) = self.current().references.get(editor.index)? else {
            return None;
        };
        bounds.set(None);
        Some(ice_desktop_client::CitationSource { citation, bounds })
    }

    pub fn cite(&mut self, citation: Citation) -> Task<Message> {
        self.commit_citation();
        let Some(draft) = self.edit().filter(|draft| !draft.sending) else {
            return Task::none();
        };
        let index = draft.references.len();
        draft.references.push(Reference::Reply(citation));
        self.stash_open = false;
        let previous = self.suggestions.take();
        self.sync_suggestions_motion(previous);
        self.open_citation(index, true)
    }

    fn open_citation(&mut self, index: usize, inserted: bool) -> Task<Message> {
        let Some(Reference::Reply(citation)) = self.current().references.get(index) else {
            return Task::none();
        };
        let mut content = text_editor::Content::with_text(&citation.comment);
        content.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        self.citation = Some(Editor {
            index,
            source: inserted.then(Cell::default),
            content,
        });
        iced::widget::operation::focus(self.widget_id(FIELD))
    }

    pub(super) fn commit_citation(&mut self) {
        if let Some(editor) = self.citation.take()
            && let Some(Reference::Reply(citation)) = self
                .edit()
                .and_then(|draft| draft.references.get_mut(editor.index))
        {
            citation.comment = editor.content.text().trim().to_owned();
        }
    }

    pub(super) fn update_citation(&mut self, event: Event) -> Action {
        match event {
            Event::Open(index) if !self.current().sending => {
                self.commit_citation();
                return Action::Task(self.open_citation(index, false));
            }
            Event::Edit(action) => {
                if let Some(editor) = &mut self.citation {
                    editor.content.perform(action);
                }
            }
            Event::Cancel => {
                if let Some(editor) = self.citation.take()
                    && editor.source.is_some()
                    && let Some(draft) = self.edit()
                    && matches!(
                        draft.references.get(editor.index),
                        Some(Reference::Reply(_))
                    )
                {
                    draft.references.remove(editor.index);
                }
                return Action::Task(self.focus());
            }
            Event::Save | Event::Dismiss => {
                self.commit_citation();
                if matches!(event, Event::Save) {
                    return Action::Task(self.focus());
                }
            }
            Event::Open(_) => {}
        }
        Action::None
    }
}

impl Editor {
    pub(super) fn popup(
        &self,
        composer: &Composer,
        typography: Typography,
        cs: Colors,
    ) -> Element<'_, Message> {
        let font = typography.input_font.font();
        let size = typography.input_size();
        let line = (size * 1.5).round();
        let padding = [5, 4].into();
        let field = text_editor(&self.content)
            .id(composer.widget_id(FIELD))
            .placeholder(i18n::composer().optional_comment)
            .font(font)
            .size(size)
            .line_height(Pixels(line))
            .min_height(line * 2.0 + 18.0)
            .max_height(line * 7.0 + 18.0)
            .padding(padding)
            .on_action(|action| Message::Citation(Event::Edit(action)))
            .style(|theme, status| {
                let mut style = textarea::style(theme, status, false);
                style.background = Color::TRANSPARENT.into();
                style.border = Border::default();
                if is_composing() {
                    style.placeholder = Color::TRANSPARENT;
                }
                style
            })
            .key_binding(|key| {
                if matches!(key.status, text_editor::Status::Focused { .. }) && !is_composing() {
                    match key.key {
                        Key::Named(Named::Escape) => {
                            return Some(text_editor::Binding::Custom(Message::Citation(
                                Event::Cancel,
                            )));
                        }
                        Key::Named(Named::Enter) if !key.modifiers.shift() => {
                            return Some(text_editor::Binding::Custom(
                                if key.modifiers.command() {
                                    Message::Send
                                } else {
                                    Message::Citation(Event::Save)
                                },
                            ));
                        }
                        _ => {}
                    }
                }
                text_editor::Binding::from_key_press(key)
            });
        let common = i18n::common();
        let buttons = row![
            Space::new().width(Fill),
            style::control(common.cancel, ButtonStyle::Outline)
                .size(Size::Xs)
                .on_press(Message::Citation(Event::Cancel)),
            style::control(common.save, ButtonStyle::Primary)
                .size(Size::Xs)
                .on_press(Message::Citation(Event::Save)),
        ]
        .align_y(Center)
        .spacing(8);
        let body = column![
            composition(preedit::editor(field.into(), font, padding)),
            buttons
        ]
        .spacing(8);
        let panel = style::elevated_surface_alpha(
            body,
            cs.elevated,
            cs.border,
            Radius::LG,
            ShadowLevel::Subtle,
            cs.dark,
            cs.opacity,
        )
        .padding(10);
        popup::view(
            panel.into(),
            popup::Placement::Citation {
                source: self.source.as_ref(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Defaults, ViewSettings, Workspace};
    use ice_ui::{style::Appearance, test_interface::Interface};
    use iced::{Point, Size, advanced::input_method::Event as Ime, mouse, widget::container};

    #[tokio::test]
    async fn cancel_only_removes_a_fresh_citation_and_outside_press_keeps_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut composer = Composer::default();
        composer.select(Some("project"), Some("thread"));
        let _ = composer.append_text("Unsent draft".into());
        let quote = Citation {
            environment: "env".into(),
            thread: "thread".into(),
            message: uuid::Uuid::new_v4().to_string(),
            text: "引用中文和代码".into(),
            start: 0,
            prefix: String::new(),
            suffix: String::new(),
            comment: String::new(),
        };
        let workspace = Workspace::default();
        let bindings = Default::default();
        let settings = ViewSettings {
            preferences: Default::default(),
            favorite_models: &[],
            keybindings: &bindings,
        };
        let size = Size::new(600., 480.);
        let mut ui = Interface::new(size).await?;
        let mut frame = |composer: &mut Composer, event| {
            let body = composer.view(
                None,
                None,
                settings,
                Defaults::new(&workspace, None),
                size,
                Appearance::Light.colors(),
            );
            let (labels, messages) = ui.prepare(container(body).align_bottom(Fill).into(), event);
            for message in messages {
                let _ = composer.update(message, None);
            }
            labels
        };
        let mut click = |composer: &mut Composer, label: &str| -> Result<(), &'static str> {
            let point = frame(composer, None).at(label).ok_or("comment action")?;
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                frame(composer, Some((iced::Event::Mouse(event), point)));
            }
            Ok(())
        };
        let _ = composer.cite(quote.clone());
        click(&mut composer, i18n::common().save)?;
        assert!(composer.citation.is_none());
        assert_eq!(composer.current().references.len(), 1);
        let _ = composer.cite(quote.clone());
        click(&mut composer, i18n::common().cancel)?;
        assert_eq!(composer.current().references.len(), 1);
        let _ = composer.cite(quote);
        let labels = frame(&mut composer, None);
        let save = labels.at(i18n::common().save).ok_or("Save")?;
        let field = Point::new(save.x - 135., save.y - 58.);
        for event in [
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            iced::Event::InputMethod(Ime::Commit("已确认".into())),
        ] {
            frame(&mut composer, Some((event, field)));
        }
        let outside = labels.composer_editor.ok_or("draft")?.center();
        frame(
            &mut composer,
            Some((
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                outside,
            )),
        );
        assert!(composer.citation.is_none());
        assert_eq!(composer.current().references.len(), 2);
        assert_eq!(composer.current().references[1].comment(), Some("已确认"));
        let _ = composer.update_citation(Event::Open(1));
        let _ = composer.update_citation(Event::Edit(text_editor::Action::SelectAll));
        let _ = composer.update_citation(Event::Edit(text_editor::Action::Edit(
            text_editor::Edit::Delete,
        )));
        let _ = composer.update_citation(Event::Cancel);
        assert_eq!(composer.current().references.len(), 2);
        assert_eq!(composer.current().references[1].comment(), Some("已确认"));
        assert_eq!(composer.text(), "Unsent draft");
        Ok(())
    }
}
