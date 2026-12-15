use super::tools::{Context, Error, Result};
use crate::local::visualization;
use ice::orchestration::PermissionMode;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
use uuid::Uuid;
mod html;

pub(super) async fn call(context: &Context<'_>, name: &str, args: Value) -> Result<Value> {
    let full = context.caller.options.permissions == Some(PermissionMode::FullAccess);
    let thread = context.caller.thread_id.clone();
    let service = context.service.clone();
    if name.starts_with("html_") {
        let input = args.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            let source = source(&input, full)?;
            let base = input["path"].as_str().and_then(|p| Path::new(p).parent());
            html::prepare(&source, base, full)
        })
        .await
        .map_err(std::io::Error::other)??;
        let html::Prepared {
            html: source,
            missing,
        } = prepared;
        if name == "html_preview" {
            let width = args["width"].as_i64().unwrap_or(728);
            if !(240..=1600).contains(&width) {
                return Err(Error::invalid("width must be 240 through 1600"));
            }
            let dark = args["appearance"] == "dark";
            let mut result = ice_code_mcp::html_osr::preview(&source, width as u32, dark)
                .await
                .map_err(|e| Error::code("preview_unavailable", e.to_string()))?;
            if let Some(entries) = result["missingImages"].as_array_mut() {
                for path in missing {
                    if !entries.iter().any(|v| v == &path) {
                        entries.push(Value::String(path));
                    }
                }
            }
            return Ok(result);
        }
        if !missing.is_empty() {
            return Err(Error::invalid(format!(
                "Missing local images: {}",
                missing.join(", ")
            )));
        }
        let height = args["height"].as_i64().unwrap_or(80).clamp(80, 2000);
        let title = args["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("HTML")
            .chars()
            .take(200)
            .collect::<String>();
        let heights = ice_code_mcp::html_osr::measure(&source).await;
        let id = Uuid::new_v4();
        let name = format!("ice-render-{id}.html");
        let root = visualization::published_directory(service.userdata(), &thread);
        fs::create_dir_all(&root)?;
        let mut file = tempfile::NamedTempFile::new_in(&root)?;
        file.write_all(source.as_bytes())?;
        file.as_file().sync_all()?;
        let path = file
            .into_temp_path()
            .persist_noclobber(root.join(&name))
            .map_err(|e| e.error);
        path?;
        let mut reference = json!({"title":title,"height":height});
        if let Some(heights) = heights {
            reference["heights"] = json!(heights);
        }
        reference["path"] = json!(name);
        let marker = format!(
            "{}{}{}",
            visualization::PREFIX,
            reference,
            visualization::END
        );
        if let Err(e) = service.edit(|ws| {
            context.active_caller(ws)?;
            let run = ws
                .thread_mut(&thread)?
                .runs
                .last_mut()
                .ok_or_else(|| std::io::Error::other("Run ended"))?;
            run.update_reply(format!("ice-render-{id}"), &marker, true);
            Ok(())
        }) {
            let _ = fs::remove_file(root.join(name));
            return Err(e.into());
        }
        if let Some(fields) = reference.as_object_mut() {
            fields.remove("path");
        }
        reference["attachmentId"] = json!(id);
        return Ok(
            json!({"htmlRender":reference,"message":"Shown above your reply. Do not restate the page."}),
        );
    }
    let name = name.to_string();
    tokio::task::spawn_blocking(move || {
        service.previews.call(
            &thread,
            &name,
            &args,
            &ice_code_mcp::preview::screenshot_directory(service.userdata()),
            full,
        )
    })
    .await
    .map_err(std::io::Error::other)?
}

fn source(args: &Value, full: bool) -> Result<String> {
    match (args["html"].as_str(), args["path"].as_str()) {
        (Some(html), None) => Ok(html.into()),
        (None, Some(_)) if !full => Err(Error::denied("Reading an HTML path requires full access")),
        (None, Some(path)) => {
            let path = Path::new(path);
            if !path.is_absolute()
                || !html::local_file(path)
                || !path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm")
                })
                || !path.is_file()
            {
                return Err(Error::invalid("Expected an absolute regular HTML file"));
            }
            let mut text = String::new();
            let resolved = path.canonicalize()?;
            if !html::local_file(&resolved) {
                return Err(Error::invalid("Expected a local HTML file"));
            }
            fs::File::open(resolved)?
                .take(html::MAX_PAGE as u64 + 1)
                .read_to_string(&mut text)?;
            let start = text
                .trim_start()
                .chars()
                .take(16)
                .collect::<String>()
                .to_ascii_lowercase();
            if text.len() > html::MAX_PAGE
                || !["<!doctype html", "<html>", "<html "]
                    .iter()
                    .any(|s| start.starts_with(s))
            {
                return Err(Error::invalid("Expected an HTML document up to 25 MiB"));
            }
            Ok(text)
        }
        _ => Err(Error::invalid("Pass exactly one of html or path")),
    }
}
