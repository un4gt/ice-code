use std::{
    collections::{HashMap, HashSet},
    io,
    sync::Mutex,
    time::{Duration, Instant},
};

use actix_web::{HttpRequest, HttpResponse, http::header, web};
use futures_util::StreamExt;
use ice::orchestration::{Attachment, AttachmentKind, Thread};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use super::{
    Endpoint, threads,
    tools::{self, Context, Error, Result},
};
use crate::{
    local::attachments::{MAX_ATTACHMENTS, StagedAttachments, valid_name},
    orchestration::Prompt,
};

const URL_TTL: Duration = Duration::from_secs(600);
const UPLOAD_TTL: Duration = Duration::from_secs(86_400);

#[derive(Default)]
pub(crate) struct Uploads {
    entries: Mutex<HashMap<Uuid, Pending>>,
}

#[derive(PartialEq, Eq)]
enum Owner {
    Thread(String),
    Client(String),
}

struct Pending {
    owner: Owner,
    token: Uuid,
    created: Instant,
    attachment: Attachment,
    data: Option<StagedAttachments>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Upload {
    #[serde(rename = "type")]
    kind: Option<AttachmentKind>,
    name: String,
    mime_type: String,
    size_bytes: u64,
}

#[derive(Deserialize)]
struct Prepare {
    upload: Upload,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Discard {
    attachment_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Reference {
    id: Uuid,
    #[serde(rename = "type")]
    kind: AttachmentKind,
    name: String,
    mime_type: String,
    size_bytes: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Send {
    thread_id: Option<String>,
    message: Option<String>,
    attachments: Vec<Reference>,
}

pub(super) async fn call(context: &Context<'_>, name: &str, arguments: Value) -> Result<Value> {
    match name {
        "ice_attachment_prepare_upload" => prepare(context, tools::decode(arguments)?),
        "ice_attachment_discard" => {
            let input: Discard = tools::decode(arguments)?;
            let expected = caller_owner(context);
            let mut entries = context.service.uploads.lock()?;
            if entries
                .get(&input.attachment_id)
                .is_none_or(|entry| entry.owner != expected)
            {
                return Err(Error::invalid(
                    "Only the caller that prepared a pending upload can discard it.",
                ));
            }
            entries.remove(&input.attachment_id);
            Ok(json!({}))
        }
        "ice_thread_send_attachments" => send(context, tools::decode(arguments)?).await,
        _ => Err(Error::invalid("Unknown Ice Code attachment tool")),
    }
}

impl Uploads {
    fn lock(&self) -> io::Result<std::sync::MutexGuard<'_, HashMap<Uuid, Pending>>> {
        self.entries
            .lock()
            .map_err(|_| io::Error::other("The upload registry is unavailable"))
    }

    pub(crate) fn uploaded_attachment(
        &self,
        id: Uuid,
        client_id: &str,
    ) -> io::Result<Option<Attachment>> {
        let mut entries = self.lock()?;
        entries.retain(|_, entry| entry.created.elapsed() < UPLOAD_TTL);
        Ok(entries
            .get(&id)
            .filter(|entry| {
                entry.owner == Owner::Client(client_id.to_owned()) && entry.data.is_some()
            })
            .map(|entry| entry.attachment.clone()))
    }
}

pub(super) struct PendingBundle {
    pub(super) path: std::path::PathBuf,
    _staged: StagedAttachments,
}

fn caller_owner(context: &Context<'_>) -> Owner {
    match &context.caller.client_id {
        Some(client_id) => Owner::Client(client_id.clone()),
        None => Owner::Thread(context.caller.thread_id.clone()),
    }
}

pub(super) fn take_pending_bundle(context: &Context<'_>, id: Uuid) -> Result<PendingBundle> {
    let expected_owner = caller_owner(context);
    let mut entries = context.service.uploads.lock()?;
    entries.retain(|_, entry| entry.created.elapsed() < UPLOAD_TTL);
    {
        let entry = entries
            .get(&id)
            .ok_or_else(|| Error::invalid("The bundle upload was not found. Upload it again."))?;
        if entry.owner != expected_owner {
            return Err(Error::invalid(
                "Only the caller that prepared a pending upload can import it.",
            ));
        }
        if entry.data.is_none() {
            return Err(Error::invalid(
                "The bundle upload has not finished uploading.",
            ));
        }
    }
    let Some(entry) = entries.remove(&id) else {
        return Err(Error::invalid(
            "The bundle upload was not found. Upload it again.",
        ));
    };
    let Some(staged) = entry.data else {
        return Err(Error::invalid(
            "The bundle upload has not finished uploading.",
        ));
    };
    let root = context.service.attachment_root();
    let Some(path) = crate::local::attachments::original(&root, &entry.attachment) else {
        return Err(Error::invalid("The bundle upload file is unavailable."));
    };
    Ok(PendingBundle {
        path,
        _staged: staged,
    })
}

fn prepare(context: &Context<'_>, input: Prepare) -> Result<Value> {
    let (id, token) = prepare_upload(
        &context.service.uploads,
        caller_owner(context),
        input.upload,
    )?;
    let relative = format!("/api/attachments/upload/{id}.{token}");
    let expiry = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000
        + URL_TTL.as_millis() as i128;
    Ok(
        json!({"attachmentId":id,"relativeUrl":relative,"expiresAt":expiry as i64,
        "uploadUrl":format!("{}{relative}",context.origin)}),
    )
}

fn prepare_upload(uploads: &Uploads, owner: Owner, input: Upload) -> Result<(Uuid, Uuid)> {
    let name = tools::text(&input.name, "name", 255)?;
    let mime = tools::text(&input.mime_type, "mimeType", 100)?;
    let kind = input.kind.unwrap_or(AttachmentKind::Image);
    let limit = match kind {
        AttachmentKind::Image
            if matches!(
                mime,
                "image/png" | "image/jpeg" | "image/webp" | "image/gif"
            ) =>
        {
            10
        }
        AttachmentKind::File => 50,
        _ => return Err(Error::invalid("Unsupported image MIME type")),
    };
    if !valid_name(name) || !(1..=limit * 1024 * 1024).contains(&input.size_bytes) {
        return Err(Error::invalid("Invalid attachment name or size"));
    }
    let id = Uuid::new_v4();
    let token = Uuid::new_v4();
    let mut entries = uploads.lock()?;
    entries.retain(|_, entry| entry.created.elapsed() < UPLOAD_TTL);
    entries.insert(
        id,
        Pending {
            owner,
            token,
            created: Instant::now(),
            attachment: Attachment {
                id,
                name: name.into(),
                kind,
                bytes: input.size_bytes,
                mime_type: Some(mime.into()),
            },
            data: None,
        },
    );
    Ok((id, token))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DesktopUpload {
    name: String,
    mime_type: String,
    size_bytes: u64,
    #[serde(rename = "type")]
    kind: AttachmentKind,
}

pub(crate) async fn upload_from_client(
    request: HttpRequest,
    body: web::Payload,
    state: web::Data<crate::ServerState>,
    query: web::Query<DesktopUpload>,
) -> actix_web::Result<HttpResponse> {
    let Some(client) = state.auth.bearer_or_session(&request)? else {
        return Ok(HttpResponse::Unauthorized().finish());
    };
    if !client.allows("orchestration:operate") {
        return Ok(HttpResponse::Forbidden().finish());
    }
    let input = query.into_inner();
    if input.size_bytes > crate::local::MAX_ATTACHMENT_BYTES {
        return Ok(HttpResponse::PayloadTooLarge().finish());
    }
    let reference = json!({"name":input.name,"mimeType":input.mime_type,"type":input.kind,"sizeBytes":input.size_bytes});
    let (id, token) = prepare_upload(
        &state.orchestration.uploads,
        Owner::Client(client.id),
        Upload {
            kind: Some(input.kind),
            name: input.name,
            mime_type: input.mime_type,
            size_bytes: input.size_bytes,
        },
    )
    .map_err(|e| actix_web::error::ErrorBadRequest(e.into_message()))?;
    let result = receive_upload(&state.orchestration, id, token, body).await;
    if !result.status().is_success() {
        if let Ok(mut entries) = state.orchestration.uploads.lock() {
            entries.remove(&id);
        }
        return Ok(result);
    }
    let mut reference = reference;
    reference["id"] = json!(id);
    Ok(HttpResponse::Ok().json(reference))
}

pub(super) async fn upload(
    request: HttpRequest,
    body: web::Payload,
    state: web::Data<Endpoint>,
    path: web::Path<String>,
) -> HttpResponse {
    if request.headers().contains_key(header::ORIGIN)
        || request
            .headers()
            .get(header::HOST)
            .and_then(|host| host.to_str().ok())
            != Some(state.address.to_string().as_str())
    {
        return HttpResponse::Forbidden().finish();
    }
    let Some((id, token)) = path
        .split_once('.')
        .and_then(|(id, token)| Some((Uuid::parse_str(id).ok()?, Uuid::parse_str(token).ok()?)))
    else {
        return HttpResponse::NotFound().finish();
    };
    let Some(service) = state.service.upgrade() else {
        return HttpResponse::ServiceUnavailable().finish();
    };
    receive_upload(&service, id, token, body).await
}

async fn receive_upload(
    service: &crate::orchestration::Orchestration,
    id: Uuid,
    token: Uuid,
    mut body: web::Payload,
) -> HttpResponse {
    let Some((attachment, published)) = service.uploads.lock().ok().and_then(|entries| {
        entries
            .get(&id)
            .filter(|entry| entry.token == token && entry.created.elapsed() < URL_TTL)
            .map(|entry| (entry.attachment.clone(), entry.data.is_some()))
    }) else {
        return HttpResponse::Unauthorized().finish();
    };
    let root = service.attachment_root();
    let expected = attachment.bytes;
    if published {
        let Some(file) = crate::local::attachments::original(&root, &attachment) else {
            return HttpResponse::InternalServerError().finish();
        };
        return replay_upload(&file, &mut body, expected).await;
    }
    let result =
        tokio::task::spawn_blocking(move || StagedAttachments::new_upload(&root, attachment)).await;
    let (staged, file) = match result {
        Ok(Ok(upload)) => upload,
        Ok(Err(error)) if error.kind() == io::ErrorKind::AlreadyExists => {
            return HttpResponse::Conflict().body("Attachment already uploaded.");
        }
        _ => return HttpResponse::InternalServerError().finish(),
    };
    let mut file = tokio::fs::File::from_std(file);
    let mut count = 0_u64;
    while let Some(chunk) = body.next().await {
        let Ok(chunk) = chunk else {
            return HttpResponse::BadRequest().finish();
        };
        count += chunk.len() as u64;
        if count > expected {
            return HttpResponse::BadRequest().body("Unexpected body length.");
        }
        if file.write_all(&chunk).await.is_err() {
            return HttpResponse::InternalServerError().finish();
        }
    }
    if count != expected {
        return HttpResponse::BadRequest().body("Unexpected body length.");
    }
    if file.sync_all().await.is_err() {
        return HttpResponse::InternalServerError().finish();
    }
    drop(file);
    let staged =
        match tokio::task::spawn_blocking(move || staged.preview_uploaded_image().map(|_| staged))
            .await
        {
            Ok(Ok(staged)) => staged,
            Ok(Err(_)) => return HttpResponse::BadRequest().body("Invalid image."),
            Err(_) => return HttpResponse::InternalServerError().finish(),
        };
    let Ok(mut entries) = service.uploads.lock() else {
        return HttpResponse::InternalServerError().finish();
    };
    let Some(entry) = entries
        .get_mut(&id)
        .filter(|entry| entry.token == token && entry.data.is_none())
    else {
        return HttpResponse::Conflict().finish();
    };
    entry.data = Some(staged);
    HttpResponse::NoContent().finish()
}

async fn replay_upload(
    file: &std::path::Path,
    body: &mut web::Payload,
    count: u64,
) -> HttpResponse {
    let Ok(mut file) = tokio::fs::File::open(file).await else {
        return HttpResponse::Conflict().finish();
    };
    let mut matches = true;
    let mut received = 0;
    let mut existing = Vec::new();
    while let Some(chunk) = body.next().await {
        let Ok(chunk) = chunk else {
            return HttpResponse::BadRequest().finish();
        };
        received += chunk.len() as u64;
        if received > count {
            return HttpResponse::BadRequest().body("Unexpected body length.");
        }
        existing.resize(chunk.len(), 0);
        if file.read_exact(&mut existing).await.is_err() {
            return HttpResponse::Conflict().finish();
        }
        matches &= existing.as_slice() == chunk.as_ref();
    }
    if received != count {
        HttpResponse::BadRequest().body("Unexpected body length.")
    } else if matches {
        HttpResponse::NoContent().finish()
    } else {
        HttpResponse::Conflict().body("Attachment already uploaded.")
    }
}

pub(crate) struct Claims<'a> {
    registry: &'a Uploads,
    entries: Vec<Pending>,
    pub(crate) attachments: Vec<Attachment>,
}

impl Claims<'_> {
    pub(crate) fn keep(mut self) {
        for mut entry in self.entries.drain(..) {
            if let Some(staged) = entry.data.take() {
                staged.keep();
            }
        }
    }
}

impl Drop for Claims<'_> {
    fn drop(&mut self) {
        if !self.entries.is_empty()
            && let Ok(mut registry) = self.registry.lock()
        {
            registry.extend(
                self.entries
                    .drain(..)
                    .map(|entry| (entry.attachment.id, entry)),
            );
        }
    }
}

pub(super) fn claim<'a>(
    context: &'a Context<'_>,
    target: Option<&Thread>,
    inputs: Vec<Reference>,
) -> Result<Claims<'a>> {
    claim_for(
        &context.service.uploads,
        &caller_owner(context),
        target
            .into_iter()
            .flat_map(|thread| thread.runs.iter())
            .flat_map(|run| {
                run.attachments
                    .iter()
                    .chain(run.steering.iter().flat_map(|message| &message.attachments))
            }),
        inputs,
    )
}

pub(crate) fn claim_for_client<'a>(
    uploads: &'a Uploads,
    client: &str,
    inputs: Vec<Value>,
) -> io::Result<Claims<'a>> {
    claim_for_queue_edit(uploads, client, inputs, &[])
}

pub(crate) fn claim_for_queue_edit<'a>(
    uploads: &'a Uploads,
    client: &str,
    inputs: Vec<Value>,
    existing: &[Attachment],
) -> io::Result<Claims<'a>> {
    let references = inputs
        .into_iter()
        .map(serde_json::from_value)
        .collect::<serde_json::Result<_>>()?;
    claim_for(
        uploads,
        &Owner::Client(client.into()),
        existing.iter(),
        references,
    )
    .map_err(|e| io::Error::other(e.into_message()))
}

fn claim_for<'a, 'b>(
    uploads: &'a Uploads,
    owner: &Owner,
    existing: impl Iterator<Item = &'b Attachment> + Clone,
    inputs: Vec<Reference>,
) -> Result<Claims<'a>> {
    if inputs.len() > MAX_ATTACHMENTS {
        return Err(Error::invalid("At most eight attachments are allowed."));
    }
    let mut entries = uploads.lock()?;
    let mut selected = Vec::new();
    let mut seen = HashSet::new();
    let mut attachments = Vec::new();
    for input in inputs {
        if !seen.insert(input.id) {
            return Err(Error::invalid("Duplicate attachment ID."));
        }
        let pending = entries.get(&input.id).filter(|entry| {
            &entry.owner == owner && entry.created.elapsed() < UPLOAD_TTL && entry.data.is_some()
        });
        let attachment = if let Some(entry) = pending {
            let actual = &entry.attachment;
            if actual.kind != input.kind
                || actual.name != input.name
                || actual.bytes != input.size_bytes
                || actual.mime_type.as_deref() != Some(input.mime_type.as_str())
            {
                return Err(Error::invalid(
                    "The attachment differs from the prepared upload.",
                ));
            }
            selected.push(input.id);
            actual
        } else {
            existing.clone().find(|file| file.id == input.id)
                .ok_or_else(|| Error::invalid("Attachments must be uploaded by the caller or already belong to the target thread."))?
        };
        attachments.push(attachment.clone());
    }
    let owned = selected
        .into_iter()
        .map(|id| entries.remove(&id).expect("validated upload"))
        .collect();
    Ok(Claims {
        registry: uploads,
        entries: owned,
        attachments,
    })
}

async fn send(context: &Context<'_>, input: Send) -> Result<Value> {
    if input.attachments.is_empty() {
        return Err(Error::invalid("At least one attachment is required."));
    }
    let target = context.thread_id(input.thread_id.as_deref());
    let thread = context
        .service
        .read(|workspace| context.write_thread(workspace, target).cloned())??;
    let claims = claim(context, Some(&thread), input.attachments)?;
    let text = input.message.unwrap_or_default();
    if text.encode_utf16().count() > 120_000 {
        return Err(Error::invalid("message is too long"));
    }
    let id = Uuid::new_v4().to_string();
    let result = context
        .service
        .deliver(
            target,
            Prompt {
                id: id.clone(),
                text,
                attachments: claims.attachments.clone(),
                model: None,
                options: threads::defaults(&thread),
                output_schema: None,
            },
            Default::default(),
            false,
            |workspace| context.write_thread(workspace, target).map(|_| ()),
        )
        .await?;
    claims.keep();
    Ok(json!({"threadId":target,"messageId":id,"runId":result.run_id,"status":result.status}))
}
