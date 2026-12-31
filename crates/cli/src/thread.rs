//! Commands for the running local ICE Code workspace.
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use clap::Subcommand;
use ice::{
    client::WorkspaceStrategy,
    runtime::{RuntimePaths, resolve_path},
};
use ice_code_server::thread_cli::{Project, Request, request};
use serde_json::{Value, json};

const MAX_SCHEMA_FILE_BYTES: usize = 1024 * 1024;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Data directory used by the running ICE Code instance.
    // A global flag also reaches the root matches. Keep its ID distinct from
    // the server startup flag checked for conflicts in main.
    #[arg(id = "thread_base_dir", long = "base-dir", global = true)]
    base_dir: Option<PathBuf>,
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// List a project's threads, newest first.
    List {
        /// Project ID or a directory inside the project.
        #[arg(long, default_value = ".")]
        project: String,
    },
    /// Read a thread and its latest messages.
    Show {
        thread: String,
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u16).range(0..=1000))]
        messages: u16,
    },
    /// Send a message as the next turn, without interrupting active work.
    Send {
        thread: String,
        #[command(flatten)]
        input: Input,
    },
    /// Start a thread in an existing project by ID or directory.
    Start {
        project: String,
        #[command(flatten)]
        input: Input,
        /// Defaults to the first line of the message.
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        generate_title: bool,
        /// Provider instance ID. Requires --model.
        #[arg(long, requires = "model")]
        provider: Option<String>,
        #[arg(long, requires = "provider")]
        model: Option<String>,
        /// Model-specific option (repeatable).
        #[arg(long = "option", requires = "model", value_name = "ID=VALUE")]
        options: Vec<String>,
        /// Create a separate worktree from this Git ref.
        #[arg(long, value_name = "BASE_REF")]
        worktree: Option<String>,
        #[arg(long, requires = "worktree")]
        branch: Option<String>,
    },
}

#[derive(clap::Args)]
struct Input {
    /// Prompt, or - to read UTF-8 from standard input.
    message: String,
    /// Wait for this run's reply. Exit 2 when an answer is needed.
    #[arg(long)]
    wait: bool,
    /// Stop waiting after this many seconds without cancelling the run.
    #[arg(long, requires = "wait", value_parser = clap::value_parser!(u32).range(1..))]
    timeout: Option<u32>,
    /// JSON Schema file for a structured result.
    #[arg(long)]
    output_schema: Option<PathBuf>,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn project(selector: String) -> io::Result<Project> {
    let path = resolve_path(Path::new(&selector))?.canonicalize().ok();
    Ok(Project { selector, path })
}

impl Input {
    fn read(&self) -> io::Result<(String, Option<Value>)> {
        let message = if self.message == "-" {
            let mut text = String::new();
            io::stdin().lock().take(480_001).read_to_string(&mut text)?;
            text
        } else {
            self.message.clone()
        };
        if message.trim().is_empty() || message.encode_utf16().count() > 120_000 {
            return Err(invalid(
                "Expected a non-empty message of at most 120000 characters",
            ));
        }
        let schema = if let Some(path) = &self.output_schema {
            let path = resolve_path(path)?;
            let file = std::fs::File::open(&path)?;
            let mut bytes = Vec::new();
            file.take(MAX_SCHEMA_FILE_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() > MAX_SCHEMA_FILE_BYTES {
                return Err(invalid("--output-schema file exceeds 1 MiB"));
            }
            let value: Value = serde_json::from_slice(&bytes)
                .map_err(|error| invalid(format!("{}: {error}", path.display())))?;
            if !value.is_object() {
                return Err(invalid("--output-schema must contain a JSON Schema object"));
            }
            Some(value)
        } else {
            None
        };
        Ok((message, schema))
    }
}

fn selection(provider: String, model: String, options: Vec<String>) -> io::Result<Value> {
    let mut values = Vec::<Value>::new();
    for option in options {
        let Some((key, raw)) = option.split_once('=') else {
            return Err(invalid("--option requires ID=VALUE"));
        };
        let (id, raw) = (key.trim(), raw.trim());
        if id.is_empty() || raw.is_empty() || values.iter().any(|v| v["id"] == id) {
            return Err(invalid("Expected a unique option ID and a non-empty value"));
        }
        let value = match raw {
            "true" => json!(true),
            "false" => json!(false),
            _ => json!(raw),
        };
        values.push(json!({"id":id,"value":value}));
    }
    Ok(json!({"instanceId":provider,"model":model,"options":values}))
}

impl Args {
    pub(crate) fn run(self) -> io::Result<ExitCode> {
        let dir = RuntimePaths::resolve(self.base_dir)?.userdata_dir();
        let mut wait = false;
        let mut timeout = None;
        let command = match self.action {
            Action::List { project: name } => Request::List {
                project: project(name)?,
            },
            Action::Show { thread, messages } => Request::Show {
                thread_id: thread,
                messages: messages.into(),
            },
            Action::Send { thread, input } => {
                let (message, output_schema) = input.read()?;
                wait = input.wait;
                timeout = input.timeout;
                Request::Send {
                    thread_id: thread,
                    message,
                    output_schema,
                }
            }
            Action::Start {
                project: name,
                input,
                title,
                generate_title,
                provider,
                model,
                options,
                worktree,
                branch,
            } => {
                let (message, output_schema) = input.read()?;
                wait = input.wait;
                timeout = input.timeout;
                let title = title.unwrap_or_else(|| {
                    message
                        .trim()
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(80)
                        .collect()
                });
                let model = provider
                    .zip(model)
                    .map(|(provider, model)| selection(provider, model, options))
                    .transpose()?;
                let workspace = worktree
                    .map(|base_ref| Box::new(WorkspaceStrategy::worktree(base_ref, branch)));
                Request::Start {
                    project: project(name)?,
                    message,
                    title,
                    generate_title,
                    model,
                    workspace,
                    output_schema,
                }
            }
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let start = matches!(command, Request::Start { .. });
                let result = request(&dir, command).await?;
                if wait {
                    return wait_for_run(&dir, result, timeout, self.json).await;
                }
                if self.json {
                    println!("{result}");
                } else {
                    print_result(&result, start)?;
                }
                Ok(ExitCode::SUCCESS)
            })
    }
}

fn field<'a>(object: &'a Value, key: &str) -> io::Result<&'a str> {
    object[key]
        .as_str()
        .ok_or_else(|| invalid(format!("ICE Code response omitted {key}")))
}

fn print_result(value: &Value, start: bool) -> io::Result<()> {
    if let Some(rows) = value.as_array() {
        for row in rows {
            println!(
                "{}  {:11}  {}",
                field(row, "threadId")?,
                field(row, "status")?,
                field(row, "title")?
            );
        }
    } else if let Some(thread) = value.get("thread") {
        println!(
            "{}\n{}  {}  {}/{}",
            field(thread, "title")?,
            field(thread, "threadId")?,
            field(thread, "status")?,
            field(thread, "providerInstanceId")?,
            field(thread, "model")?
        );
        if let Some(path) = thread["worktreePath"].as_str() {
            println!(
                "{}  {path}",
                thread["branch"].as_str().unwrap_or("(no branch)")
            );
        }
        if let Some(count) = thread["pendingRequestCount"].as_u64().filter(|n| *n > 0) {
            println!("Waiting for {count} answer(s).");
        }
        if let Some(error) = value["error"].as_str() {
            println!("Error: {error}");
        }
        if let Some(messages) = value["messages"].as_array() {
            for message in messages {
                println!(
                    "\n[{}]\n{}",
                    field(message, "role")?,
                    field(message, "text")?
                );
            }
        }
    } else if start {
        println!("{}", field(value, "threadId")?);
    } else if value["delivery"] == "queued" {
        println!("Queued.");
    } else {
        println!("Sent.");
    }
    Ok(())
}

async fn wait_for_run(
    dir: &Path,
    sent: Value,
    seconds: Option<u32>,
    json: bool,
) -> io::Result<ExitCode> {
    let thread_id = field(&sent, "threadId")?;
    let run_id = serde_json::from_value(sent["runId"].clone())?;
    if !json {
        eprintln!("Thread {thread_id}, run {run_id}");
    }
    let wait = async {
        loop {
            let result = request(
                dir,
                Request::Wait {
                    thread_id: thread_id.into(),
                    run_id,
                },
            )
            .await?;
            if result["timedOut"] != true {
                return Ok::<_, io::Error>(result);
            }
        }
    };
    let result = if let Some(limit) = seconds {
        match tokio::time::timeout(Duration::from_secs(limit.into()), wait).await {
            Ok(result) => result,
            Err(_) => Ok(json!({
                "threadId":thread_id, "runId":run_id, "status":"timeout",
                "timedOut":true, "error":"Stopped waiting. The run was not cancelled.", "reply":null
            })),
        }
    } else {
        wait.await
    }
    .unwrap_or_else(|error| {
        json!({
            "threadId":thread_id, "runId":run_id, "status":"unknown",
            "error":format!("Message accepted but waiting failed: {error}"), "reply":null
        })
    });
    let status = field(&result, "status")?;
    if json {
        println!("{result}");
    } else if let Some(reply) = result["reply"].as_str() {
        println!("{reply}");
    }
    match status {
        "completed" => Ok(ExitCode::SUCCESS),
        "waiting" => {
            if result["reason"] == "queue-held" {
                eprintln!("Thread {thread_id} has a paused queue. Resume it in ICE Code.");
            } else {
                eprintln!("Thread {thread_id} needs an answer in ICE Code.");
            }
            Ok(ExitCode::from(2))
        }
        _ => {
            eprintln!(
                "Thread {thread_id}: {}",
                result["error"].as_str().unwrap_or(status)
            );
            Ok(ExitCode::FAILURE)
        }
    }
}
