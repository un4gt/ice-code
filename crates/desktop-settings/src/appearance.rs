use std::{fmt, io};

use ice::{
    environment::{
        Appearance, BUILT_IN_THEMES, DEFAULT_THEME_ID, ThemeFile, ThemePreferences,
        is_built_in_theme, normalize_theme_id,
    },
    orchestration::timestamp,
};
use ice_ui::Element;
use ice_ui::{input::input, select::select};
use iced::{
    Center, Fill, Length, Task, border,
    widget::{Space, button as iced_button, column, container, row},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    button::Size as ButtonSize, dialog::dialog, icon::lucide, primitive::Pressable, switch::switch,
};
use uuid::Uuid;

use super::{Action, Message as SettingsMessage, Settings, group_keyed, setting};
use crate::{
    Context,
    i18n::{self, Locale},
    scrolling,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub enum Change {
    Mode(Appearance),
    Select(String),
    Save(String, Box<ThemeFile>),
    Remove(String),
}

impl Change {
    pub fn apply(self, preferences: &mut ThemePreferences) -> io::Result<()> {
        let now = timestamp();
        match self {
            Self::Mode(appearance) => {
                preferences.default_appearance = Some(appearance);
                preferences.default_appearance_set_at = now;
            }
            Self::Save(id, theme) => {
                validate(&id, &theme)?;
                let mode = preferences.default_appearance.unwrap_or(theme.appearance);
                preferences.published.insert(id.clone(), *theme);
                preferences.default_theme = id;
                preferences.default_theme_set_at = now.clone();
                preferences.default_appearance = Some(mode);
                preferences.default_appearance_set_at = now;
            }
            Self::Select(id) => {
                let normalized = normalize_theme_id(&id).to_owned();
                if !is_built_in_theme(&normalized)
                    && !preferences.published.contains_key(&normalized)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "This theme no longer exists.",
                    ));
                }
                preferences.default_theme = normalized;
                preferences.default_theme_set_at = now.clone();
                preferences.default_appearance =
                    Some(preferences.default_appearance.unwrap_or(Appearance::System));
                preferences.default_appearance_set_at = now;
            }
            Self::Remove(id) => {
                preferences.published.remove(&id);
                if preferences.default_theme == id {
                    preferences.default_theme = DEFAULT_THEME_ID.to_owned();
                    preferences.default_theme_set_at = now;
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ThemeDocument {
    #[serde(default)]
    id: String,
    #[serde(flatten)]
    theme: ThemeFile,
}

#[derive(Clone, Debug)]
pub enum Message {
    Change(Change),
    New,
    Edit(Box<ThemeDocument>),
    Import,
    Imported(Result<Option<Box<ThemeDocument>>, String>),
    Export(Box<ThemeDocument>),
    Close,
    Name(String),
    Appearance(Appearance),
    Color(&'static str, String),
    Advanced(bool),
    Save,
    Saved(String, Result<(), String>),
    ConfirmRemoval(String, String),
}

#[derive(Default)]
pub(super) struct Editor {
    draft: Option<ThemeDocument>,
    removing: Option<(String, String)>,
    mode: Option<Appearance>,
    advanced: bool,
    saving: bool,
}

type RoleEntry = (&'static str, fn(Locale) -> &'static str);

const ROLES: &[RoleEntry] = &[
    ("canvas", |l| l.settings().theme_role_background),
    ("accent", |l| l.settings().theme_role_accent),
    ("sidebar", |l| l.settings().theme_role_sidebar),
    ("surface", |l| l.settings().theme_role_surface),
    ("text", |l| l.settings().theme_role_text),
    ("textMuted", |l| l.settings().theme_role_secondary_text),
    ("border", |l| l.settings().theme_role_border),
    ("sidebarRowSelected", |l| {
        l.settings().theme_role_selected_row
    }),
    ("error", |l| l.settings().theme_role_error),
];

impl Editor {
    pub(super) fn is_open(&self) -> bool {
        self.draft.is_some() || self.removing.is_some()
    }

    pub(super) fn update(&mut self, value: Message) -> Result<Action, String> {
        match value {
            Message::Saved(id, result) => {
                if self.draft.as_ref().is_some_and(|draft| draft.id == id) {
                    self.saving = false;
                    result?;
                    *self = Self::default();
                }
            }
            _ if self.saving => {}
            Message::Change(change) => {
                self.removing = None;
                return Ok(Action::Theme(change));
            }
            Message::New => {
                self.draft = Some(ThemeDocument {
                    id: format!("theme-{}", Uuid::new_v4()),
                    theme: ThemeFile {
                        version: Some(1),
                        name: String::new(),
                        appearance: Appearance::Light,
                        canvas: None,
                        accent: None,
                        colors: Default::default(),
                        variants: Default::default(),
                        css: None,
                    },
                });
            }
            Message::Edit(theme) => {
                self.mode = None;
                self.draft = Some(*theme);
            }
            Message::Close => *self = Self::default(),
            Message::ConfirmRemoval(id, name) => self.removing = Some((id, name)),
            Message::Import => {
                let t = i18n::settings();
                let title = t.theme_add;
                let filter = t.theme_files_filter;
                return Ok(Action::Task(Task::perform(
                    ice_desktop_platform::blocking(move || {
                        let Some(path) = rfd::FileDialog::new()
                            .set_title(title)
                            .add_filter(filter, &["json"])
                            .pick_file()
                        else {
                            return Ok(None);
                        };
                        let mut document: ThemeDocument = serde_json::from_reader(
                            io::BufReader::new(std::fs::File::open(path)?),
                        )?;
                        if document.id.is_empty() {
                            document.id = format!("theme-{}", Uuid::new_v4());
                        }
                        validate(&document.id, &document.theme)?;
                        document.id = format!("theme-{}", Uuid::new_v4());
                        Ok(Some(Box::new(document)))
                    }),
                    |result| message(Message::Imported(result)),
                )));
            }
            Message::Imported(result) => {
                if let Some(document) = result? {
                    self.mode = None;
                    self.draft = Some(*document);
                }
            }
            Message::Export(document) => {
                let t = i18n::settings();
                let title = t.theme_export_tooltip;
                let filter = t.theme_files_filter;
                return Ok(Action::Task(Task::perform(
                    ice_desktop_platform::blocking(move || {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_title(title)
                            .add_filter(filter, &["json"])
                            .set_file_name(format!("{}.json", document.id))
                            .save_file()
                        {
                            serde_json::to_writer_pretty(std::fs::File::create(path)?, &document)?;
                        }
                        Ok(())
                    }),
                    SettingsMessage::OperationFinished,
                )));
            }
            Message::Appearance(mode) => self.mode = Some(mode),
            Message::Advanced(value) => self.advanced = value,
            value => {
                let Some(draft) = &mut self.draft else {
                    return Ok(Action::None);
                };
                match value {
                    Message::Name(value) => draft.theme.name = value,
                    Message::Color(role, value) => {
                        let mode = self.mode.unwrap_or(draft.theme.appearance);
                        let palette = if mode == draft.theme.appearance {
                            &mut draft.theme.colors
                        } else {
                            draft
                                .theme
                                .variants
                                .entry(mode_name(mode).to_owned())
                                .or_default()
                        };
                        if value.trim().is_empty() {
                            palette.remove(role);
                        } else {
                            palette.insert(role.to_owned(), value);
                        }
                    }
                    Message::Save => {
                        draft.theme.name = draft.theme.name.trim().to_owned();
                        validate(&draft.id, &draft.theme).map_err(|error| error.to_string())?;
                        self.saving = true;
                        return Ok(Action::SaveTheme(
                            draft.id.clone(),
                            Box::new(draft.theme.clone()),
                        ));
                    }
                    _ => {}
                }
            }
        }
        Ok(Action::None)
    }

    pub(super) fn overlay<'a>(
        &'a self,
        base: Element<'a, SettingsMessage>,
        cs: Colors,
        height: f32,
    ) -> Element<'a, SettingsMessage> {
        let locale = i18n::current();
        let t = locale.settings();
        let common = locale.common();
        let close = message(Message::Close);
        if let Some((id, name)) = &self.removing {
            return dialog(base, true)
                .title(t.theme_remove_tooltip)
                .description(locale.remove_theme_description(name))
                .on_close(close.clone())
                .footer(
                    row![
                        style::control(common.cancel, ButtonStyle::Quiet).on_press(close),
                        style::control(t.theme_remove_tooltip, ButtonStyle::Primary)
                            .on_press(message(Message::Change(Change::Remove(id.clone())))),
                    ]
                    .spacing(8),
                )
                .into();
        }
        let Some(draft) = &self.draft else {
            return base;
        };
        let mode = self.mode.unwrap_or(draft.theme.appearance);
        let preview = preview(&draft.id, Some(&draft.theme), mode, cs.opacity);
        let mut content = column![
            preview,
            input(t.theme_name_placeholder, &draft.theme.name)
                .on_input(|value| message(Message::Name(value)))
                .width(Fill),
            row![
                select(Some(Mode(mode)), |Mode(mode)| message(Message::Appearance(
                    mode
                )))
                .options([Mode(Appearance::Light), Mode(Appearance::Dark)]),
                Space::new().width(Fill),
                switch(self.advanced)
                    .label(t.theme_advanced_colors)
                    .on_toggle(|value| message(Message::Advanced(value))),
            ]
            .align_y(Center)
            .spacing(10),
        ]
        .spacing(10);
        let palette = if mode == draft.theme.appearance {
            Some(&draft.theme.colors)
        } else {
            draft.theme.variants.get(mode_name(mode))
        };
        for &(role, label) in ROLES
            .iter()
            .take(if self.advanced { ROLES.len() } else { 2 })
        {
            let value = palette
                .and_then(|colors| colors.get(role))
                .map_or("", String::as_str);
            let color = style::parse_color(value).unwrap_or(cs.background);
            content = content.push(
                row![
                    style::ui_text(label(locale))
                        .size(style::scaled(13.0))
                        .width(Fill),
                    style::surface(Space::new().width(16).height(16), color, 4.0),
                    input("#rrggbb", value)
                        .on_input(move |value| message(Message::Color(role, value)))
                        .width(180),
                ]
                .align_y(Center)
                .spacing(8),
            );
        }
        dialog(base, true)
            .width(500.0)
            .title(t.theme_editor_title)
            .on_close(close.clone())
            .content(
                container(scrolling::vertical(content, |scroll| scroll))
                    .max_height((height - 130.0).max(100.0)),
            )
            .footer(
                row![
                    style::control(common.cancel, ButtonStyle::Quiet)
                        .on_press_maybe((!self.saving).then_some(close)),
                    style::control(t.theme_save_changes, ButtonStyle::Primary)
                        .on_press_maybe((!self.saving).then(|| message(Message::Save))),
                ]
                .spacing(8),
            )
            .into()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Mode(Appearance);

impl fmt::Display for Mode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let t = i18n::settings();
        formatter.write_str(match self.0 {
            Appearance::Light => t.mode_light,
            Appearance::Dark => t.mode_dark,
            Appearance::System => t.mode_system,
        })
    }
}

fn mode_name(mode: Appearance) -> &'static str {
    match mode {
        Appearance::Light => "light",
        Appearance::Dark => "dark",
        Appearance::System => "system",
    }
}

fn message(value: Message) -> SettingsMessage {
    SettingsMessage::Theme(value)
}

pub(super) fn view<'a>(
    settings: &'a Settings,
    backend: &Context<'a>,
    cs: Colors,
) -> Element<'a, SettingsMessage> {
    let t = i18n::settings();
    let themes = &backend.workspace.themes;
    let enabled = backend.environment.is_some();
    let current = themes
        .selected_appearance()
        .unwrap_or(match settings.preferences.appearance {
            style::Appearance::Light => Appearance::Light,
            _ => Appearance::Dark,
        });
    let mut modes = row![].spacing(8);
    for (mode, icon, label) in [
        (Appearance::Light, lucide::SUN, t.mode_light),
        (Appearance::Dark, lucide::MOON, t.mode_dark),
        (Appearance::System, lucide::MONITOR, t.mode_system),
    ] {
        let active = current == mode;
        let mut caption = style::ui_text(label).size(style::scaled(13.0));
        if active {
            caption = caption.font(style::ui_font_medium());
        }
        let control = style::control_with(
            row![
                icon.sized(15)
                    .color(if active { cs.focus } else { cs.muted }),
                caption,
            ]
            .spacing(7)
            .align_y(Center),
            if active {
                ButtonStyle::Selected
            } else {
                ButtonStyle::Quiet
            },
        )
        .width(Fill)
        .on_press_maybe(enabled.then(|| message(Message::Change(Change::Mode(mode)))));
        modes = modes.push(control);
    }
    let mut library = column![].spacing(10);
    const COLUMNS: usize = 3;
    for chunk in BUILT_IN_THEMES.chunks(COLUMNS) {
        let mut cards = row![].spacing(10);
        for &(id, name) in chunk {
            let selected = normalize_theme_id(&themes.default_theme) == id;
            let mut label = style::ui_text(name)
                .size(style::scaled(12.0))
                .color(if selected { cs.text } else { cs.muted });
            if selected {
                label = label.font(style::ui_font_medium());
            }
            let badge = selected.then(|| lucide::CHECK.sized(12).color(cs.focus));
            let card_body = column![
                row![
                    preview(id, None, Appearance::Light, cs.opacity),
                    preview(id, None, Appearance::Dark, cs.opacity)
                ]
                .spacing(4),
                row![label, Space::new().width(Fill), badge].align_y(Center),
            ]
            .spacing(6)
            .width(Fill);
            cards = cards.push(
                Pressable::new(card_body)
                    .width(Fill)
                    .padding([8, 8])
                    .on_press_maybe(
                        enabled.then(|| message(Message::Change(Change::Select(id.to_owned())))),
                    )
                    .style(move |_theme, status| {
                        let hovered = matches!(
                            status,
                            iced_button::Status::Hovered | iced_button::Status::Pressed
                        );
                        let (bg, stroke, width) = if selected {
                            (cs.selected, cs.focus.scale_alpha(0.75), 1.5)
                        } else if hovered {
                            (cs.hover, cs.border, 1.0)
                        } else {
                            (cs.surface_subtle, cs.border_subtle, 1.0)
                        };
                        iced_button::Style {
                            background: Some(bg.into()),
                            text_color: cs.text,
                            border: border::rounded(style::Radius::MD)
                                .color(stroke)
                                .width(width),
                            ..Default::default()
                        }
                    }),
            );
        }
        for _ in chunk.len()..COLUMNS {
            cards = cards.push(Space::new().width(Fill));
        }
        library = library.push(cards);
    }
    for (id, theme) in &themes.published {
        let document = || {
            Box::new(ThemeDocument {
                id: id.clone(),
                theme: theme.clone(),
            })
        };
        let actions = row![
            style::control(
                if themes.default_theme == *id {
                    t.theme_selected
                } else {
                    t.theme_use
                },
                ButtonStyle::Quiet
            )
            .size(ButtonSize::Sm)
            .on_press_maybe(
                (enabled && themes.default_theme != *id)
                    .then(|| message(Message::Change(Change::Select(id.clone()))))
            ),
            style::icon_button(
                lucide::PENCIL,
                t.theme_edit_tooltip,
                ButtonStyle::Quiet,
                enabled.then(|| message(Message::Edit(document())))
            ),
            style::icon_button(
                lucide::DOWNLOAD,
                t.theme_export_tooltip,
                ButtonStyle::Quiet,
                Some(message(Message::Export(document())))
            ),
            style::icon_button(
                lucide::TRASH_2,
                t.theme_remove_tooltip,
                ButtonStyle::Quiet,
                enabled.then(|| message(Message::ConfirmRemoval(id.clone(), theme.name.clone())))
            ),
        ]
        .spacing(5)
        .align_y(Center);
        library = library.push(setting(
            &theme.name,
            Mode(theme.appearance).to_string(),
            actions,
        ));
    }
    let action_pill =
        |icon: shadcn_iced::Icon, label: &'static str, on_press: Option<SettingsMessage>| {
            let active = on_press.is_some();
            let ink = if active { cs.text } else { cs.muted };
            Pressable::new(
                row![
                    icon.sized(13)
                        .color(if active { cs.muted } else { cs.faint }),
                    style::ui_text(label)
                        .size(style::scaled(12.0))
                        .font(style::ui_font_medium())
                        .color(ink),
                ]
                .spacing(6)
                .align_y(Center),
            )
            .padding([6, 12])
            .on_press_maybe(on_press)
            .style(move |_theme, status| {
                let hovered = active
                    && matches!(
                        status,
                        iced_button::Status::Hovered | iced_button::Status::Pressed
                    );
                let bg = if hovered { cs.hover } else { cs.surface_subtle };
                let stroke = if hovered { cs.border_strong } else { cs.border };
                iced_button::Style {
                    background: Some(bg.into()),
                    text_color: ink,
                    border: border::rounded(style::Radius::SM).color(stroke).width(1),
                    ..Default::default()
                }
            })
        };
    library = library.push(
        row![
            action_pill(
                lucide::PLUS,
                t.theme_create,
                enabled.then(|| message(Message::New)),
            ),
            action_pill(
                lucide::UPLOAD,
                t.theme_add,
                enabled.then(|| message(Message::Import)),
            ),
        ]
        .spacing(8),
    );
    column![
        group_keyed(
            "Color mode",
            t.color_mode_group,
            container(modes).padding(8)
        ),
        group_keyed("Themes", t.themes_group, container(library).padding(8)),
        settings
            .background
            .view(cs, settings.preferences.typography),
        (!enabled).then(|| {
            style::ui_text(t.waiting_local_env)
                .size(style::scaled(13.0))
                .color(cs.muted)
        }),
    ]
    .spacing(24)
    .into()
}

fn preview(
    id: &str,
    theme: Option<&ThemeFile>,
    mode: Appearance,
    opacity: f32,
) -> Element<'static, SettingsMessage> {
    let prefs = ThemePreferences {
        default_theme: id.to_owned(),
        default_appearance: Some(mode),
        published: theme
            .map(|theme| [(id.to_owned(), theme.clone())].into())
            .unwrap_or_default(),
        ..Default::default()
    };
    let (_, colors) = style::Appearance::Light.environment(&prefs, iced::theme::Mode::None);
    let colors = colors.with_alpha(opacity);
    let sidebar_column = container(
        column![
            style::bordered_surface(
                Space::new().width(Fill).height(4),
                colors.surface,
                colors.border_subtle,
                2.0
            ),
            style::surface(
                Space::new().width(Fill).height(4),
                colors.sidebar_row_selected,
                2.0
            ),
            style::surface(
                Space::new().width(Fill).height(4),
                colors.message_surface.scale_alpha(0.70),
                2.0
            ),
            style::surface(
                Space::new().width(Fill).height(4),
                colors.message_surface.scale_alpha(0.45),
                2.0
            ),
        ]
        .spacing(3)
        .padding([4, 4]),
    )
    .width(Length::FillPortion(2))
    .height(44)
    .style(move |_| container::Style::default().background(colors.sidebar));

    let bubble_row = row![
        Space::new().width(Length::FillPortion(2)),
        style::surface(
            Space::new().width(Fill).height(6),
            colors.message_surface,
            3.0
        )
        .width(Length::FillPortion(3)),
    ]
    .width(Fill);

    let canvas_column = container(
        column![
            bubble_row,
            style::surface(
                Space::new().width(Length::FillPortion(4)).height(3),
                colors.muted.scale_alpha(0.35),
                1.5
            ),
            style::surface(
                Space::new().width(Length::FillPortion(3)).height(3),
                colors.muted.scale_alpha(0.24),
                1.5
            ),
            Space::new().height(Fill),
            style::bordered_surface(
                row![
                    style::surface(
                        Space::new().width(Fill).height(3),
                        colors.muted.scale_alpha(0.28),
                        1.5
                    ),
                    style::surface(Space::new().width(6).height(6), colors.message_action, 99.0),
                ]
                .spacing(4)
                .align_y(Center)
                .padding([2, 3]),
                colors.composer_surface,
                colors.composer_border,
                4.0,
            ),
        ]
        .spacing(3)
        .padding([4, 5]),
    )
    .width(Length::FillPortion(5))
    .height(44);

    let frame_border = if colors.dark {
        colors.text.scale_alpha(0.16)
    } else {
        colors.border_subtle
    };
    container(
        row![
            sidebar_column,
            style::hairline_v(colors.sidebar_divider),
            canvas_column,
        ]
        .height(44)
        .width(Fill),
    )
    .width(Fill)
    .clip(true)
    .style(move |_| container::Style {
        background: Some(colors.background.into()),
        border: border::rounded(style::Radius::SM)
            .color(frame_border)
            .width(1),
        ..Default::default()
    })
    .into()
}

fn validate(id: &str, theme: &ThemeFile) -> io::Result<()> {
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    if id.is_empty()
        || id.len() > 48
        || id.starts_with('-')
        || matches!(id, "light" | "dark" | "system")
        || is_built_in_theme(id)
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(invalid("Invalid theme ID."));
    }
    if theme.name.trim().is_empty() || theme.name.encode_utf16().count() > 48 {
        return Err(invalid("Enter a theme name of up to 48 characters."));
    }
    if theme.version.is_some_and(|version| version != 1)
        || theme.appearance == Appearance::System
        || theme
            .variants
            .keys()
            .any(|mode| !matches!(mode.as_str(), "light" | "dark"))
    {
        return Err(invalid(
            "A theme needs version 1 and light or dark palettes.",
        ));
    }
    for value in theme
        .colors
        .iter()
        .chain(theme.variants.values().flat_map(|palette| palette.iter()))
        .filter_map(|(role, value)| style::is_supported_theme_role(role).then_some(value.as_str()))
        .chain(theme.canvas.as_deref())
        .chain(theme.accent.as_deref())
    {
        if style::parse_color(value).is_none() {
            return Err(invalid("Enter a hex or OKLCH theme color."));
        }
    }
    Ok(())
}
