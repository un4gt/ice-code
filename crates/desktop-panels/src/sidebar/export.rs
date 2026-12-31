use std::path::PathBuf;

use ice::{
    orchestration::Thread,
    provider::{ProviderCatalogs, SessionExports},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug)]
pub enum Export {
    Markdown,
    CodexCopy(Uuid),
    NativeHandoff(Uuid),
}

pub fn thread_exports(
    thread: &Thread,
    providers: Option<&ProviderCatalogs>,
    access: SessionExports,
) -> SessionExports {
    let Some(provider) = providers.and_then(|items| items.get(&thread.model.instance_id)) else {
        return SessionExports::default();
    };
    if thread.is_subagent() || thread.is_side_chat() {
        return SessionExports::default();
    }
    let supported = provider.driver.session_exports();
    SessionExports {
        markdown: access.markdown && supported.markdown,
        codex_copy: access.codex_copy && thread.can_export_codex_copy(provider),
    }
}

pub async fn markdown_path(title: &str) -> Result<Option<PathBuf>, String> {
    // Remote titles are display text, never a path on the client.
    let name: String = title
        .chars()
        .filter(|c| !c.is_control() && !r#"\/:*?"<>|"#.contains(*c))
        .take(56)
        .collect();
    let name = name.trim().trim_end_matches('.');
    let filename = if name.is_empty() {
        "ICE Code.md".to_owned()
    } else {
        format!("ICE Code - {name}.md")
    };
    let label = crate::i18n::workbench().export_markdown;
    ice_desktop_platform::blocking(move || {
        let path = rfd::FileDialog::new()
            .set_title(label)
            .add_filter("Markdown", &["md"])
            .set_file_name(filename)
            .save_file();
        Ok(path.map(|mut path| {
            if path.extension().is_none() {
                path.set_extension("md");
            }
            path
        }))
    })
    .await
}
