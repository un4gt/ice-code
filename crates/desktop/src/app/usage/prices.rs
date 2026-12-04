use std::collections::{BTreeMap, BTreeSet};

use ice_code_server::usage::PriceOverride;
use iced::{
    Center, Element, Fill, Length, border,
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
use t3coder_core::config::ConfigFile;

use super::{
    ButtonStyle, Colors, Message as UsageMessage,
    controls::{divider, dropdown, environment_label, environment_menu, text_medium, toggle},
    data::{Environment, Environments, PriceOverrides},
    style,
};

const HEADINGS: [&str; 5] = ["Map to", "Input", "Cache read", "Cache write", "Output"];
const WIDTHS: [Length; 5] = [
    Length::FillPortion(3),
    Length::Fixed(83.0),
    Length::Fixed(83.0),
    Length::Fixed(83.0),
    Length::Fixed(83.0),
];
const MODEL_WIDTH: Length = Length::FillPortion(4);
type Rates = [String; HEADINGS.len()];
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

#[derive(Default)]
pub(super) struct Prices {
    entries: Entries,
    editor: Option<Editor>,
    config: Option<ConfigFile>,
    load_error: Option<String>,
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
    edits: [Option<String>; HEADINGS.len()],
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
    pub(super) fn restore(&mut self, config: ConfigFile) {
        match config.read_section("usage_prices") {
            Ok(entries) => self.entries = entries.unwrap_or_default(),
            Err(error) => self.load_error = Some(format!("Could not read model prices: {error}")),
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
        self.editor = None;
    }

    pub(super) fn is_open(&self) -> bool {
        self.editor.is_some()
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
        let content = self.editor.as_ref().map(|editor| self.view(editor, cs));
        Layer::new(
            base,
            content.unwrap_or_else(|| Space::new().into()),
            self.editor.is_some(),
        )
        .animation(Animation::None)
        .padding(dialog::LAYER_PADDING)
        .backdrop_with(dialog::backdrop)
        .on_dismiss(UsageMessage::Prices(Message::Close))
        .into()
    }

    fn view(&self, editor: &Editor, cs: Colors) -> Element<'static, UsageMessage> {
        use UsageMessage::Prices;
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
            text_medium("Apply to", 13),
            target,
            Space::new().width(Fill),
            text("USD / million tokens").size(12).color(cs.muted),
        ]
        .spacing(7)
        .align_y(Center);
        let content: Element<'static, UsageMessage> = if editor.environments.is_empty() {
            text("Select an environment to see and change its model prices.")
                .size(13)
                .color(cs.muted)
                .into()
        } else {
            column![
                self.table(editor, cs),
                text("Blank cache rates use the input price. Enter 0 for free tokens. Mixed cells keep each environment’s rate until you edit them.")
                    .size(12).color(cs.muted),
            ].spacing(9).width(Fill).into()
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
                    text("Saved").size(12).color(cs.muted),
                ]);
            }
        }
        if let Some(error) = &editor.error {
            content = content.push(text(error.clone()).size(12).color(cs.danger));
        }
        let header = row![
            column![
                text_medium("Custom model prices", 18),
                text("Prices and mappings apply to the selected environments.")
                    .size(13)
                    .color(cs.muted),
            ]
            .spacing(5)
            .width(Fill),
            dialog::close_button(Some(Prices(Message::Close))),
        ];
        let save = changed && !editor.environments.is_empty();
        let footer = row![
            container(changed.then(|| {
                text(format!("Changes apply to {label}"))
                    .size(12)
                    .color(cs.muted)
            }))
            .width(Fill),
            changed.then(|| style::control("Discard changes", ButtonStyle::Plain)
                .size(Size::Sm)
                .on_press(Prices(Message::Discard))),
            style::control("Save changes", ButtonStyle::Primary)
                .size(Size::Sm)
                .disabled(!save)
                .on_press_maybe(save.then_some(Prices(Message::Save))),
        ]
        .spacing(8)
        .align_y(Center);
        dialog::surface(
            column![
                header,
                container(scroll_area(content)).max_height(412),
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
        let mut header =
            row![container(text("Model ID").size(12).color(cs.muted)).width(MODEL_WIDTH)]
                .spacing(6)
                .align_y(Center);
        for (label, width) in HEADINGS.into_iter().zip(WIDTHS) {
            header = header.push(container(text(label).size(12).color(cs.muted)).width(width));
        }
        let mut table = column![
            header
                .push(style::icon_button(
                    lucide::PLUS,
                    "Add model price",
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
                input("Model ID", &row.model)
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
                    text("Automatic pricing after saving")
                        .size(13)
                        .color(cs.muted)
                        .width(Fill),
                );
            } else {
                for (field, width) in WIDTHS.into_iter().enumerate() {
                    let (value, mixed) = self.cell(editor, row, field);
                    let placeholder = if mixed {
                        "Mixed"
                    } else {
                        match field {
                            0 => "Optional",
                            2 | 3 => "Input rate",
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
                            text(format!("Counted as {value}"))
                                .size(12)
                                .color(cs.muted)
                                .width(350),
                        );
                        break;
                    }
                }
            }
            let (icon, hint) = if !row.existing {
                (lucide::X, "Remove row")
            } else if row.reset {
                (lucide::ROTATE_CCW, "Undo reset")
            } else {
                (lucide::ROTATE_CCW, "Reset to automatic")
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
                container(
                    text("No custom prices or mappings. Add a row to set one.")
                        .size(13)
                        .color(cs.muted),
                )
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
    let mut visited = BTreeSet::new();
    for row in &editor.rows {
        let model = row.model.trim();
        if row.changed() && model.is_empty() {
            return Err("Enter a model ID for every edited row.".into());
        }
        if !model.is_empty() && !visited.insert(model) {
            return Err(format!("{model} is listed more than once."));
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
                    return Err(format!("{model} cannot map to itself."));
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
                    return Err(format!(
                        "Enter a valid {} rate for {model}.",
                        HEADINGS[field].to_lowercase()
                    ));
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
                    return Err(format!("{model} is part of a circular model mapping."));
                }
                target = next;
            }
        }
    }
    Ok(updated)
}
