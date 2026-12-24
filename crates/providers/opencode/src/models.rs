use std::{collections::HashMap, io};

use ice::orchestration::{FastServiceTier, ModelSpeed, ProviderModel};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, PartialEq, Eq, Serialize)]
pub(super) struct ModelRef {
    #[serde(rename = "providerID")]
    provider_id: String,
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) variant: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct ModelInfo {
    #[serde(flatten)]
    reference: ModelRef,
    name: String,
    pub(super) enabled: bool,
    variants: Vec<Variant>,
    limit: Option<Limit>,
    #[serde(default)]
    experimental: Experimental,
}

#[derive(Deserialize)]
struct Limit {
    input: Option<u64>,
    context: Option<u64>,
}

#[derive(Default, Deserialize)]
struct Experimental {
    speed: Option<Speed>,
}

#[derive(Deserialize)]
struct Speed {
    base: String,
    id: String,
    faster: bool,
}

impl ModelInfo {
    fn fast_speed(&self) -> Option<&Speed> {
        self.experimental
            .speed
            .as_ref()
            .filter(|s| s.faster && matches!(s.id.as_str(), "fast" | "priority"))
    }
}

#[derive(Deserialize)]
struct Variant {
    id: String,
}

impl ModelRef {
    pub(super) fn parse(slug: &str, effort: Option<&str>) -> io::Result<Self> {
        let (provider_id, model) = slug.split_once('/').ok_or_else(invalid_model)?;
        let (id, variant) = model
            .split_once('#')
            .map_or((model, None), |(id, variant)| (id, Some(variant)));
        let variant = effort.or(variant);
        if provider_id.trim().is_empty()
            || provider_id.contains('#')
            || id.trim().is_empty()
            || variant.is_some_and(|variant| variant.trim().is_empty() || variant.contains('#'))
        {
            return Err(invalid_model());
        }
        Ok(Self {
            provider_id: provider_id.into(),
            id: id.into(),
            variant: variant.map(str::to_owned),
        })
    }

    pub(super) fn is_other_model_in_same_provider(&self, other: &Self) -> bool {
        self.provider_id == other.provider_id && self.id != other.id
    }

    pub(super) fn slug(&self) -> String {
        format!("{}/{}", self.provider_id, self.id)
    }
}

fn invalid_model() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Use an OpenCode model reference of the form provider/model",
    )
}

// Index only the Fast choice Ice offers. Other speeds and ordinary variants stay selectable
// by their native IDs, including when the corresponding base model has been disabled.
pub(super) struct Models {
    entries: Vec<ModelInfo>,
    by_slug: HashMap<String, usize>,
    fast_by_base: HashMap<String, usize>,
}

impl Models {
    pub(super) fn window(&self, model: &ModelRef) -> Option<u64> {
        let index = self.by_slug.get(&model.slug())?;
        let limit = self.entries[*index].limit.as_ref()?;
        limit
            .input
            .filter(|n| *n > 0)
            .or_else(|| limit.context.filter(|n| *n > 0))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn new(entries: Vec<ModelInfo>) -> Self {
        let by_slug: HashMap<_, _> = entries
            .iter()
            .enumerate()
            .map(|(i, m)| (m.reference.slug(), i))
            .collect();
        let mut fast_by_base = HashMap::new();
        for (i, model) in entries.iter().enumerate() {
            let Some(speed) = model.fast_speed() else {
                continue;
            };
            let base = format!("{}/{}", model.reference.provider_id, speed.base);
            if by_slug.contains_key(&base) {
                // A provider may advertise both "priority" and "fast".
                if speed.id == "fast" {
                    fast_by_base.insert(base, i);
                } else {
                    fast_by_base.entry(base).or_insert(i);
                }
            }
        }
        Self {
            entries,
            by_slug,
            fast_by_base,
        }
    }

    pub(super) fn catalog(&self, default: Option<&ModelRef>) -> Vec<ProviderModel> {
        let default = default.map(|m| m.slug());
        let aliases: std::collections::HashSet<_> = self.fast_by_base.values().copied().collect();
        self.entries
            .iter()
            .enumerate()
            .filter(|(index, _)| !aliases.contains(index))
            .map(|(_, model)| {
                let slug = model.reference.slug();
                let fast_service_tier = self.fast_by_base.get(&slug).and_then(|&index| {
                    let fast = &self.entries[index];
                    let fast_slug = fast.reference.slug();
                    Some(FastServiceTier {
                        id: fast.fast_speed()?.id.clone(),
                        is_default: default.as_ref() == Some(&fast_slug),
                        model_slug: Some(fast_slug),
                    })
                });
                ProviderModel {
                    is_default: default.as_ref() == Some(&slug)
                        || fast_service_tier.as_ref().is_some_and(|t| t.is_default),
                    slug,
                    name: model.name.clone(),
                    reasoning_efforts: model.variants.iter().map(|v| v.id.clone()).collect(),
                    default_reasoning_effort: None,
                    supports_fast: fast_service_tier.is_some(),
                    fast_service_tier,
                }
            })
            .collect()
    }

    pub(super) fn set_speed(&self, model: &mut ModelRef, speed: ModelSpeed) -> io::Result<()> {
        let slug = model.slug();
        let selected = self.by_slug.get(&slug).map(|&i| &self.entries[i]);
        let base = selected
            .and_then(ModelInfo::fast_speed)
            .map(|s| format!("{}/{}", model.provider_id, s.base));
        let target = match speed {
            ModelSpeed::Standard => {
                let Some(base) = base else {
                    return Ok(());
                };
                self.by_slug.get(&base)
            }
            ModelSpeed::Fast => self.fast_by_base.get(base.as_ref().unwrap_or(&slug)),
        }
        .ok_or_else(|| {
            super::invalid(match speed {
                ModelSpeed::Standard => "OpenCode did not list the base model for this Fast variant. Refresh models or choose a standard model.",
                ModelSpeed::Fast => "OpenCode did not list a Fast variant for this model. Turn off Fast or choose another model.",
            })
        })?;
        self.entries[*target].select(model)
    }

    pub(super) fn inherit_default(
        &self,
        model: &mut ModelRef,
        default: &ModelRef,
    ) -> io::Result<()> {
        if let Some(&index) = self.fast_by_base.get(&model.slug()) {
            let fast = &self.entries[index];
            if fast.reference.id == default.id {
                fast.select(model)?;
            }
        }
        Ok(())
    }
}

impl ModelInfo {
    fn select(&self, model: &mut ModelRef) -> io::Result<()> {
        if model
            .variant
            .as_ref()
            .is_some_and(|effort| !self.variants.iter().any(|v| v.id == *effort))
        {
            return Err(super::invalid(
                "The selected OpenCode speed does not offer this reasoning variant",
            ));
        }
        model.id.clone_from(&self.reference.id);
        Ok(())
    }
}
