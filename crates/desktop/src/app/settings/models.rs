use std::fmt;

use crate::app::i18n::Locale;
use ice_code_server::local::ProviderCatalogs;
use t3coder_core::orchestration::{ModelSelection, PermissionMode};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ModelOption {
    pub(super) selection: ModelSelection,
    label: String,
}

impl ModelOption {
    pub(super) fn available(catalogs: Option<&ProviderCatalogs>) -> Vec<Self> {
        catalogs
            .into_iter()
            .flat_map(|catalogs| catalogs.values())
            .filter(|catalog| catalog.available)
            .flat_map(|catalog| {
                catalog.models.iter().map(|model| Self {
                    selection: ModelSelection {
                        instance_id: catalog.instance_id.clone(),
                        model: model.slug.clone(),
                    },
                    label: format!("{} · {}", catalog.display_name, model.name),
                })
            })
            .collect()
    }

    pub(super) fn selected(options: &[Self], selection: &ModelSelection) -> Self {
        options
            .iter()
            .find(|option| option.selection == *selection)
            .cloned()
            .unwrap_or_else(|| Self {
                selection: selection.clone(),
                label: format!("{} · {}", selection.instance_id, selection.model),
            })
    }
}

impl fmt::Display for ModelOption {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.label)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PermissionOption(pub(super) PermissionMode);

impl PermissionOption {
    pub(super) const fn label(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self.0 {
            PermissionMode::Supervised => t.permission_supervised,
            PermissionMode::AutoAcceptEdits => t.permission_auto_accept,
            PermissionMode::Auto => t.permission_auto,
            PermissionMode::FullAccess => t.permission_full_access,
        }
    }
}

impl fmt::Display for PermissionOption {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label(Locale::En))
    }
}
