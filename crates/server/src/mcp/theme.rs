use std::io;

use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::{
    environment::{Appearance, BUILT_IN_THEMES, ThemeFile},
    orchestration::timestamp,
};

use super::tools::{self, Context, Error, Result};

const GUIDE: &str = "Set a theme's appearance to light or dark. Use canvas and accent for base colors. +    Palette overrides belong in colors or variants.light and variants.dark. Common roles are canvas, chrome, surface, +    surfaceRaised, text, textMuted, border, input, accent, accentForeground, focus, sidebar, sidebarForeground, +    sidebarBorder, sidebarRowSelected, error, codeBackground, terminalBackground and terminalForeground. +    Web styles may use css. Existing styles can be restored by selecting t3-code.";

pub(super) fn definitions() -> Vec<Value> {
    let field = json!({"type":"string"});
    vec![
        tools::local_definition(
            "ice_theme_read",
            "Read built-in and published themes and the current selection.",
            json!({"themeId":field}),
            &[],
            true,
        ),
        tools::local_definition(
            "ice_theme_set",
            "Publish or select an environment theme, or change light/dark appearance.",
            json!({"themeId":field,"appearance":{"enum":["light","dark","system"]},"theme":{"type":"object",
                "properties":{"version":{"const":1},"name":field,"appearance":{"enum":["light","dark"]},"canvas":field,
                    "accent":field,"colors":{"type":"object"},"variants":{"type":"object"},"css":field},
                "required":["name","appearance"]}}),
            &[],
            false,
        ),
    ]
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    theme_id: Option<String>,
    theme: Option<ThemeFile>,
    appearance: Option<Appearance>,
}

pub(super) fn call(context: &Context<'_>, name: &str, args: Value) -> Result<Value> {
    let input: Input = tools::decode(args)?;
    let id = input.theme_id.as_deref().map(theme_id).transpose()?;
    let directory = context.service.userdata().join("themes");
    if name == "ice_theme_read" {
        return Ok(context.service.read(|workspace| -> io::Result<_>{
            let themes=&workspace.themes;
            let published=themes.published.iter().map(|(id,file)|json!({"id":id,"name":file.name,
                "hasCss":file.css.as_ref().is_some_and(|css|!css.is_empty()),"hasBackground":false})).collect::<Vec<_>>();
            let built_in: Vec<_> = BUILT_IN_THEMES.iter().map(|(id, _)| *id).collect();
            let mut result=json!({"current":themes.default_theme,"builtIn":built_in,"published":published,"themesDir":directory,"guide":GUIDE});
            if let Some(id)=id {
                let file=themes.published.get(id).ok_or_else(||io::Error::new(io::ErrorKind::NotFound,"The published theme was not found."))?;
                result["theme"]=json!(file);
            }
            Ok(result)
        })??);
    }
    context.can_write_environment()?;
    if (id.is_none() && input.appearance.is_none()) || (input.theme.is_some() && id.is_none()) {
        return Err(Error::invalid(
            "Give themeId, appearance, or both. theme needs a themeId.",
        ));
    }
    if let Some(file) = &input.theme {
        if id.is_some_and(|id| BUILT_IN_THEMES.iter().any(|(built_in, _)| *built_in == id)) {
            return Err(Error::invalid("Choose an ID other than a built-in theme."));
        }
        validate(file)?;
    }
    let published = input.theme.is_some();
    context.service.update_themes(|workspace, themes| {
        context.active_caller(workspace)?;
        if let Some(id) = id {
            if let Some(file) = input.theme {
                std::fs::create_dir_all(&directory)?;
                let mut data = tempfile::NamedTempFile::new_in(&directory)?;
                serde_json::to_writer_pretty(data.as_file_mut(), &file)?;
                data.as_file().sync_all()?;
                data.persist(directory.join(format!("{id}.json")))
                    .map_err(|error| error.error)?;
                themes.published.insert(id.to_owned(), file);
            } else if !BUILT_IN_THEMES.iter().any(|(built_in, _)| *built_in == id)
                && !themes.published.contains_key(id)
            {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "The theme was not found.",
                ));
            }
            themes.default_theme = id.to_owned();
            themes.default_theme_set_at = timestamp();
        }
        if let Some(appearance) = input.appearance {
            themes.default_appearance = Some(appearance);
            themes.default_appearance_set_at = timestamp();
        }
        Ok(())
    })?;
    let mut result = json!({"published":published});
    if let Some(id) = id {
        result["themeId"] = json!(id);
    }
    if let Some(appearance) = input.appearance {
        result["appearance"] = json!(appearance);
    }
    Ok(result)
}

fn theme_id(id: &str) -> Result<&str> {
    if id.is_empty()
        || id.len() > 48
        || id.starts_with('-')
        || matches!(id, "system" | "light" | "dark")
        || !id
            .bytes()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
    {
        return Err(Error::invalid("Invalid themeId."));
    }
    Ok(id)
}

fn validate(file: &ThemeFile) -> Result<()> {
    tools::text(&file.name, "theme name", 48)?;
    if file.version.is_some_and(|version| version != 1) || file.appearance == Appearance::System {
        return Err(Error::invalid(
            "A theme needs version 1 and light or dark appearance.",
        ));
    }
    for (name, value) in file
        .colors
        .iter()
        .chain(file.variants.values().flat_map(|colors| colors.iter()))
    {
        if name.is_empty()
            || !name.as_bytes()[0].is_ascii_alphabetic()
            || name.len() > 64
            || !name.bytes().all(|ch| ch.is_ascii_alphanumeric())
        {
            return Err(Error::invalid("Invalid theme color role."));
        }
        tools::text(value, "color", 64)?;
    }
    if file
        .variants
        .keys()
        .any(|mode| !matches!(mode.as_str(), "light" | "dark"))
    {
        return Err(Error::invalid("Theme variants must be light or dark."));
    }
    for value in [file.canvas.as_deref(), file.accent.as_deref()]
        .into_iter()
        .flatten()
    {
        if !value
            .strip_prefix('#')
            .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|ch| ch.is_ascii_hexdigit()))
        {
            return Err(Error::invalid(
                "canvas and accent need six-digit hex colors.",
            ));
        }
    }
    if let Some(css) = &file.css {
        let lower = css.to_ascii_lowercase();
        let css_urls = lower.split("url(").skip(1).all(|part| {
            let target = part.trim_start().trim_start_matches(['"', '\'']);
            target.starts_with("data:") || target.starts_with('#')
        });
        if css.encode_utf16().count() > 100_000
            || !css_urls
            || lower.contains("@import")
            || lower.contains("image-set(")
            || lower.contains('\\')
            || lower.contains("/*")
            || lower.contains("</style")
        {
            return Err(Error::invalid("Theme CSS cannot load remote resources."));
        }
    }
    Ok(())
}
