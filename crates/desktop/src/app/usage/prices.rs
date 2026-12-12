use std::collections::{BTreeMap, BTreeSet};

use ice::config::ConfigFile;
use ice_code_server::usage::PriceOverride;
use iced::{
    Center, Color, Element, Fill, Length, border,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{
    button::Size,
    dialog,
    icon::lucide,
    input::input,
    menu,
    primitive::{Layer, layer::Animation},
    scroll_area::scroll_area,
    theme::tokens,
};

use crate::app::motion::{self, Presence, SpringParams};

use super::{
    ButtonStyle, Colors, Message as UsageMessage,
    controls::{divider, dropdown, environment_label, environment_menu, text_medium, toggle},
    data::{Environment, Environments, PriceOverrides},
    i18n, style,
};

const FIELD_COUNT: usize = 5;
const WIDTHS: [Length; FIELD_COUNT] = [
    Length::FillPortion(3),
    Length::Fixed(83.0),
    Length::Fixed(83.0),
    Length::Fixed(83.0),
    Length::Fixed(83.0),
];
const MODEL_WIDTH: Length = Length::FillPortion(4);
type Rates = [String; FIELD_COUNT];
type Entries = BTreeMap<Environment, BTreeMap<String, Rates>>;

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Close,
    Filter(bool),
    Environment(Option<Environment>),
    Add,
    Model(usize, String),
    Field(usize, usize, String),
    Reset(usize),
    Discard,
    Save,
}

pub(super) struct Prices {
    entries: Entries,
    editor: Option<Editor>,
    presence: Presence,
    config: Option<ConfigFile>,
    load_error: Option<String>,
}

impl Default for Prices {
    fn default() -> Self {
        Self {
            entries: Entries::new(),
            editor: None,
            presence: Presence::closed(SpringParams::GENTLE),
            config: None,
            load_error: None,
        }
    }
}

struct Editor {
    available: Environments,
    environments: BTreeSet<Environment>,
    filter_open: bool,
    rows: Vec<PriceRow>,
    saved: bool,
    error: Option<String>,
}

#[derive(Default)]
struct PriceRow {
    existing: bool,
    model: String,
    edits: [Option<String>; FIELD_COUNT],
    reset: bool,
}

impl PriceRow {
    fn changed(&self) -> bool {
        self.reset
            || (!self.existing && !self.model.trim().is_empty())
            || self.edits.iter().any(Option::is_some)
    }
}

impl Prices {
    pub(super) fn is_animating(&self) -> bool {
        self.presence.is_animating()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        self.presence.step(dt);
        if self.presence.is_dismissed() {
            self.editor = None;
        }
    }

    pub(super) fn restore(&mut self, config: ConfigFile) {
        match config.read_section("usage_prices") {
            Ok(entries) => self.entries = entries.unwrap_or_default(),
            Err(error) => {
                self.load_error =
                    Some(i18n::current().usage_could_not_read_prices(&error.to_string()))
            }
        }
        self.config = Some(config);
    }

    pub(super) fn overrides(&self) -> PriceOverrides {
        self.entries
            .iter()
            .map(|(environment, entries)| {
                let models = entries
                    .iter()
                    .map(|(model, value)| {
                        let rate = |index: usize| value[index].parse::<f64>().ok();
                        (
                            model.clone(),
                            PriceOverride {
                                map_to: (!value[0].is_empty()).then(|| value[0].clone()),
                                input: rate(1),
                                cache_read: rate(2),
                                cache_write: rate(3),
                                output: rate(4),
                            },
                        )
                    })
                    .collect();
                (*environment, models)
            })
            .collect()
    }

    pub(super) fn close(&mut self) {
        self.presence.hide();
        if self.presence.is_dismissed() {
            self.editor = None;
        }
    }

    pub(super) fn close_immediate(&mut self) {
        self.editor = None;
        self.presence.snap(false);
    }

    pub(super) fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    pub(super) fn open(
        &mut self,
        available: Environments,
        environments: BTreeSet<Environment>,
        seed: Option<&str>,
    ) {
        let mut rows = saved_rows(&self.entries, &environments);
        if let Some(seed) = seed.filter(|seed| !rows.iter().any(|row| row.model == *seed)) {
            rows.push(PriceRow {
                model: seed.to_owned(),
                ..PriceRow::default()
            });
        }
        self.editor = Some(Editor {
            available,
            environments,
            rows,
            filter_open: false,
            error: self.load_error.clone(),
            saved: false,
        });
        self.presence.restart_open();
    }

    pub(super) fn update(&mut self, message: Message) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        match message {
            Message::Close => self.close(),
            Message::Filter(open) => editor.filter_open = open,
            Message::Environment(environment) if !editor.rows.iter().any(PriceRow::changed) => {
                toggle(
                    &mut editor.environments,
                    environment,
                    editor.available.keys().copied(),
                );
                editor.rows = saved_rows(&self.entries, &editor.environments);
                editor.saved = false;
                editor.error = None;
            }
            Message::Environment(_) => {}
            Message::Add => {
                editor.rows.push(PriceRow::default());
                editor.filter_open = false;
                editor.saved = false;
            }
            Message::Model(index, value) => {
                if let Some(row) = editor.rows.get_mut(index).filter(|row| !row.existing) {
                    row.model = value;
                    editor.error = None;
                    editor.saved = false;
                }
            }
            Message::Field(index, field, value) => {
                if let Some(entry) = editor
                    .rows
                    .get_mut(index)
                    .and_then(|row| row.edits.get_mut(field))
                {
                    *entry = Some(value);
                    editor.error = None;
                    editor.saved = false;
                }
            }
            Message::Reset(index) => {
                if let Some(row) = editor.rows.get_mut(index) {
                    if row.existing {
                        row.reset = !row.reset;
                    } else {
                        editor.rows.remove(index);
                    }
                    editor.saved = false;
                    editor.error = None;
                }
            }
            Message::Discard => {
                editor.rows = saved_rows(&self.entries, &editor.environments);
                editor.error = None;
                editor.saved = false;
            }
            Message::Save => match save(&self.entries, self.config.as_ref(), editor) {
                Ok(updated) => {
                    self.entries = updated;
                    editor.rows = saved_rows(&self.entries, &editor.environments);
                    editor.error = None;
                    editor.saved = true;
                    self.load_error = None;
                }
                Err(error) => editor.error = Some(error),
            },
        }
    }

    pub(super) fn overlay<'a>(
        &'a self,
        base: Element<'a, UsageMessage>,
        cs: Colors,
    ) -> Element<'a, UsageMessage> {
        let mounted = self.presence.is_mounted() && self.editor.is_some();
        let open = self.presence.is_open() && self.editor.is_some();
        let progress = self.presence.progress();
        let content: Option<Element<'a, UsageMessage>> = if mounted {
            let modal_cs = cs.with_alpha(motion::modal_opacity(progress, open));
            self.editor.as_ref().map(|editor| {
                motion::modal_reveal(progress, open, self.view(editor, modal_cs)).into()
            })
        } else {
            None
        };
        let dark = cs.dark;
        Layer::new(
            base,
            content.unwrap_or_else(|| Space::new().into()),
            mounted,
        )
        .animation(Animation::None)
        .padding(dialog::LAYER_PADDING)
        .backdrop_with(move |_| Color::BLACK.scale_alpha(motion::backdrop_alpha(progress, dark)))
        .on_dismiss(UsageMessage::Prices(Message::Close))
        .into()
    }

    fn view(&self, editor: &Editor, cs: Colors) -> Element<'static, UsageMessage> {
        use UsageMessage::Prices;
        let locale = i18n::current();
        let ut = locale.usage();
        let changed = editor.rows.iter().any(PriceRow::changed);
        let label = environment_label(&editor.environments, &editor.available);
        let target = if changed {
            style::control(label.clone(), ButtonStyle::Quiet)
                .size(Size::Sm)
                .disabled(true)
                .into()
        } else {
            dropdown(
                label.clone(),
                editor.filter_open,
                Prices(Message::Filter(!editor.filter_open)),
                Prices(Message::Filter(false)),
                menu::panel_with(environment_menu(
                    &editor.environments,
                    &editor.available,
                    None,
                    |environment| Prices(Message::Environment(environment)),
                    cs,
                )),
                false,
                cs,
            )
        };
        let controls = row![
            text_medium(ut.apply_to, 13),
            target,
            Space::new().width(Fill),
            text(ut.usd_per_million_tokens).size(12).color(cs.muted),
        ]
        .spacing(7)
        .align_y(Center);
        let content: Element<'static, UsageMessage> = if editor.environments.is_empty() {
            text(ut.select_env_for_prices)
                .size(13)
                .color(cs.muted)
                .into()
        } else {
            column![
                self.table(editor, cs),
                text(ut.price_editor_hint).size(12).color(cs.muted),
            ]
            .spacing(9)
            .width(Fill)
            .into()
        };
        let mut content = column![controls, content].spacing(10).width(Fill);
        if editor.saved {
            for environment in &editor.environments {
                content = content.push(row![
                    text(
                        editor
                            .available
                            .get(environment)
                            .cloned()
                            .unwrap_or_default()
                    )
                    .size(12)
                    .width(Fill)
                    .color(cs.muted),
                    text(ut.saved).size(12).color(cs.muted),
                ]);
            }
        }
        if let Some(error) = &editor.error {
            content = content.push(text(error.clone()).size(12).color(cs.danger));
        }
        let header = row![
            column![
                text_medium(ut.custom_model_prices, 18),
                text(ut.custom_prices_subtitle).size(13).color(cs.muted),
            ]
            .spacing(5)
            .width(Fill),
            dialog::close_button(Some(Prices(Message::Close))),
        ];
        let save = changed && !editor.environments.is_empty();
        let footer = row![
            container(changed.then(|| {
                text(locale.usage_changes_apply_to(&label))
                    .size(12)
                    .color(cs.muted)
            }))
            .width(Fill),
            changed.then(|| style::control(ut.discard_changes, ButtonStyle::Plain)
                .size(Size::Sm)
                .on_press(Prices(Message::Discard))),
            style::control(ut.save_changes, ButtonStyle::Primary)
                .size(Size::Sm)
                .disabled(!save)
                .on_press_maybe(save.then_some(Prices(Message::Save))),
        ]
        .spacing(8)
        .align_y(Center);
        dialog::surface(
            column![
                header,
                container(crate::app::scrolling::smooth(scroll_area(content))).max_height(412),
                footer
            ]
            .spacing(16)
            .padding(22)
            .width(Fill),
            896.0,
        )
    }

    fn table(&self, editor: &Editor, cs: Colors) -> Element<'static, UsageMessage> {
        use UsageMessage::Prices;
        let locale = i18n::current();
        let ut = locale.usage();
        let mut header =
            row![container(text(ut.model_id).size(12).color(cs.muted)).width(MODEL_WIDTH)]
                .spacing(6)
                .align_y(Center);
        for (label, width) in ut.price_headings.into_iter().zip(WIDTHS) {
            header = header.push(container(text(label).size(12).color(cs.muted)).width(width));
        }
        let mut table = column![
            header
                .push(style::icon_button(
                    lucide::PLUS,
                    ut.add_model_price,
                    ButtonStyle::Quiet,
                    Some(Prices(Message::Add))
                ))
                .padding([5, 8]),
            divider(1.0),
        ]
        .width(Fill);
        for (index, row) in editor.rows.iter().enumerate() {
            let model: Element<'_, UsageMessage> = if row.existing {
                text(row.model.clone()).size(13).into()
            } else {
                input(ut.model_id, &row.model)
                    .padding([4, 6])
                    .on_input(move |value| Prices(Message::Model(index, value)))
                    .into()
            };
            let mut cells = row![container(model).width(MODEL_WIDTH)]
                .spacing(6)
                .align_y(Center)
                .width(Fill);
            if row.reset {
                cells = cells.push(
                    text(ut.automatic_pricing_after_saving)
                        .size(13)
                        .color(cs.muted)
                        .width(Fill),
                );
            } else {
                for (field, width) in WIDTHS.into_iter().enumerate() {
                    let (value, mixed) = self.cell(editor, row, field);
                    let placeholder = if mixed {
                        ut.mixed
                    } else {
                        match field {
                            0 => ut.optional,
                            2 | 3 => ut.input_rate,
                            _ => "0.00",
                        }
                    };
                    cells = cells.push(
                        container(
                            input(placeholder, &value)
                                .text_size(12.0)
                                .padding([4, 6])
                                .on_input(move |value| Prices(Message::Field(index, field, value))),
                        )
                        .width(width),
                    );
                    if field == 0 && !value.trim().is_empty() {
                        cells = cells.push(
                            text(locale.usage_counted_as(&value))
                                .size(12)
                                .color(cs.muted)
                                .width(350),
                        );
                        break;
                    }
                }
            }
            let (icon, hint) = if !row.existing {
                (lucide::X, ut.remove_row)
            } else if row.reset {
                (lucide::ROTATE_CCW, ut.undo_reset)
            } else {
                (lucide::ROTATE_CCW, ut.reset_to_automatic)
            };
            table = table
                .push(
                    cells
                        .push(style::icon_button(
                            icon,
                            hint,
                            ButtonStyle::Quiet,
                            Some(Prices(Message::Reset(index))),
                        ))
                        .padding([5, 8]),
                )
                .push(divider(0.5));
        }
        if editor.rows.is_empty() {
            table = table.push(
                container(text(ut.no_custom_prices).size(13).color(cs.muted))
                    .center_x(Fill)
                    .padding(22),
            );
        }
        container(table)
            .width(Fill)
            .style(|theme| {
                container::Style::default().border(
                    border::rounded(8)
                        .color(tokens(theme).palette.border)
                        .width(1),
                )
            })
            .into()
    }

    fn cell(&self, editor: &Editor, row: &PriceRow, field: usize) -> (String, bool) {
        if let Some(value) = &row.edits[field] {
            return (value.clone(), false);
        }
        let mut values = editor.environments.iter().map(|environment| {
            self.entries
                .get(environment)
                .and_then(|rows| rows.get(&row.model))
                .map(|rates| rates[field].as_str())
        });
        let initial = values.next().flatten();
        if values.any(|value| value != initial) {
            return (String::new(), true);
        }
        (initial.unwrap_or_default().to_owned(), false)
    }
}

fn saved_rows(entries: &Entries, selected: &BTreeSet<Environment>) -> Vec<PriceRow> {
    let models: BTreeSet<_> = selected
        .iter()
        .filter_map(|environment| entries.get(environment))
        .flat_map(|models| models.keys())
        .collect();
    models
        .into_iter()
        .map(|model| PriceRow {
            model: model.clone(),
            existing: true,
            ..PriceRow::default()
        })
        .collect()
}

fn save(
    entries: &Entries,
    config: Option<&ConfigFile>,
    editor: &Editor,
) -> Result<Entries, String> {
    let Some(config) = config else {
        return save_rows(entries, editor);
    };
    config
        .update_section("usage_prices", entries.clone(), |current| {
            *current = save_rows(current, editor).map_err(std::io::Error::other)?;
            Ok(())
        })
        .map(|(updated, ())| updated)
        .map_err(|error| error.to_string())
}

fn save_rows(current: &Entries, editor: &Editor) -> Result<Entries, String> {
    let locale = i18n::current();
    let mut visited = BTreeSet::new();
    for row in &editor.rows {
        let model = row.model.trim();
        if row.changed() && model.is_empty() {
            return Err(locale.usage().err_missing_model_id.into());
        }
        if !model.is_empty() && !visited.insert(model) {
            return Err(locale.usage_duplicate_model(model));
        }
    }
    let mut updated = current.clone();
    for &environment in &editor.environments {
        let models = updated.entry(environment).or_default();
        for row in editor.rows.iter().filter(|row| row.changed()) {
            let model = row.model.trim();
            if row.reset {
                models.remove(model);
                continue;
            }
            let rates = models.entry(model.to_owned()).or_default();
            for (rate, edit) in rates.iter_mut().zip(&row.edits) {
                if let Some(edit) = edit {
                    *rate = edit.trim().to_owned();
                }
            }
            if !rates[0].is_empty() {
                if rates[0] == model {
                    return Err(locale.usage_self_mapping(model));
                }
                continue;
            }
            for (field, value) in rates.iter().enumerate().skip(1) {
                if value.is_empty() && matches!(field, 2 | 3) {
                    continue;
                }
                if !value
                    .parse::<f64>()
                    .is_ok_and(|rate| rate.is_finite() && rate >= 0.0)
                {
                    return Err(locale.usage_invalid_rate(field, model));
                }
            }
        }
        for model in models.keys() {
            let mut visited = BTreeSet::new();
            let mut target = model.as_str();
            while let Some(next) = models
                .get(target)
                .map(|rates| rates[0].as_str())
                .filter(|target| !target.is_empty())
            {
                if !visited.insert(target) {
                    return Err(locale.usage_circular_mapping(model));
                }
                target = next;
            }
        }
    }
    Ok(updated)
}
