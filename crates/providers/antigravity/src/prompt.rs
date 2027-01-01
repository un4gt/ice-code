use base64::{Engine, engine::general_purpose::STANDARD};
use ice::provider::inventory::Inventory;
use ice_provider::FileInput;
use serde_json::{Value, json};
use std::{io, path::Path};
use tokio::io::AsyncReadExt;

// A prose introduction can end the response before the tool call (antigravity-cli#1696).
pub(crate) const QUESTION_GUIDANCE: &str = "\
When you need the user's input in an interactive conversation, call ask_question directly \
without an introductory message. Put brief context and the complete question in the form, \
including any choices. If ask_question is unavailable, write the complete question and any \
choices in the same reply. Never end a reply with only an announcement of upcoming questions.";

pub(crate) async fn wait_for_mcp(profile: &Path, app_data: &Path, started: std::time::SystemTime) {
    let Ok(bytes) = tokio::fs::read(profile.join("config/mcp_config.json")).await else {
        return;
    };
    let Ok(config) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    let Some(servers) = config["mcpServers"].as_object() else {
        return;
    };
    let dir = app_data.join("mcp");
    let pending: Vec<_> = servers
        .iter()
        .filter(|(name, server)| {
            server["disabled"] != true
                && matches!(
                    Path::new(name).components().next(),
                    Some(std::path::Component::Normal(_))
                )
                && Path::new(name).components().count() == 1
                && !name.contains(['/', '\\'])
                && !matches!(name.as_str(), "." | "..")
        })
        .map(|(name, _)| dir.join(name))
        .collect();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let mut ready = true;
            for path in &pending {
                if !tokio::fs::metadata(path)
                    .await
                    .and_then(|m| m.modified())
                    .is_ok_and(|time| time >= started)
                {
                    ready = false;
                    break;
                }
            }
            if ready {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await;
}

pub(crate) fn validate_command(text: &str, inventory: Option<&Inventory>) -> io::Result<()> {
    let mut words = text.split_whitespace();
    let Some(command) = words.next() else {
        return Ok(());
    };
    if !matches!(command, "/compact" | "/goal") {
        return Ok(());
    }
    if command == "/goal"
        && matches!(
            words.next(),
            None | Some("edit" | "pause" | "resume" | "clear")
        )
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use /goal followed by the objective. Stop the current turn to interrupt it.",
        ));
    }
    if !inventory.is_some_and(|i| {
        i.slash_commands
            .iter()
            .any(|c| c.name.trim_start_matches('/') == &command[1..])
    }) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("The current Antigravity session has not advertised {command}"),
        ));
    }
    Ok(())
}

pub(crate) async fn attachment(
    input: &FileInput,
    cwd: &Path,
    caps: &Value,
    total: &mut u64,
) -> io::Result<Value> {
    const MIB: u64 = 1024 * 1024;
    let path = cwd.join(&input.path);
    let file = tokio::fs::File::open(&path).await?;
    let meta = file.metadata().await?;
    if !meta.is_file() {
        return Err(io::Error::other("Antigravity attachment must be a file"));
    }
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    let mime = mime.essence_str();
    let uri =
        url::Url::from_file_path(&path).map_err(|_| io::Error::other("Invalid attachment path"))?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| io::Error::other("Invalid attachment name"))?;
    let path_only = || json!({"type":"text","text":format!("Attachment: {}",path.display())});
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (kind, limit) = match mime {
        "image/bmp" | "image/jpeg" | "image/png" | "image/webp"
            if input.image && caps["image"] == true =>
        {
            ("image", 10 * MIB)
        }
        "audio/aac" | "audio/flac" | "audio/mp3" | "audio/mpeg" | "audio/mp4" | "audio/m4a"
        | "audio/x-m4a" | "audio/ogg" | "audio/wav" | "audio/x-wav" | "audio/webm"
            if caps["audio"] == true =>
        {
            ("audio", 20 * MIB)
        }
        "application/pdf" if caps["embeddedContext"] == true => ("pdf", 50 * MIB),
        m if caps["embeddedContext"] == true
            && (m.starts_with("text/")
                || matches!(
                    m,
                    "application/json"
                        | "application/ld+json"
                        | "application/javascript"
                        | "application/typescript"
                        | "application/xml"
                        | "application/yaml"
                        | "application/x-yaml"
                        | "application/x-sh"
                )
                || matches!(
                    extension.as_str(),
                    "txt"
                        | "md"
                        | "mdx"
                        | "json"
                        | "jsonl"
                        | "yaml"
                        | "yml"
                        | "toml"
                        | "xml"
                        | "csv"
                        | "tsv"
                        | "js"
                        | "jsx"
                        | "mjs"
                        | "cjs"
                        | "ts"
                        | "tsx"
                        | "html"
                        | "css"
                        | "scss"
                        | "less"
                        | "py"
                        | "rs"
                        | "go"
                        | "java"
                        | "kt"
                        | "swift"
                        | "c"
                        | "h"
                        | "cc"
                        | "cpp"
                        | "hpp"
                        | "cs"
                        | "rb"
                        | "php"
                        | "sh"
                        | "bash"
                        | "zsh"
                        | "sql"
                        | "graphql"
                        | "svelte"
                        | "vue"
                        | "log"
                        | "diff"
                        | "patch"
                        | "ini"
                        | "conf"
                )) =>
        {
            ("text", MIB)
        }
        _ => return Ok(path_only()),
    };
    if meta.len() > limit || *total + meta.len() > 50 * MIB {
        if kind == "image" {
            return Err(io::Error::other(
                "Antigravity accepts images up to 10 MiB and 50 MiB of attachments per message",
            ));
        }
        return Ok(path_only());
    }
    if kind == "pdf" {
        *total += meta.len();
        return Ok(
            json!({"type":"resource_link","uri":uri.as_str(),"name":name,"mimeType":mime,"size":meta.len()}),
        );
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).await?;
    let size = bytes.len() as u64;
    if size > limit || *total + size > 50 * MIB {
        return Err(io::Error::other(
            "Attachment grew beyond the supported size",
        ));
    }
    let block = if kind == "text" {
        let Some(text) = decode_text(&bytes) else {
            return Ok(path_only());
        };
        json!({"type":"resource","resource":{"uri":uri.as_str(),"mimeType":mime,"text":text}})
    } else {
        json!({"type":kind,"mimeType":mime,"data":STANDARD.encode(bytes)})
    };
    *total += size;
    Ok(block)
}

fn decode_text(bytes: &[u8]) -> Option<String> {
    let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little_endian = bytes[0] == 0xff;
        let (pairs, remainder) = bytes[2..].as_chunks::<2>();
        if !remainder.is_empty() {
            return None;
        }
        let units = pairs.iter().map(|&unit| {
            if little_endian {
                u16::from_le_bytes(unit)
            } else {
                u16::from_be_bytes(unit)
            }
        });
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .ok()?
    } else {
        std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .ok()?
            .to_owned()
    };
    (!text.contains('\0')).then_some(text)
}
