use std::{env, ffi::OsStr, fs, io, io::Read, path::Path, process::Stdio, time::Duration};

use serde::Deserialize;
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    time::timeout,
};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

const TIMEOUT: Duration = Duration::from_secs(90);
const MAX_OUTPUT_BYTES: u64 = 4_096;
const MAX_TITLE_CHARS: usize = 72;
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

pub(super) async fn generate(
    executable: &OsStr,
    model: Option<&str>,
    prompt: &str,
) -> io::Result<String> {
    let directory = tempfile::tempdir()?;
    let schema = directory.path().join("schema.json");
    let output = directory.path().join("title.json");
    fs::write(&schema, SCHEMA)?;

    let program = Path::new(executable);
    // A configured relative path is relative to the server, before switching to the scratch directory.
    let program = if program.components().count() > 1 {
        std::path::absolute(program)?
    } else {
        program.to_owned()
    };
    let child = spawn(&program, model, directory.path(), &schema, &output);
    #[cfg(windows)]
    let child = match child {
        Err(error)
            if error.kind() == io::ErrorKind::NotFound && executable == OsStr::new("codex") =>
        {
            spawn(
                Path::new("codex.cmd"),
                model,
                directory.path(),
                &schema,
                &output,
            )
        }
        result => result,
    };
    let mut child = child?;
    #[cfg(windows)]
    let process_tree = match windows::ProcessTree::attach(&child) {
        Ok(tree) => tree,
        Err(error) => {
            stop(&mut child).await;
            return Err(error);
        }
    };
    #[cfg(unix)]
    let mut process_group = unix::ProcessGroup::new(&child);
    let mut stdin = child.stdin.take().expect("configured piped stdin");
    let result = timeout(TIMEOUT, async {
        stdin.write_all(prompt.as_bytes()).await?;
        drop(stdin);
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
    let status = match result {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => {
            stop(&mut child).await;
            return Err(error);
        }
        Err(_) => {
            stop(&mut child).await;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Codex title generation timed out",
            ));
        }
    };
    if !status.success() {
        return Err(io::Error::other(format!(
            "Codex title generation exited with {status}"
        )));
    }

    let mut bytes = Vec::new();
    fs::File::open(output)
        .and_then(|file| file.take(MAX_OUTPUT_BYTES + 1).read_to_end(&mut bytes))?;
    if bytes.len() as u64 > MAX_OUTPUT_BYTES {
        return Err(invalid_title());
    }
    let Output { title } = serde_json::from_slice(&bytes).map_err(|_| invalid_title())?;
    let title: String = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();
    let title = title.trim();
    if title.is_empty() {
        return Err(invalid_title());
    }
    Ok(title.to_owned())
}

fn spawn(
    program: &Path,
    model: Option<&str>,
    directory: &Path,
    schema: &Path,
    output: &Path,
) -> io::Result<Child> {
    let mut command = Command::new(program);
    // Codex keeps its existing login through CODEX_HOME. Skip user config and rules so
    // their tools and hooks do not run during this text-only task.
    command
        .args([
            "exec",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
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
            "features.plugins=false",
            "--config",
            "features.hooks=false",
            "--config",
            "features.browser_use=false",
            "--config",
            "features.computer_use=false",
            "--config",
            "features.view_image=false",
            "--config",
            "features.multi_agent=false",
            "--config",
            "features.multi_agent_v2=false",
        ])
        .arg("--output-schema")
        .arg(schema)
        .arg("--output-last-message")
        .arg(output);
    if let Some(model) = model {
        command.arg("--model").arg(model);
    }
    if let Some(home) = env::var_os("CODEX_HOME").filter(|home| !home.is_empty()) {
        command.env("CODEX_HOME", std::path::absolute(home)?);
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    #[cfg(unix)]
    command.process_group(0);
    command
        .arg("-")
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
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
                "set /p \"request=\"\r\n",
                "if not \"%request%\"==\"Test request\" exit /b 1\r\n",
                "if not exist schema.json exit /b 2\r\n",
                ">title.json echo {\"title\":\"Test title\"}\r\n",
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
