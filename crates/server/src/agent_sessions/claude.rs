use std::{
    env, io,
    path::{Path, PathBuf},
};

use ice::runtime::resolve_path;
use uuid::Uuid;

use super::{
    Candidate, History, ProviderInstanceConfig, Source,
    jsonl::{self, Conversation, Transcript, invalid},
};

mod subagent;
pub(crate) use subagent::subagent;

fn projects(config: &ProviderInstanceConfig) -> io::Result<PathBuf> {
    let settings = config.resolved_instance_settings()?;
    let directory = |name: &str| -> io::Result<Option<PathBuf>> {
        let selected = settings.environment.iter().find(|v| {
            if cfg!(windows) {
                v.name.eq_ignore_ascii_case(name)
            } else {
                v.name == name
            }
        });
        let value = if let Some(var) = selected {
            if let Some(secret) = &var.secret {
                env::var_os(&secret.reference)
                    .ok_or_else(|| invalid("Missing Claude environment reference"))?
            } else {
                var.value.clone().into()
            }
        } else {
            env::var_os(name).unwrap_or_default()
        };
        Ok((!value.is_empty()).then(|| PathBuf::from(value)))
    };
    // Match the instance-specific override used by the sidecar before looking
    // at the inherited environment. Do not combine multiple Claude homes.
    let home = if !settings.claude.home_path.trim().is_empty() {
        resolve_path(Path::new(&settings.claude.home_path))?
    } else if let Some(dir) = directory("CLAUDE_CONFIG_DIR")? {
        resolve_path(&dir)?
    } else {
        directory(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?
            .or_else(env::home_dir)
            .ok_or_else(|| invalid("Cannot locate the Claude home directory"))?
            .join(".claude")
    };
    Ok(home.join("projects"))
}

fn project_name(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

pub(super) async fn scan(
    ctx: &Source<'_>,
    roots: &[PathBuf],
) -> io::Result<Vec<(PathBuf, Candidate)>> {
    let directory = projects(ctx.config)?;
    let roots = roots.to_vec();
    tokio::task::spawn_blocking(move || {
        let preferred = roots
            .iter()
            .map(|path| project_name(path))
            .collect::<Vec<_>>();
        let paths = jsonl::files(&directory, &preferred, false, None)?;
        Ok(jsonl::scan(paths, |file| parse(file, &roots)))
    })
    .await
    .map_err(io::Error::other)?
}

pub(super) async fn read(ctx: &Source<'_>, id: &str) -> io::Result<History> {
    let id = Uuid::parse_str(id).map_err(|_| invalid("Invalid Claude session ID"))?;
    let directory = projects(ctx.config)?;
    let root = ctx.root.to_owned();
    tokio::task::spawn_blocking(move || {
        let files = jsonl::files(
            &directory,
            &[project_name(&root)],
            false,
            Some(&format!("{id}.jsonl")),
        )?;
        let [path] = files.as_slice() else {
            return Err(invalid(
                "Claude session is missing or ambiguous. Scan again.",
            ));
        };
        let (_, history, _) = parse(&Transcript::open(path.clone())?, &[root])?;
        Ok(history)
    })
    .await
    .map_err(io::Error::other)?
}

fn parse(file: &Transcript, roots: &[PathBuf]) -> io::Result<(PathBuf, History, Option<String>)> {
    let id = file
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| invalid("Invalid Claude session filename"))?;
    let mut conversation = Conversation::default();
    let mut model = None;
    let mut custom_title = None;
    let mut ai_title = None;
    let mut cwd = None;
    let mut previous_path = None;
    let mut synthetic = false;
    let mut has_reply = false;
    file.records(|record| {
        let attachment = &record["attachment"];
        if record["isSidechain"] == true
            || record["isMeta"] == true
            || record["isCompactSummary"] == true
            || attachment["isMeta"] == true
        {
            return Ok(());
        }
        if let Some(path) = record["cwd"].as_str()
            && previous_path.as_deref() != Some(path)
        {
            let checkout = jsonl::checkout(path, roots)?;
            if cwd.as_ref().is_some_and(|current| current != &checkout) {
                return Err(invalid("Claude session spans multiple checkouts"));
            }
            previous_path = Some(path.to_owned());
            cwd = Some(checkout);
        }
        if let Some(session_id) = record["sessionId"].as_str()
            && Uuid::parse_str(session_id).ok() != Some(id)
        {
            return Err(invalid("Claude session ID changed. Scan again."));
        }
        if let Some(title) = record["customTitle"].as_str() {
            custom_title = (!title.trim().is_empty()).then(|| title.to_owned());
        }
        if let Some(title) = record["aiTitle"].as_str() {
            ai_title = Some(title.to_owned());
        }
        let message = &record["message"];
        let (user, content) = match record["type"].as_str() {
            Some("user") => (true, &message["content"]),
            Some("assistant") => {
                if let Some(name) = message["model"].as_str() {
                    if name == "<synthetic>" {
                        synthetic = true;
                        return Ok(());
                    }
                    model = Some(name.to_owned());
                }
                (false, &message["content"])
            }
            Some("attachment")
                if attachment["type"] == "queued_command"
                    && attachment["commandMode"] == "prompt" =>
            {
                (true, &attachment["prompt"])
            }
            _ => return Ok(()),
        };
        let mut text = jsonl::text(content);
        if user {
            text = user_text(text);
        } else if !text.trim().is_empty() {
            has_reply = true;
        }
        conversation.push(user, text, jsonl::timestamp(&record, &file.updated_at));
        Ok(())
    })?;
    if (synthetic && !has_reply)
        || custom_title.as_deref() == Some("T3 Code (background compaction)")
    {
        return Err(invalid("Claude session has no resumable project history"));
    }
    Ok((
        cwd.ok_or_else(|| invalid("Claude session has no project directory"))?,
        conversation.finish(id.to_string(), model)?,
        custom_title.or(ai_title),
    ))
}

// Claude persists CLI events as user messages, including tool output and
// queued prompts. A quoted envelope with a question after it is still visible.
fn user_text(text: String) -> String {
    let trimmed = text.trim();
    if trimmed.starts_with("<task-notification>")
        || matches!(
            trimmed,
            "[Request interrupted by user]" | "[Request interrupted by user for tool use]"
        )
    {
        return String::new();
    }
    if let Some(input) = trimmed
        .strip_prefix("<bash-input>")
        .and_then(|s| s.strip_suffix("</bash-input>"))
    {
        return format!("!{input}");
    }
    let mut rest = trimmed;
    let mut command = None;
    let mut args = "";
    while let Some((tag, body)) = rest.strip_prefix('<').and_then(|s| s.split_once('>')) {
        if !matches!(
            tag,
            "local-command-caveat"
                | "local-command-stdout"
                | "local-command-stderr"
                | "bash-stdout"
                | "bash-stderr"
                | "command-name"
                | "command-message"
                | "command-args"
        ) {
            break;
        }
        let Some((value, tail)) = body.split_once(&format!("</{tag}>")) else {
            break;
        };
        match tag {
            "command-name" => command = Some(value.trim()),
            "command-message" if command.is_none() => command = Some(value.trim()),
            "command-args" => args = value.trim(),
            _ => {}
        }
        rest = tail.trim_start();
    }
    if !rest.is_empty() {
        return text;
    }
    command
        .map(|name| {
            format!("/{} {args}", name.trim_start_matches('/'))
                .trim_end()
                .to_owned()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::fs;

    #[test]
    fn imports_main_claude_messages_only_and_rechecks_project_and_id() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = ice::workspace::open_directory(temp.path(), temp.path(), false)?;
        let project = root.join("projects/example");
        fs::create_dir_all(&project)?;
        let id = Uuid::new_v4();
        let path = project.join(format!("{id}.jsonl"));
        let records = [
            json!({"type":"user","sessionId":id,"cwd":root,"timestamp":"2026-01-01T00:00:00Z",
                "message":{"content":[{"type":"image","data":"hidden"},{"type":"text","text":"hello"}]}}),
            json!({"type":"assistant","isSidechain":true,"message":{"content":"subagent"}}),
            json!({"type":"user","isCompactSummary":true,"message":{"content":"summary"}}),
            json!({"type":"assistant","message":{"model":"claude-test","content":[
                {"type":"thinking","text":"hidden"},{"type":"text","text":"world"}]}}),
            json!({"type":"attachment","attachment":{"type":"queued_command","commandMode":"prompt","prompt":"follow-up"}}),
            json!({"type":"attachment","attachment":{"type":"queued_command","commandMode":"prompt","prompt":"private","isMeta":true}}),
            json!({"type":"user","message":{"content":"<bash-stdout>hidden</bash-stdout>"}}),
            json!({"type":"custom-title","customTitle":"Saved title"}),
        ];
        let body = records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, &body)?;
        let paths = jsonl::files(&root.join("projects"), &[project_name(&root)], false, None)?;
        let roots = [project.clone(), root.clone()];
        let candidates = jsonl::scan(paths, |file| parse(file, &roots));
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].0, root);
        assert_eq!(candidates[0].1.title, "Saved title");
        let file = Transcript::open(fs::canonicalize(&path)?)?;
        let (_, history, _) = parse(&file, &roots)?;
        assert_eq!(history.native_id, id.to_string());
        assert_eq!(history.model.as_deref(), Some("claude-test"));
        assert_eq!(history.turns.len(), 2);
        assert_eq!(history.turns[0].prompt, "hello");
        assert_eq!(history.turns[0].response, "world");
        assert_eq!(history.turns[1].prompt, "follow-up");
        assert!(parse(&file, &[project]).is_err());
        fs::write(
            &path,
            body.replace(&id.to_string(), &Uuid::new_v4().to_string()),
        )?;
        assert!(parse(&Transcript::open(fs::canonicalize(path)?)?, &roots).is_err());
        Ok(())
    }
}
