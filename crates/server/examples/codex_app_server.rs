use std::{
    io::{self, Write},
    path::PathBuf,
};

use clap::Parser;
use ice_code_server::provider::{
    Codex, Provider, ProviderEvent, ThreadRequest, TurnRequest, TurnStatus,
};

#[derive(Parser)]
#[command(about = "Try the experimental Codex app-server provider.")]
struct Options {
    /// Path to the Codex executable.
    #[arg(long, env = "ICE_CODEX_BIN", default_value = "codex")]
    codex_bin: PathBuf,

    /// Workspace directory for a new Codex thread.
    #[arg(long, default_value = ".")]
    cwd: PathBuf,

    /// Override the Codex model for a new thread.
    #[arg(long, conflicts_with = "resume")]
    model: Option<String>,

    /// Resume an existing Codex thread by its ID.
    #[arg(long)]
    resume: Option<String>,

    /// Send a text message and stream the response.
    #[arg(long)]
    prompt: Option<String>,
}

#[actix_web::main]
async fn main() -> io::Result<()> {
    let options = Options::parse();
    let mut codex = Codex::connect(&options.codex_bin).await?;
    let run_result = run(&mut codex, &options).await;
    let shutdown_result = codex.shutdown().await;
    run_result.and(shutdown_result)
}

async fn run(provider: &mut dyn Provider, options: &Options) -> io::Result<()> {
    let request = match &options.resume {
        Some(thread_id) => ThreadRequest::Resume { thread_id },
        None => ThreadRequest::New {
            cwd: &options.cwd,
            model: options.model.as_deref(),
        },
    };
    let thread_id = provider.open_thread(request).await?;
    println!("Thread: {thread_id}");

    let Some(prompt) = &options.prompt else {
        return Ok(());
    };
    let turn = provider
        .start_turn(TurnRequest {
            context: &[],
            output_instructions: None,
            thread_id: &thread_id,
            text: prompt,
            files: &[],
            model: options.model.as_deref(),
            workspace: None,
            options: &Default::default(),
        })
        .await?;
    loop {
        match provider.next_event().await? {
            ProviderEvent::TextDelta {
                turn: event_turn,
                delta,
                ..
            } if event_turn == turn => {
                print!("{delta}");
                io::stdout().flush()?;
            }
            ProviderEvent::TurnFinished {
                turn: event_turn,
                status,
            } if event_turn == turn => {
                println!();
                return match status {
                    TurnStatus::Completed => Ok(()),
                    TurnStatus::Interrupted => Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "Codex turn was interrupted",
                    )),
                    TurnStatus::Failed { message } => Err(io::Error::other(
                        message.unwrap_or_else(|| "Codex turn failed".into()),
                    )),
                    _ => Err(io::Error::other("Unexpected provider turn status")),
                };
            }
            ProviderEvent::ApprovalRequested { id, .. } => {
                provider.respond_to_approval(&id, false).await?;
            }
            _ => (),
        }
    }
}
