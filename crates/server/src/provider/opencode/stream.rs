use std::{collections::VecDeque, io, time::Duration};

use reqwest::{Response, header};
use serde::Deserialize;
use serde_json::Value;
use tokio::time::timeout;

use super::api::{Api, REQUEST_TIMEOUT, content_type, protocol, transport};

const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(35);
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct Event {
    #[serde(rename = "type")]
    pub(super) kind: String,
    pub(super) data: Value,
}

pub(super) struct Stream {
    response: Response,
    decoder: Decoder,
}

impl Stream {
    pub(super) async fn subscribe(api: &Api) -> io::Result<Self> {
        timeout(REQUEST_TIMEOUT, async {
            let request = api
                .get(&["event"])
                .header(header::ACCEPT, "text/event-stream");
            let response = Api::send(request).await?;
            if !content_type(&response, "text/event-stream") {
                return Err(protocol("OpenCode did not return an SSE stream"));
            }
            let mut stream = Self {
                response,
                decoder: Decoder::default(),
            };
            if stream.next().await?.kind != "server.connected" {
                return Err(protocol("OpenCode SSE did not start with server.connected"));
            }
            Ok(stream)
        })
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "OpenCode SSE subscription timed out",
            )
        })?
    }

    /// The decoder owns partial bytes across cancelled waits and HTTP chunks.
    pub(super) async fn next(&mut self) -> io::Result<Event> {
        loop {
            if let Some(frame) = self.decoder.frames.pop_front() {
                return serde_json::from_slice(&frame)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
            }
            let chunk = timeout(HEARTBEAT_TIMEOUT, self.response.chunk())
                .await
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::TimedOut, "OpenCode SSE heartbeat timed out")
                })?
                .map_err(transport)?
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::UnexpectedEof, "OpenCode SSE disconnected")
                })?;
            self.decoder.feed(&chunk)?;
        }
    }
}

#[derive(Default)]
struct Decoder {
    line: Vec<u8>,
    data: Vec<u8>,
    frames: VecDeque<Vec<u8>>,
    after_cr: bool,
}

impl Decoder {
    fn feed(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if std::mem::take(&mut self.after_cr) && bytes[0] == b'\n' {
            bytes = &bytes[1..];
        }
        while let Some(end) = bytes.iter().position(|byte| matches!(byte, b'\r' | b'\n')) {
            self.extend_line(&bytes[..end])?;
            let cr = bytes[end] == b'\r';
            bytes = &bytes[end + 1..];
            if cr {
                if let Some(rest) = bytes.strip_prefix(b"\n") {
                    bytes = rest;
                } else {
                    self.after_cr = bytes.is_empty();
                }
            }
            self.end_line()?;
        }
        self.extend_line(bytes)
    }

    fn extend_line(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.line.len() + bytes.len() > MAX_FRAME_BYTES {
            return Err(protocol("OpenCode SSE line exceeded the size limit"));
        }
        self.line.extend_from_slice(bytes);
        Ok(())
    }

    fn end_line(&mut self) -> io::Result<()> {
        if self.line.is_empty() {
            if !self.data.is_empty() {
                self.data.pop(); // The newline added for the last data field.
                self.frames.push_back(std::mem::take(&mut self.data));
            }
        } else if let Some(data) = self.line.strip_prefix(b"data:") {
            let data = data.strip_prefix(b" ").unwrap_or(data);
            if self.data.len() + data.len() + 1 > MAX_FRAME_BYTES {
                return Err(protocol("OpenCode SSE event exceeded the size limit"));
            }
            self.data.extend_from_slice(data);
            self.data.push(b'\n');
        }
        self.line.clear();
        Ok(())
    }
}
