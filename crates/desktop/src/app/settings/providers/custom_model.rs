use std::collections::BTreeSet;

use ice::{
    orchestration::ProviderModel,
    provider::{CustomModel, ProviderDriver},
};
use ice_ui::{input::input, select::select, tooltip::tooltip};
use iced::{
    Center, Element, Fill, Padding,
    widget::{Space, column, container, row},
};
use serde_json::{Value, json};
use shadcn_iced::{button::Size, icon::lucide, switch, tokens};

use super::super::{rem, scaled, text_xs, ui_text};
use super::{Message as ProviderMessage, SettingsMessage, message};
use crate::app::{
    i18n,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Kind {
    Select,
    Boolean,
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = i18n::providers();
        f.write_str(match self {
            Self::Select => t.custom_model_kind_select,
            Self::Boolean => t.custom_model_kind_boolean,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Choice {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) is_default: bool,
    pub(super) description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Descriptor {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) kind: Kind,
    pub(super) choices: Vec<Choice>,
    pub(super) current_boolean: Option<bool>,
    pub(super) description: Option<String>,
    pub(super) extra_fields: serde_json::Map<String, Value>,
    pub(super) preserved_options: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Draft {
    pub(super) slug: String,
    pub(super) name: String,
    pub(super) descriptors: Vec<Descriptor>,
    pub(super) original_capabilities: Option<Value>,
    pub(super) preserved_descriptors: Vec<Value>,
    pub(super) error: Option<String>,
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    SetName(String),
    ReplaceDescriptors(Vec<Descriptor>),
    AddDescriptor(Descriptor),
    RemoveDescriptor(usize),
    ApplyPreset(usize, Option<Descriptor>),
    SetId(usize, String),
    SetLabel(usize, String),
    SetKind(usize, Kind),
    AddChoice(usize),
    RemoveChoice(usize, usize),
    SetChoiceId(usize, usize, String),
    SetChoiceLabel(usize, usize, String),
    SetChoiceDefault(usize, usize, bool),
    Save(String),
    Cancel,
}

struct Preset {
    id: &'static str,
    label: &'static str,
    kind: Kind,
    choices: &'static [(&'static str, &'static str, bool)],
}

impl Preset {
    fn to_descriptor(&self) -> Descriptor {
        let locale = i18n::current();
        Descriptor {
            id: self.id.to_owned(),
            label: locale
                .custom_model_preset_label(self.id, self.label)
                .to_owned(),
            kind: self.kind,
            choices: self
                .choices
                .iter()
                .map(|(id, label, is_default)| Choice {
                    id: (*id).to_owned(),
                    label: locale
                        .custom_model_choice_label(id)
                        .unwrap_or(label)
                        .to_owned(),
                    is_default: *is_default,
                    description: None,
                })
                .collect(),
            current_boolean: None,
            description: None,
            extra_fields: serde_json::Map::new(),
            preserved_options: Vec::new(),
        }
    }
}

const STANDARD_EFFORTS: &[(&str, &str, bool)] = &[
    ("low", "Low", false),
    ("medium", "Medium", true),
    ("high", "High", false),
    ("xhigh", "Extra High", false),
];

const CLAUDE_EFFORTS: &[(&str, &str, bool)] = &[
    ("low", "Low", false),
    ("medium", "Medium", false),
    ("high", "High", true),
    ("xhigh", "Extra High", false),
    ("max", "Max", false),
];

const PI_THINKING: &[(&str, &str, bool)] = &[
    ("off", "Off", false),
    ("minimal", "Minimal", false),
    ("low", "Low", false),
    ("medium", "Medium", true),
    ("high", "High", false),
    ("xhigh", "Extra High", false),
    ("max", "Max", false),
];

const SERVICE_TIERS: &[(&str, &str, bool)] =
    &[("default", "Standard", true), ("fast", "Fast", false)];
const OPENCODE_AGENTS: &[(&str, &str, bool)] = &[("build", "Build", true), ("plan", "Plan", false)];

const CODEX_PRESETS: &[Preset] = &[
    Preset {
        id: "reasoningEffort",
        label: "Reasoning",
        kind: Kind::Select,
        choices: STANDARD_EFFORTS,
    },
    Preset {
        id: "serviceTier",
        label: "Speed",
        kind: Kind::Select,
        choices: SERVICE_TIERS,
    },
];

const CLAUDE_PRESETS: &[Preset] = &[
    Preset {
        id: "effort",
        label: "Reasoning",
        kind: Kind::Select,
        choices: CLAUDE_EFFORTS,
    },
    Preset {
        id: "fastMode",
        label: "Fast Mode",
        kind: Kind::Boolean,
        choices: &[],
    },
    Preset {
        id: "thinking",
        label: "Thinking",
        kind: Kind::Boolean,
        choices: &[],
    },
];

const PI_PRESETS: &[Preset] = &[Preset {
    id: "thinking",
    label: "Thinking",
    kind: Kind::Select,
    choices: PI_THINKING,
}];

const OPENCODE_PRESETS: &[Preset] = &[
    Preset {
        id: "variant",
        label: "Reasoning",
        kind: Kind::Select,
        choices: STANDARD_EFFORTS,
    },
    Preset {
        id: "agent",
        label: "Agent",
        kind: Kind::Select,
        choices: OPENCODE_AGENTS,
    },
];

fn presets_for(driver: ProviderDriver) -> &'static [Preset] {
    match driver {
        ProviderDriver::Codex => CODEX_PRESETS,
        ProviderDriver::Claude => CLAUDE_PRESETS,
        ProviderDriver::Pi => PI_PRESETS,
        ProviderDriver::OpenCode => OPENCODE_PRESETS,
        ProviderDriver::Acp | ProviderDriver::Antigravity => &[],
    }
}

fn empty_descriptor() -> Descriptor {
    Descriptor {
        id: String::new(),
        label: String::new(),
        kind: Kind::Select,
        choices: Vec::new(),
        current_boolean: None,
        description: None,
        extra_fields: serde_json::Map::new(),
        preserved_options: Vec::new(),
    }
}

fn empty_choice() -> Choice {
    Choice {
        id: String::new(),
        label: String::new(),
        is_default: false,
        description: None,
    }
}

fn format_choice_label(id: &str) -> String {
    i18n::current()
        .custom_model_choice_label(id)
        .map_or_else(|| id.to_owned(), str::to_owned)
}

fn split_descriptors_from_value(
    capabilities: Option<&Value>,
    driver: ProviderDriver,
) -> (Vec<Descriptor>, Vec<Value>) {
    let Some(items) = capabilities
        .and_then(|value| value.get("optionDescriptors"))
        .and_then(Value::as_array)
    else {
        return (Vec::new(), Vec::new());
    };
    let mut editable = Vec::new();
    let mut preserved = Vec::new();
    for item in items {
        let Some(id) = item["id"].as_str().map(str::to_owned) else {
            preserved.push(item.clone());
            continue;
        };
        if driver == ProviderDriver::Claude && id == "contextWindow" {
            preserved.push(item.clone());
            continue;
        }
        let label = item["label"].as_str().unwrap_or(&id).to_owned();
        let description = item["description"].as_str().map(str::to_owned);
        let kind = if item["type"] == "boolean" {
            Kind::Boolean
        } else {
            Kind::Select
        };
        let current_boolean = if kind == Kind::Boolean {
            item["currentValue"].as_bool()
        } else {
            None
        };
        let prompt_injected: BTreeSet<&str> = item["promptInjectedValues"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let current_select = item["currentValue"].as_str();
        let mut raw_choices = Vec::new();
        let mut preserved_options = Vec::new();
        if kind == Kind::Select {
            for option in item["options"].as_array().into_iter().flatten() {
                let Some(choice_id) = option["id"].as_str() else {
                    preserved_options.push(option.clone());
                    continue;
                };
                if prompt_injected.contains(choice_id) {
                    preserved_options.push(option.clone());
                    continue;
                }
                let choice_label = option["label"].as_str().unwrap_or(choice_id);
                raw_choices.push((
                    choice_id.to_owned(),
                    choice_label.to_owned(),
                    option["isDefault"].as_bool().unwrap_or(false),
                    option["description"].as_str().map(str::to_owned),
                ));
            }
        }
        let default_index = current_select
            .and_then(|cur| raw_choices.iter().position(|(cid, ..)| cid == cur))
            .or_else(|| {
                raw_choices
                    .iter()
                    .position(|(_, _, is_default, _)| *is_default)
            });
        let choices = raw_choices
            .into_iter()
            .enumerate()
            .map(|(idx, (cid, clabel, _, cdesc))| Choice {
                id: cid,
                label: clabel,
                is_default: default_index == Some(idx),
                description: cdesc,
            })
            .collect();
        let extra_fields = item
            .as_object()
            .map(|map| {
                map.iter()
                    .filter(|(k, _)| {
                        !matches!(
                            k.as_str(),
                            "id" | "label" | "type" | "description" | "options" | "currentValue"
                        )
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        editable.push(Descriptor {
            id,
            label,
            kind,
            choices,
            current_boolean,
            description,
            extra_fields,
            preserved_options,
        });
    }
    (editable, preserved)
}

pub(super) fn descriptors_from_model(
    model: &ProviderModel,
    driver: ProviderDriver,
) -> Vec<Descriptor> {
    let locale = i18n::current();
    let mut descriptors = Vec::new();
    if !model.reasoning_efforts.is_empty() {
        let (id, label) = match driver {
            ProviderDriver::Claude => ("effort", "Reasoning"),
            ProviderDriver::Pi => ("thinking", "Thinking"),
            ProviderDriver::OpenCode => ("variant", "Reasoning"),
            ProviderDriver::Codex | ProviderDriver::Acp | ProviderDriver::Antigravity => {
                ("reasoningEffort", "Reasoning")
            }
        };
        let default = model.default_reasoning_effort.as_deref();
        descriptors.push(Descriptor {
            id: id.to_owned(),
            label: locale.custom_model_preset_label(id, label).to_owned(),
            kind: Kind::Select,
            choices: model
                .reasoning_efforts
                .iter()
                .map(|effort| Choice {
                    id: effort.clone(),
                    label: format_choice_label(effort),
                    is_default: default == Some(effort.as_str()),
                    description: None,
                })
                .collect(),
            current_boolean: None,
            description: None,
            extra_fields: serde_json::Map::new(),
            preserved_options: Vec::new(),
        });
    }
    if model.supports_fast {
        let standard_label = locale
            .custom_model_choice_label("default")
            .unwrap_or("Standard");
        let fast_label = locale.custom_model_choice_label("fast").unwrap_or("Fast");
        if let Some(tier) = &model.fast_service_tier {
            descriptors.push(Descriptor {
                id: "serviceTier".to_owned(),
                label: locale
                    .custom_model_preset_label("serviceTier", "Speed")
                    .to_owned(),
                kind: Kind::Select,
                choices: vec![
                    Choice {
                        id: "default".to_owned(),
                        label: standard_label.to_owned(),
                        is_default: !tier.is_default,
                        description: None,
                    },
                    Choice {
                        id: tier.id.clone(),
                        label: fast_label.to_owned(),
                        is_default: tier.is_default,
                        description: None,
                    },
                ],
                current_boolean: None,
                description: None,
                extra_fields: serde_json::Map::new(),
                preserved_options: Vec::new(),
            });
        } else if driver == ProviderDriver::Codex {
            descriptors.push(Descriptor {
                id: "serviceTier".to_owned(),
                label: locale
                    .custom_model_preset_label("serviceTier", "Speed")
                    .to_owned(),
                kind: Kind::Select,
                choices: vec![
                    Choice {
                        id: "default".to_owned(),
                        label: standard_label.to_owned(),
                        is_default: true,
                        description: None,
                    },
                    Choice {
                        id: "fast".to_owned(),
                        label: fast_label.to_owned(),
                        is_default: false,
                        description: None,
                    },
                ],
                current_boolean: None,
                description: None,
                extra_fields: serde_json::Map::new(),
                preserved_options: Vec::new(),
            });
        } else {
            descriptors.push(Descriptor {
                id: "fastMode".to_owned(),
                label: locale
                    .custom_model_preset_label("fastMode", "Fast Mode")
                    .to_owned(),
                kind: Kind::Boolean,
                choices: Vec::new(),
                current_boolean: None,
                description: None,
                extra_fields: serde_json::Map::new(),
                preserved_options: Vec::new(),
            });
        }
    }
    descriptors
}

impl Draft {
    pub(super) fn from_custom_model(entry: &CustomModel, driver: ProviderDriver) -> Self {
        let slug = entry.slug().to_owned();
        let name = if entry.name() == slug {
            String::new()
        } else {
            entry.name().to_owned()
        };
        let (descriptors, preserved_descriptors) =
            split_descriptors_from_value(entry.capabilities(), driver);
        Self {
            slug,
            name,
            descriptors,
            original_capabilities: entry.capabilities().cloned(),
            preserved_descriptors,
            error: None,
        }
    }

    pub(super) fn update(&mut self, event: Message) {
        self.error = None;
        match event {
            Message::SetName(name) => self.name = name,
            Message::ReplaceDescriptors(descriptors) => self.descriptors = descriptors,
            Message::AddDescriptor(descriptor) => self.descriptors.push(descriptor),
            Message::RemoveDescriptor(index) => {
                if index < self.descriptors.len() {
                    self.descriptors.remove(index);
                }
            }
            Message::ApplyPreset(index, preset) => {
                if let Some(descriptor) = self.descriptors.get_mut(index) {
                    match preset {
                        Some(replacement) => *descriptor = replacement,
                        None => descriptor.id.clear(),
                    }
                }
            }
            Message::SetId(index, id) => {
                if let Some(descriptor) = self.descriptors.get_mut(index) {
                    descriptor.id = id;
                }
            }
            Message::SetLabel(index, label) => {
                if let Some(descriptor) = self.descriptors.get_mut(index) {
                    descriptor.label = label;
                }
            }
            Message::SetKind(index, kind) => {
                if let Some(descriptor) = self.descriptors.get_mut(index) {
                    descriptor.kind = kind;
                }
            }
            Message::AddChoice(index) => {
                if let Some(descriptor) = self.descriptors.get_mut(index) {
                    descriptor.choices.push(empty_choice());
                }
            }
            Message::RemoveChoice(index, choice_index) => {
                if let Some(descriptor) = self.descriptors.get_mut(index)
                    && choice_index < descriptor.choices.len()
                {
                    descriptor.choices.remove(choice_index);
                }
            }
            Message::SetChoiceId(index, choice_index, id) => {
                if let Some(choice) = self
                    .descriptors
                    .get_mut(index)
                    .and_then(|d| d.choices.get_mut(choice_index))
                {
                    choice.id = id;
                }
            }
            Message::SetChoiceLabel(index, choice_index, label) => {
                if let Some(choice) = self
                    .descriptors
                    .get_mut(index)
                    .and_then(|d| d.choices.get_mut(choice_index))
                {
                    choice.label = label;
                }
            }
            Message::SetChoiceDefault(index, choice_index, is_default) => {
                if let Some(descriptor) = self.descriptors.get_mut(index) {
                    for (idx, choice) in descriptor.choices.iter_mut().enumerate() {
                        if idx == choice_index {
                            choice.is_default = is_default;
                        } else if is_default {
                            choice.is_default = false;
                        }
                    }
                }
            }
            Message::Save(_) | Message::Cancel => {}
        }
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        let locale = i18n::current();
        let mut seen_ids = BTreeSet::new();
        for (index, descriptor) in self.descriptors.iter().enumerate() {
            let position = index + 1;
            let id = descriptor.id.trim();
            if id.is_empty() {
                return Err(locale.custom_model_option_needs_id(position));
            }
            if !seen_ids.insert(id.to_owned()) {
                return Err(locale.custom_model_option_duplicate_id(position, id));
            }
            if descriptor.label.trim().is_empty() {
                return Err(locale.custom_model_option_needs_label(position));
            }
            if descriptor.kind != Kind::Select {
                continue;
            }
            if descriptor.choices.is_empty() {
                return Err(locale.custom_model_option_needs_choice(position));
            }
            let mut seen_choices = BTreeSet::new();
            for choice in &descriptor.choices {
                let choice_id = choice.id.trim();
                if choice_id.is_empty() {
                    return Err(locale.custom_model_choice_needs_value(position));
                }
                if !seen_choices.insert(choice_id.to_owned()) {
                    return Err(locale.custom_model_choice_duplicate(position, choice_id));
                }
            }
        }
        Ok(())
    }

    pub(super) fn to_capabilities(&self) -> Option<Value> {
        let mut base = self
            .original_capabilities
            .as_ref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let edited_ids: BTreeSet<&str> = self
            .descriptors
            .iter()
            .map(|d| d.id.trim())
            .filter(|id| !id.is_empty())
            .collect();
        let mut descriptors: Vec<Value> = self
            .preserved_descriptors
            .iter()
            .filter(|item| {
                item["id"]
                    .as_str()
                    .is_none_or(|id| !edited_ids.contains(id))
            })
            .cloned()
            .collect();
        descriptors.extend(self.descriptors.iter().map(|descriptor| {
            let id = descriptor.id.trim();
            let label = descriptor.label.trim();
            let mut obj = descriptor.extra_fields.clone();
            match descriptor.kind {
                Kind::Boolean => {
                    obj.insert("id".into(), json!(id));
                    obj.insert("label".into(), json!(label));
                    obj.insert("type".into(), json!("boolean"));
                    if let Some(desc) = &descriptor.description {
                        obj.insert("description".into(), json!(desc));
                    }
                    if let Some(current) = descriptor.current_boolean {
                        obj.insert("currentValue".into(), json!(current));
                    }
                    Value::Object(obj)
                }
                Kind::Select => {
                    let choice_ids: BTreeSet<&str> =
                        descriptor.choices.iter().map(|c| c.id.trim()).collect();
                    let mut options: Vec<Value> = descriptor
                        .choices
                        .iter()
                        .map(|choice| {
                            let cid = choice.id.trim();
                            let clabel = choice.label.trim();
                            let mut cobj = serde_json::Map::new();
                            cobj.insert("id".into(), json!(cid));
                            cobj.insert(
                                "label".into(),
                                json!(if clabel.is_empty() { cid } else { clabel }),
                            );
                            if let Some(desc) = &choice.description {
                                cobj.insert("description".into(), json!(desc));
                            }
                            if choice.is_default {
                                cobj.insert("isDefault".into(), json!(true));
                            }
                            Value::Object(cobj)
                        })
                        .collect();
                    for preserved in &descriptor.preserved_options {
                        if preserved["id"]
                            .as_str()
                            .is_none_or(|pid| !choice_ids.contains(pid))
                        {
                            options.push(preserved.clone());
                        }
                    }
                    let current = descriptor
                        .choices
                        .iter()
                        .find(|choice| choice.is_default)
                        .map(|choice| choice.id.trim().to_owned());
                    obj.insert("id".into(), json!(id));
                    obj.insert("label".into(), json!(label));
                    obj.insert("type".into(), json!("select"));
                    if let Some(desc) = &descriptor.description {
                        obj.insert("description".into(), json!(desc));
                    }
                    obj.insert("options".into(), Value::Array(options));
                    if let Some(current) = current {
                        obj.insert("currentValue".into(), json!(current));
                    }
                    Value::Object(obj)
                }
            }
        }));
        if descriptors.is_empty() {
            base.remove("optionDescriptors");
        } else {
            base.insert("optionDescriptors".into(), Value::Array(descriptors));
        }
        (!base.is_empty()).then_some(Value::Object(base))
    }
}

fn event(message_value: Message) -> SettingsMessage {
    message(ProviderMessage::CustomModel(message_value))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CopyCandidate {
    name: String,
    descriptors: Vec<Descriptor>,
}

impl std::fmt::Display for CopyCandidate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PresetOption {
    Preset {
        id: &'static str,
        label: &'static str,
    },
    Custom,
}

impl std::fmt::Display for PresetOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Preset { id, .. } => f.write_str(id),
            Self::Custom => f.write_str(i18n::providers().custom_model_preset_custom),
        }
    }
}

pub(super) fn view<'a>(
    provider_id: &'a str,
    driver: ProviderDriver,
    draft: &'a Draft,
    built_in_models: &[&'a ProviderModel],
    can_edit: bool,
    cs: Colors,
) -> Element<'a, SettingsMessage> {
    let locale = i18n::current();
    let t = locale.providers();
    let common = locale.common();
    let presets = presets_for(driver);
    let copy_candidates: Vec<CopyCandidate> = built_in_models
        .iter()
        .filter_map(|model| {
            let descriptors = descriptors_from_model(model, driver);
            (!descriptors.is_empty()).then(|| CopyCandidate {
                name: model.name.clone(),
                descriptors,
            })
        })
        .collect();

    let save_message = event(Message::Save(provider_id.to_owned()));

    let name_section = column![
        ui_text(t.display_name_title)
            .size(text_xs())
            .color(cs.muted),
        input(&draft.slug, &draft.name)
            .text_size(text_xs())
            .width(rem(18.0))
            .padding([5, 8])
            .on_input_maybe(can_edit.then_some(|value| event(Message::SetName(value))))
            .on_submit(save_message.clone()),
    ]
    .spacing(4);

    let options_header = row![
        ui_text(t.custom_model_options_heading)
            .size(text_xs())
            .color(cs.muted),
        Space::new().width(Fill),
        (!copy_candidates.is_empty()).then(|| {
            select(None::<CopyCandidate>, |candidate: CopyCandidate| {
                event(Message::ReplaceDescriptors(candidate.descriptors))
            })
            .placeholder(t.custom_model_copy_from)
            .options(copy_candidates)
            .disabled(!can_edit)
            .width(rem(11.0))
        }),
    ]
    .align_y(Center)
    .spacing(8);

    let mut options_body = column![options_header].spacing(6);
    if draft.descriptors.is_empty() {
        options_body = options_body.push(
            ui_text(t.custom_model_no_options)
                .size(text_xs())
                .color(cs.muted.scale_alpha(0.75)),
        );
    }

    for (index, descriptor) in draft.descriptors.iter().enumerate() {
        options_body = options_body.push(render_descriptor(
            index,
            descriptor,
            presets,
            can_edit,
            &save_message,
            cs,
        ));
    }

    let mut add_bar = row![].spacing(4).align_y(Center);
    for preset in presets {
        if draft.descriptors.iter().any(|d| d.id == preset.id) {
            continue;
        }
        let descriptor = preset.to_descriptor();
        add_bar = add_bar.push(
            style::control(
                locale.custom_model_preset_label(preset.id, preset.label),
                ButtonStyle::Quiet,
            )
            .icon(lucide::PLUS)
            .size(Size::Xs)
            .on_press_maybe(can_edit.then(|| event(Message::AddDescriptor(descriptor)))),
        );
    }
    add_bar = add_bar.push(
        style::control(t.custom_model_add_custom_option, ButtonStyle::Quiet)
            .icon(lucide::PLUS)
            .size(Size::Xs)
            .on_press_maybe(can_edit.then(|| event(Message::AddDescriptor(empty_descriptor())))),
    );
    options_body = options_body.push(add_bar);

    let mut card = column![name_section, options_body].spacing(10);
    if let Some(error) = &draft.error {
        card = card.push(ui_text(error).size(text_xs()).color(cs.danger));
    }
    card = card.push(
        row![
            style::control(common.save, ButtonStyle::Outline)
                .size(Size::Sm)
                .on_press_maybe(can_edit.then_some(save_message)),
            style::control(common.cancel, ButtonStyle::Quiet)
                .size(Size::Sm)
                .on_press(event(Message::Cancel)),
        ]
        .spacing(6)
        .align_y(Center),
    );

    container(
        container(card)
            .padding([10, 12])
            .width(Fill)
            .style(|theme| {
                let dark = theme.extended_palette().is_dark;
                let palette = tokens(theme).palette;
                container::Style {
                    background: Some(
                        palette
                            .muted
                            .scale_alpha(if dark { 0.22 } else { 0.26 })
                            .into(),
                    ),
                    border: iced::border::rounded(rem(0.5))
                        .width(1)
                        .color(palette.border.scale_alpha(if dark { 0.48 } else { 0.85 })),
                    ..Default::default()
                }
            }),
    )
    .padding(Padding::ZERO.top(4).bottom(8))
    .width(Fill)
    .into()
}

fn render_descriptor<'a>(
    index: usize,
    descriptor: &'a Descriptor,
    presets: &'static [Preset],
    can_edit: bool,
    save_message: &SettingsMessage,
    cs: Colors,
) -> Element<'a, SettingsMessage> {
    let locale = i18n::current();
    let t = locale.providers();
    let common = locale.common();
    let matched_preset = presets.iter().find(|preset| preset.id == descriptor.id);
    let selected_preset = match matched_preset {
        Some(preset) => PresetOption::Preset {
            id: preset.id,
            label: preset.label,
        },
        None => PresetOption::Custom,
    };
    let is_custom_id = matched_preset.is_none();

    let mut preset_options: Vec<PresetOption> = presets
        .iter()
        .map(|preset| PresetOption::Preset {
            id: preset.id,
            label: preset.label,
        })
        .collect();
    preset_options.push(PresetOption::Custom);

    let mut top = row![
        container(
            ui_text(locale.custom_model_option_number(index + 1))
                .size(scaled(rem(0.6875)))
                .color(cs.muted)
        )
        .width(rem(3.5)),
    ]
    .spacing(6)
    .align_y(Center);

    if !presets.is_empty() {
        top = top.push(
            select(Some(selected_preset), move |option: PresetOption| {
                let replacement = match option {
                    PresetOption::Preset { id, .. } => presets
                        .iter()
                        .find(|preset| preset.id == id)
                        .map(Preset::to_descriptor),
                    PresetOption::Custom => None,
                };
                event(Message::ApplyPreset(index, replacement))
            })
            .options(preset_options)
            .disabled(!can_edit)
            .width(rem(9.5)),
        );
    }

    if is_custom_id {
        top = top.push(
            input(t.custom_model_option_id_placeholder, &descriptor.id)
                .text_size(text_xs())
                .padding([4, 8])
                .width(rem(8.0))
                .on_input_maybe(
                    can_edit.then_some(move |value| event(Message::SetId(index, value))),
                )
                .on_submit(save_message.clone()),
        );
    }

    top = top
        .push(
            input(t.custom_model_label_placeholder, &descriptor.label)
                .text_size(text_xs())
                .padding([4, 8])
                .width(Fill)
                .on_input_maybe(
                    can_edit.then_some(move |value| event(Message::SetLabel(index, value))),
                )
                .on_submit(save_message.clone()),
        )
        .push(
            select(Some(descriptor.kind), move |kind: Kind| {
                event(Message::SetKind(index, kind))
            })
            .options([Kind::Select, Kind::Boolean])
            .disabled(!can_edit)
            .width(rem(6.0)),
        )
        .push(tooltip(
            style::icon_control(
                lucide::X,
                ButtonStyle::Quiet,
                can_edit.then(|| event(Message::RemoveDescriptor(index))),
            )
            .size(Size::IconXs),
            locale.custom_model_remove_option_tooltip(index + 1),
        ));

    let mut body = column![top].spacing(6);

    if descriptor.kind == Kind::Select {
        let mut choices_col = column![].spacing(5);
        for (choice_index, choice) in descriptor.choices.iter().enumerate() {
            choices_col = choices_col.push(
                row![
                    input(t.custom_model_choice_value_placeholder, &choice.id)
                        .text_size(text_xs())
                        .padding([4, 8])
                        .width(rem(7.0))
                        .on_input_maybe(can_edit.then_some(move |value| {
                            event(Message::SetChoiceId(index, choice_index, value))
                        }))
                        .on_submit(save_message.clone()),
                    input(t.custom_model_label_placeholder, &choice.label)
                        .text_size(text_xs())
                        .padding([4, 8])
                        .width(Fill)
                        .on_input_maybe(can_edit.then_some(move |value| {
                            event(Message::SetChoiceLabel(index, choice_index, value))
                        }))
                        .on_submit(save_message.clone()),
                    switch::switch(choice.is_default)
                        .size(switch::Size::Sm)
                        .disabled(!can_edit)
                        .on_toggle(move |checked| {
                            event(Message::SetChoiceDefault(index, choice_index, checked))
                        }),
                    ui_text(common.default_label)
                        .size(scaled(rem(0.6875)))
                        .color(cs.muted),
                    tooltip(
                        style::icon_control(
                            lucide::X,
                            ButtonStyle::Quiet,
                            can_edit.then(|| event(Message::RemoveChoice(index, choice_index))),
                        )
                        .size(Size::IconXs),
                        t.custom_model_remove_choice_tooltip,
                    ),
                ]
                .spacing(6)
                .align_y(Center),
            );
        }
        choices_col = choices_col.push(
            style::control(t.custom_model_add_choice, ButtonStyle::Quiet)
                .icon(lucide::PLUS)
                .size(Size::Xs)
                .on_press_maybe(can_edit.then(|| event(Message::AddChoice(index)))),
        );
        body = body.push(container(choices_col).padding(Padding::ZERO.left(rem(3.8))));
    }

    container(body)
        .padding([8, 10])
        .width(Fill)
        .style(|theme| {
            let dark = theme.extended_palette().is_dark;
            let palette = tokens(theme).palette;
            container::Style {
                background: Some(
                    palette
                        .background
                        .scale_alpha(if dark { 0.45 } else { 0.65 })
                        .into(),
                ),
                border: iced::border::rounded(rem(0.375))
                    .width(1)
                    .color(palette.border.scale_alpha(if dark { 0.42 } else { 0.72 })),
                ..Default::default()
            }
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_model_draft_round_trips_options_into_provider_model() {
        let mut custom = CustomModel::Slug("deepseek-r1".into());
        let mut draft = Draft::from_custom_model(&custom, ProviderDriver::Claude);
        draft.update(Message::SetName("DeepSeek R1".into()));
        draft.update(Message::AddDescriptor(CLAUDE_PRESETS[0].to_descriptor()));
        draft.update(Message::AddDescriptor(CLAUDE_PRESETS[1].to_descriptor()));
        assert!(draft.validate().is_ok());

        let capabilities = draft.to_capabilities();
        assert!(capabilities.is_some());
        custom.update(&draft.name, capabilities);

        let model = custom.to_provider_model();
        assert_eq!(model.name, "DeepSeek R1");
        assert_eq!(
            model.reasoning_efforts,
            vec!["low", "medium", "high", "xhigh", "max"]
        );
        assert_eq!(model.default_reasoning_effort.as_deref(), Some("high"));
        assert!(model.supports_fast);

        let reloaded = Draft::from_custom_model(&custom, ProviderDriver::Claude);
        assert_eq!(reloaded.name, "DeepSeek R1");
        assert_eq!(reloaded.descriptors.len(), 2);
        assert_eq!(reloaded.descriptors[0].id, "effort");
        assert_eq!(reloaded.descriptors[1].id, "fastMode");
    }

    #[test]
    fn custom_model_validation_rejects_duplicate_ids_and_empty_choices() {
        let mut draft = Draft {
            slug: "m".into(),
            name: String::new(),
            descriptors: vec![Descriptor {
                id: "effort".into(),
                label: "Reasoning".into(),
                kind: Kind::Select,
                choices: Vec::new(),
                current_boolean: None,
                description: None,
                extra_fields: serde_json::Map::new(),
                preserved_options: Vec::new(),
            }],
            original_capabilities: None,
            preserved_descriptors: Vec::new(),
            error: None,
        };
        assert!(draft.validate().is_err());

        draft.descriptors[0].choices.push(Choice {
            id: "high".into(),
            label: "High".into(),
            is_default: true,
            description: None,
        });
        assert!(draft.validate().is_ok());

        let duplicate = draft.descriptors[0].clone();
        draft.descriptors.push(duplicate);
        assert!(draft.validate().is_err());
    }

    #[test]
    fn custom_model_draft_preserves_uneditable_capabilities_and_hidden_options() {
        let original = json!({
            "supportsFast": true,
            "customMeta": { "tier": "beta" },
            "optionDescriptors": [
                {
                    "id": "contextWindow",
                    "label": "Context",
                    "type": "select",
                    "options": [{"id": "200k", "label": "200K", "isDefault": true}]
                },
                {
                    "id": "effort",
                    "label": "Reasoning",
                    "type": "select",
                    "promptInjectedValues": ["ultrathink"],
                    "options": [
                        {"id": "high", "label": "High", "isDefault": true},
                        {"id": "ultrathink", "label": "Ultrathink"}
                    ]
                }
            ]
        });
        let mut custom = CustomModel::Slug("claude-custom".into());
        custom.update("Old Name", Some(original));
        let mut draft = Draft::from_custom_model(&custom, ProviderDriver::Claude);
        draft.update(Message::SetName("New Name".into()));
        let saved = draft.to_capabilities().expect("saved capabilities");
        assert_eq!(saved["supportsFast"], json!(true));
        assert_eq!(saved["customMeta"]["tier"], json!("beta"));
        let descs = saved["optionDescriptors"].as_array().expect("descriptors");
        assert!(descs.iter().any(|d| d["id"] == "contextWindow"));
        let effort = descs
            .iter()
            .find(|d| d["id"] == "effort")
            .expect("effort descriptor");
        assert_eq!(effort["promptInjectedValues"], json!(["ultrathink"]));
        let opts = effort["options"].as_array().expect("effort options");
        assert!(opts.iter().any(|o| o["id"] == "ultrathink"));
    }
}
