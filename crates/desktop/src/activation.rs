use std::{io, path::PathBuf, time::Duration};

use iced::{
    Task,
    futures::{SinkExt, Stream, channel::mpsc::Sender},
    stream,
};
use t3coder_core::{
    desktop_activation::{FailureCode, Listener, Request, Response, read_request, write_response},
    runtime::RuntimePaths,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite},
    sync::oneshot,
    time::{Instant, timeout, timeout_at},
};

const READ_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub(super) struct OpenWorkspace {
    pub(super) path: PathBuf,
    #[cfg(windows)]
    pub(super) environment: t3coder_core::provider::mcp_environment::McpEnvironment,
    pub(super) completed: oneshot::Sender<io::Result<()>>,
}

#[derive(Debug)]
pub(super) enum Message {
    Open(OpenWorkspace),
    Failed(io::Error),
}

pub(super) fn listen(paths: &RuntimePaths) -> io::Result<Task<Message>> {
    Ok(Task::run(requests(paths)?, |result| match result {
        Ok(command) => Message::Open(command),
        Err(error) => Message::Failed(error),
    }))
}

fn requests(
    paths: &RuntimePaths,
) -> io::Result<impl Stream<Item = io::Result<OpenWorkspace>> + use<>> {
    let mut listener = Listener::bind(paths)?;
    Ok(stream::try_channel(1, async move |mut output| {
        loop {
            let mut connection = listener.accept().await?;
            handle_client(&mut connection, &mut output).await;
        }
    }))
}

async fn handle_client(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    output: &mut Sender<OpenWorkspace>,
) {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let response = match timeout(READ_TIMEOUT, read_request(stream)).await {
        Ok(Ok(request)) => {
            tokio::select! {
                biased;
                // Keep the connection open until the window responds. A disconnect cancels queued work.
                _ = stream.read_u8() => return,
                result = timeout_at(deadline, dispatch(&request, output)) => result.unwrap_or_else(|_| {
                    request.reject(FailureCode::RequestTimeout, "The ice code window did not open the workspace in time")
                }),
            }
        }
        Ok(Err(error)) if error.kind() == io::ErrorKind::InvalidData => {
            Response::invalid_request(error.to_string())
        }
        _ => return,
    };
    let _ = timeout(WRITE_TIMEOUT, write_response(stream, &response)).await;
}

async fn dispatch(request: &Request, output: &mut Sender<OpenWorkspace>) -> Response {
    if let Err(response) = request.validate() {
        return response;
    }
    let path = &request.workspace_root;
    match tokio::fs::metadata(path).await {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return request.reject(
                FailureCode::InvalidWorkspace,
                format!("Workspace must be a directory: {}", path.display()),
            );
        }
        Err(error) => {
            return request.reject(
                FailureCode::InvalidWorkspace,
                format!("Cannot open workspace {}: {error}", path.display()),
            );
        }
    }

    let (completed, applied) = oneshot::channel();
    let command = OpenWorkspace {
        path: path.clone(),
        #[cfg(windows)]
        environment: match request.mcp_environment() {
            Ok(environment) => environment,
            Err(_) => {
                return request.reject(
                    FailureCode::InvalidRequest,
                    "Could not read the workspace environment",
                );
            }
        },
        completed,
    };
    if output.send(command).await.is_ok()
        && let Ok(result) = applied.await
    {
        return match result {
            Ok(()) => request.opened(),
            Err(error) => request.reject(FailureCode::WindowUnavailable, error.to_string()),
        };
    }
    request.reject(
        FailureCode::WindowUnavailable,
        "The ice code window is no longer available",
    )
}
