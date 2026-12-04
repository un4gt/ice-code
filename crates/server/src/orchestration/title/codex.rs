use std::{
    env,
    ffi::OsStr,
    fs, io,
    io::Read,
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};

use serde::Deserialize;
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    time::timeout,
};

#[cfg(unix)]
mod unix;

use crate::provider::codex::command;
#[cfg(windows)]
use crate::provider::codex::process_tree::ProcessTree;

const TIMEOUT: Duration = Duration::from_secs(90);
const MCP_LIST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_MCP_LIST_BYTES: u64 = 1024 * 1024;
const MAX_OUTPUT_BYTES: u64 = 4_096;
// Like T3, the 40-character editorial target is separate from the last-resort storage cap.
const MAX_TITLE_UTF16: usize = 120;
const TEXT_ONLY_CONFIG: &[&str] = &[
    "--config",
    "approval_policy=\"never\"",
    "--config",
    "project_doc_max_bytes=0",
    "--config",
    "web_search=\"disabled\"",
    "--config",
    "features.shell_tool=false",
    "--config",
    "features.unified_exec=false",
    "--config",
    "features.apps=false",
    "--config",
    "features.connectors=false",
    "--config",
    "features.plugins=false",
    "--config",
    "features.codex_hooks=false",
    "--config",
    "features.hooks=false",
    "--config",
    "features.browser_use=false",
    "--config",
    "features.computer_use=false",
    "--config",
    "features.view_image=false",
    "--config",
    "agents.enabled=false",
];
const SCHEMA: &str = r#"{
  "type": "object",
  "properties": { "title": { "type": "string" } },
  "required": ["title"],
  "additionalProperties": false
}"#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Output {
    title: String,
}

#[derive(Deserialize)]
struct McpServer {
    name: String,
    enabled: bool,
}

pub(super) async fn generate(
    executable: &OsStr,
    model: Option<&str>,
    prompt: &str,
) -> io::Result<String> {
    let bytes = generate_json(
        executable,
        TextRequest {
            model,
            effort: None,
            prompt,
            schema: SCHEMA,
            timeout: TIMEOUT,
            max_output: MAX_OUTPUT_BYTES,
        },
    )
    .await?;
    let Output { title } = serde_json::from_slice(&bytes).map_err(|_| invalid_title())?;
    clean_title(&title)
}

pub(super) fn clean_title(raw: &str) -> io::Result<String> {
    let decoded = serde_json::from_str::<serde_json::Value>(raw).ok();
    let raw = decoded
        .as_ref()
        .and_then(|v| v.get("title")?.as_str())
        .unwrap_or(raw);
    let line = raw.trim().lines().next().unwrap_or_default().trim();
    let line = line
        .chars()
        .next()
        .and_then(|quote| {
            if !matches!(quote, '\'' | '"' | '`') {
                return None;
            }
            let inner = line.strip_prefix(quote)?.strip_suffix(quote)?;
            (!inner.contains(quote)).then_some(inner)
        })
        .unwrap_or(line);
    let mut title: String = line
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    if title.is_empty() {
        return Err(invalid_title());
    }
    if title.encode_utf16().count() > MAX_TITLE_UTF16 {
        let mut units = 0;
        let end = title
            .char_indices()
            .find(|(_, c)| {
                units += c.len_utf16();
                units > MAX_TITLE_UTF16 - 3
            })
            .map_or(title.len(), |(i, _)| i);
        title.truncate(title[..end].trim_end().len());
        title.push_str("...");
    }
    Ok(title)
}

pub(in crate::orchestration) struct TextRequest<'a> {
    pub(in crate::orchestration) model: Option<&'a str>,
    pub(in crate::orchestration) effort: Option<&'a str>,
    pub(in crate::orchestration) prompt: &'a str,
    pub(in crate::orchestration) schema: &'a str,
    pub(in crate::orchestration) timeout: Duration,
    pub(in crate::orchestration) max_output: u64,
}

pub(in crate::orchestration) async fn generate_json(
    executable: &OsStr,
    request: TextRequest<'_>,
) -> io::Result<Vec<u8>> {
    let directory = tempfile::tempdir()?;
    let schema = directory.path().join("schema.json");
    let output = directory.path().join("title.json");
    fs::write(&schema, request.schema)?;

    // Retain provider and login settings. Disable user tools through the CLI's config
    // overrides, including names containing dots which require an inline table.
    let servers = enabled_mcp_servers(executable, directory.path()).await?;
    let mut command = command::resolve(executable).await?;
    command
        .args([
            "exec",
            "--ephemeral",
            "--ignore-rules",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
        ])
        .args(TEXT_ONLY_CONFIG);
    if !servers.is_empty() {
        let overrides = servers
            .iter()
            .map(|name| format!("{}={{enabled=false}}", serde_json::json!(name)))
            .collect::<Vec<_>>()
            .join(",");
        command
            .arg("--config")
            .arg(format!("mcp_servers={{{overrides}}}"));
    }
    command
        .arg("--output-schema")
        .arg(schema)
        .arg("--output-last-message")
        .arg(&output);
    if let Some(model) = request.model {
        command.arg("--model").arg(model);
    }
    if let Some(effort) = request.effort {
        command.arg("--config").arg(format!(
            "model_reasoning_effort={}",
            serde_json::json!(effort)
        ));
    }
    command.arg("-").stdout(Stdio::null());
    let status = run(
        &mut command,
        directory.path(),
        Some(request.prompt),
        request.timeout,
    )
    .await?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "Codex text generation exited with {status}"
        )));
    }
    read_output(&output, request.max_output)
}

async fn enabled_mcp_servers(executable: &OsStr, directory: &Path) -> io::Result<Vec<String>> {
    let listing = directory.join("mcp-servers.json");
    let mut command = command::resolve(executable).await?;
    // Plugin-only servers disappear when plugins are disabled. Listing with the same
    // overrides keeps the generated table from recreating them without a transport.
    command
        .args(["mcp", "list", "--json"])
        .args(TEXT_ONLY_CONFIG)
        .stdout(fs::File::create(&listing)?);
    let status = run(&mut command, directory, None, MCP_LIST_TIMEOUT).await?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "Codex could not read configured MCP servers ({status})"
        )));
    }
    let servers: Vec<McpServer> =
        serde_json::from_slice(&read_output(&listing, MAX_MCP_LIST_BYTES)?)?;
    Ok(servers
        .into_iter()
        .filter(|server| server.enabled)
        .map(|server| server.name)
        .collect())
}

async fn run(
    command: &mut Command,
    directory: &Path,
    input: Option<&str>,
    time_limit: Duration,
) -> io::Result<ExitStatus> {
    if let Some(home) = env::var_os("CODEX_HOME").filter(|home| !home.is_empty()) {
        command.env("CODEX_HOME", std::path::absolute(home)?);
    }
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .current_dir(directory)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    #[cfg(windows)]
    let process_tree = match ProcessTree::attach(&child) {
        Ok(tree) => tree,
        Err(error) => {
            stop(&mut child).await;
            return Err(error);
        }
    };
    #[cfg(unix)]
    let mut process_group = unix::ProcessGroup::new(&child);
    let result = timeout(time_limit, async {
        if let Some(input) = input {
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| io::Error::other("Codex input pipe is unavailable"))?;
            stdin.write_all(input.as_bytes()).await?;
        }
        child.wait().await
    })
    .await;
    // A .cmd launcher can leave a descendant running after the shell exits.
    #[cfg(windows)]
    drop(process_tree);
    #[cfg(unix)]
    {
        if matches!(result, Ok(Ok(_))) {
            process_group.disarm();
        }
        drop(process_group);
    }
    match result {
        Ok(Ok(status)) => Ok(status),
        Ok(Err(error)) => {
            stop(&mut child).await;
            Err(error)
        }
        Err(_) => {
            stop(&mut child).await;
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Codex text generation timed out",
            ))
        }
    }
}

fn read_output(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Codex returned too much text",
        ));
    }
    Ok(bytes)
}

async fn stop(child: &mut Child) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

fn invalid_title() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Codex returned an invalid title",
    )
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;

    #[test]
    fn generated_title_uses_one_line_and_truncates_safely() -> io::Result<()> {
        assert_eq!(
            clean_title("  \"模型用量统计\"\n说明：这段不能作为标题。")?,
            "模型用量统计"
        );
        assert_eq!(
            clean_title(r#"{"title":"修复输入框布局"}"#)?,
            "修复输入框布局"
        );
        let prefix = "界".repeat(116);
        assert_eq!(
            clean_title(&format!("{prefix}🚀更多内容"))?,
            format!("{prefix}...")
        );
        assert!(clean_title("  ").is_err());
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn command_script_reads_stdin_in_the_scratch_directory() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let executable = directory.path().join("mock codex.cmd");
        fs::write(
            &executable,
            concat!(
                "@echo off\r\n",
                "if \"%~1\"==\"mcp\" goto check_listing_config\r\n",
                "set /p \"request=\"\r\n",
                "if not \"%request%\"==\"Test request\" exit /b 1\r\n",
                "if not exist schema.json exit /b 2\r\n",
                ">title.json echo {\"title\":\"Test title\"}\r\n",
                "exit /b 0\r\n",
                ":check_listing_config\r\n",
                "if \"%~1\"==\"features.plugins=false\" goto list\r\n",
                "if \"%~1\"==\"\" exit /b 3\r\n",
                "shift\r\n",
                "goto check_listing_config\r\n",
                ":list\r\n",
                "echo [{\"name\":\"test.helper\",\"enabled\":true}]\r\n",
            ),
        )?;
        let title = generate(
            executable.as_os_str(),
            Some("test-model"),
            "Test request\r\n",
        )
        .await?;
        assert_eq!(title, "Test title");
        Ok(())
    }
}
