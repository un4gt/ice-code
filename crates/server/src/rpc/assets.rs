//! Short-lived signed URLs for attachments, project favicons, and workspace media previews.

use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, UNIX_EPOCH},
};

use actix_web::{HttpRequest, HttpResponse, http::header, web};
use ice::orchestration::Attachment;
use ice_workspace::files::ThreadImage;
use image::ImageReader;
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{ServerState, auth};

use super::commands::{decode, missing};

const ASSET_TTL: Duration = Duration::from_secs(600);
const MAX_ASSET_BYTES: u64 = 64 * 1024 * 1024;
const MAX_GRANTS: usize = 4096;

#[derive(Default)]
pub(crate) struct AssetRegistry {
    grants: Mutex<HashMap<String, GrantedAsset>>,
}

#[derive(Clone)]
enum AssetFile {
    Contained {
        root: PathBuf,
        relative_path: PathBuf,
    },
    ThreadImage(ThreadImage),
}

struct GrantedAsset {
    file: AssetFile,
    url_name: String,
    download_name: String,
    mime_type: String,
    inline: bool,
    created: Instant,
}

#[derive(Deserialize)]
struct CreateUrlInput {
    resource: AssetResource,
}

#[derive(Deserialize)]
#[serde(tag = "_tag", rename_all = "kebab-case")]
enum AssetResource {
    #[serde(rename_all = "camelCase")]
    Attachment {
        attachment_id: String,
        file_name: Option<String>,
        mime_type: Option<String>,
        disposition: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    ProjectFavicon { cwd: String, path: Option<String> },
    #[serde(rename_all = "camelCase")]
    WorkspaceFile { thread_id: String, path: String },
    #[serde(rename_all = "camelCase")]
    WorkspaceDownload { thread_id: String, path: String },
    #[serde(rename_all = "camelCase")]
    MediaFile {
        thread_id: String,
        path: String,
        disposition: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    DraftWorkspaceFile { cwd: String, path: String },
    #[serde(other)]
    Unsupported,
}

struct AssetLookup {
    file: AssetFile,
    mime_type: String,
    download_name: String,
    inline: bool,
}

impl AssetRegistry {
    fn lock(&self) -> io::Result<std::sync::MutexGuard<'_, HashMap<String, GrantedAsset>>> {
        self.grants
            .lock()
            .map_err(|_| io::Error::other("The asset registry is unavailable"))
    }

    fn mint(&self, grant: GrantedAsset) -> io::Result<(String, i64)> {
        let token = Uuid::new_v4().simple().to_string();
        let url_name = grant.url_name.clone();
        let mut grants = self.lock()?;
        grants.retain(|_, entry| entry.created.elapsed() < ASSET_TTL);
        if grants.len() >= MAX_GRANTS
            && let Some(oldest) = grants
                .iter()
                .min_by_key(|(_, entry)| entry.created)
                .map(|(key, _)| key.clone())
        {
            grants.remove(&oldest);
        }
        grants.insert(token.clone(), grant);
        let expires_at = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000
            + ASSET_TTL.as_millis() as i128;
        Ok((format!("/api/assets/{token}/{url_name}"), expires_at as i64))
    }

    fn lookup(&self, token: &str, name: &str) -> io::Result<Option<AssetLookup>> {
        let mut grants = self.lock()?;
        grants.retain(|_, entry| entry.created.elapsed() < ASSET_TTL);
        let Some(entry) = grants.get(token) else {
            return Ok(None);
        };
        if entry.url_name != name {
            return Ok(None);
        }
        Ok(Some(AssetLookup {
            file: entry.file.clone(),
            mime_type: entry.mime_type.clone(),
            download_name: entry.download_name.clone(),
            inline: entry.inline,
        }))
    }
}

pub(super) async fn create_url(
    state: &ServerState,
    client: &auth::Client,
    payload: Value,
) -> io::Result<Value> {
    let input: CreateUrlInput = decode(payload)?;
    let needs_filesystem = !matches!(input.resource, AssetResource::Attachment { .. });
    if needs_filesystem && !client.allows("filesystem:read") {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Permission required: filesystem:read",
        ));
    }
    let resolved = match input.resource {
        AssetResource::Attachment {
            attachment_id,
            file_name,
            mime_type,
            disposition,
        } => resolve_attachment(
            state,
            &client.id,
            &attachment_id,
            file_name,
            mime_type,
            disposition,
        )?,
        AssetResource::ProjectFavicon { cwd, path } => {
            let root_and_path = resolve_project_favicon_root(state, &cwd, path.as_deref())?;
            actix_web::web::block(move || inspect_favicon(root_and_path.0, root_and_path.1))
                .await
                .map_err(io::Error::other)??
        }
        AssetResource::WorkspaceFile { thread_id, path } => {
            thread_media(state, &thread_id, path, true).await?
        }
        AssetResource::WorkspaceDownload { thread_id, path } => {
            let root = thread_root(state, &thread_id)?;
            actix_web::web::block(move || {
                let (root, file, relative) = resolve_contained_file(&root, &path)?;
                inspect_file_asset(
                    root,
                    file,
                    relative,
                    "application/octet-stream".into(),
                    false,
                )
            })
            .await
            .map_err(io::Error::other)??
        }
        AssetResource::MediaFile {
            thread_id,
            path,
            disposition,
        } => {
            thread_media(
                state,
                &thread_id,
                path,
                disposition.as_deref() != Some("attachment"),
            )
            .await?
        }
        AssetResource::DraftWorkspaceFile { cwd, path } => {
            let root = super::known_cwd_root(state, &cwd)?;
            actix_web::web::block(move || inspect_workspace_media(root, &path, true))
                .await
                .map_err(io::Error::other)??
        }
        AssetResource::Unsupported => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "This asset resource kind is not supported by ice-server",
            ));
        }
    };

    let (relative_url, expires_at) = state.assets.mint(GrantedAsset {
        file: resolved.file,
        url_name: resolved.url_name,
        download_name: resolved.download_name,
        mime_type: resolved.mime_type,
        inline: resolved.inline,
        created: Instant::now(),
    })?;

    let mut result = json!({
        "relativeUrl": relative_url,
        "expiresAt": expires_at,
    });
    if let Some(source_path) = resolved.source_path {
        result["sourcePath"] = json!(source_path);
    }
    if let Some((width, height)) = resolved.image_dimensions {
        result["imageDimensions"] = json!({ "width": width, "height": height });
    }
    if let Some(revision) = resolved.file_revision {
        result["fileRevision"] = json!(revision);
    }
    Ok(result)
}

pub(crate) async fn serve(
    request: HttpRequest,
    path: web::Path<(String, String)>,
    state: web::Data<ServerState>,
) -> actix_web::Result<HttpResponse> {
    let _ = request;
    let (token, name) = path.into_inner();
    let Some(AssetLookup {
        file,
        mime_type,
        download_name,
        inline,
    }) = state
        .assets
        .lookup(&token, &name)
        .map_err(actix_web::error::ErrorInternalServerError)?
    else {
        return Ok(HttpResponse::NotFound().finish());
    };
    let Ok(Ok(bytes)) = actix_web::web::block(move || read_asset(file)).await else {
        return Ok(HttpResponse::NotFound().finish());
    };
    let normalized_mime = normalize_mime_type(&mime_type);
    let content_type = if normalized_mime == "text/plain" {
        "text/plain; charset=utf-8"
    } else {
        normalized_mime.as_str()
    };
    let disposition = if inline && is_safe_inline_mime(&normalized_mime) {
        format!(
            "inline; filename=\"{}\"",
            sanitize_header_filename(&download_name)
        )
    } else {
        format!(
            "attachment; filename=\"{}\"",
            sanitize_header_filename(&download_name)
        )
    };
    let mut response = HttpResponse::Ok();
    response
        .insert_header((header::CONTENT_TYPE, content_type))
        .insert_header((header::CONTENT_DISPOSITION, disposition))
        .insert_header((header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .insert_header((header::CACHE_CONTROL, "private, max-age=300"));
    if needs_csp_sandbox(&normalized_mime) {
        response.insert_header((
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        ));
    }
    Ok(response.body(bytes))
}

struct ResolvedAsset {
    file: AssetFile,
    url_name: String,
    download_name: String,
    mime_type: String,
    inline: bool,
    source_path: Option<String>,
    image_dimensions: Option<(u32, u32)>,
    file_revision: Option<String>,
}

fn resolve_attachment(
    state: &ServerState,
    client_id: &str,
    attachment_id: &str,
    requested_name: Option<String>,
    requested_mime: Option<String>,
    disposition: Option<String>,
) -> io::Result<ResolvedAsset> {
    let id = Uuid::parse_str(attachment_id.trim())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid attachment ID"))?;
    let persisted = state.orchestration.read(|ws| {
        ws.threads
            .values()
            .flat_map(|thread| {
                thread
                    .runs
                    .iter()
                    .chain(thread.queued.iter().map(|q| &q.run))
            })
            .flat_map(|run| {
                run.attachments
                    .iter()
                    .chain(run.steering.iter().flat_map(|m| m.attachments.iter()))
            })
            .find(|file| file.id == id)
            .cloned()
    })?;
    let attachment = match persisted {
        Some(file) => file,
        None => state
            .orchestration
            .uploads
            .uploaded_attachment(id, client_id)?
            .ok_or_else(|| missing("Attachment"))?,
    };
    let root = state.orchestration.attachment_root();
    let path = crate::local::attachments::original(&root, &attachment)
        .ok_or_else(|| missing("Attachment"))?;
    inspect_resolved_attachment(
        root,
        path,
        &attachment,
        requested_name,
        requested_mime,
        disposition,
    )
}

fn inspect_resolved_attachment(
    root: PathBuf,
    path: PathBuf,
    attachment: &Attachment,
    requested_name: Option<String>,
    requested_mime: Option<String>,
    disposition: Option<String>,
) -> io::Result<ResolvedAsset> {
    let canonical_root = root.canonicalize().map_err(|_| missing("Attachment"))?;
    let canonical_path = path.canonicalize().map_err(|_| missing("Attachment"))?;
    let relative_path = strip_normal_relative(&canonical_root, &canonical_path)
        .map_err(|_| missing("Attachment"))?;
    let metadata = fs::metadata(&canonical_path).map_err(|_| missing("Attachment"))?;
    if !metadata.is_file() || metadata.len() > MAX_ASSET_BYTES {
        return Err(missing("Attachment"));
    }
    let download_name = requested_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty() && crate::local::attachments::valid_name(name))
        .unwrap_or(&attachment.name)
        .to_owned();
    let raw_mime = attachment
        .mime_type
        .clone()
        .or_else(|| requested_mime.filter(|m| !m.trim().is_empty()))
        .unwrap_or_else(|| mime_for_path(&canonical_path).to_owned());
    let mime_type = normalize_mime_type(&raw_mime);
    let inline = match disposition.as_deref() {
        Some("attachment") => false,
        Some("inline") => true,
        _ => is_safe_inline_mime(&mime_type),
    };
    let image_dimensions = read_image_dimensions(&mime_type, || fs::File::open(&canonical_path));
    Ok(ResolvedAsset {
        file: AssetFile::Contained {
            root: canonical_root,
            relative_path,
        },
        url_name: safe_url_name(&download_name),
        download_name,
        mime_type,
        inline,
        source_path: None,
        image_dimensions,
        file_revision: file_revision(&metadata),
    })
}

fn resolve_project_favicon_root(
    state: &ServerState,
    cwd: &str,
    hint_path: Option<&str>,
) -> io::Result<(PathBuf, String)> {
    let requested = PathBuf::from(cwd.trim());
    let canonical_cwd = requested.canonicalize().unwrap_or(requested);
    state
        .orchestration
        .read(|ws| {
            let project = ws
                .projects
                .values()
                .find(|project| {
                    project
                        .root
                        .canonicalize()
                        .unwrap_or_else(|_| project.root.clone())
                        == canonical_cwd
                })
                .or_else(|| {
                    ws.threads
                        .values()
                        .find(|thread| {
                            thread.metadata.worktree_path.as_ref().is_some_and(|wt| {
                                wt.canonicalize().unwrap_or_else(|_| wt.clone()) == canonical_cwd
                            })
                        })
                        .and_then(|thread| ws.projects.get(&thread.project_id))
                })?;
            let favicon = project
                .favicon_path
                .as_deref()
                .or(hint_path)
                .map(str::trim)
                .filter(|p| !p.is_empty())?;
            Some((project.root.clone(), favicon.to_owned()))
        })?
        .ok_or_else(|| missing("Project favicon"))
}

fn thread_root(state: &ServerState, thread_id: &str) -> io::Result<PathBuf> {
    state
        .orchestration
        .read(|ws| {
            let thread = ws.threads.get(thread_id)?;
            thread
                .metadata
                .worktree_path
                .clone()
                .or_else(|| ws.projects.get(&thread.project_id).map(|p| p.root.clone()))
        })?
        .ok_or_else(|| missing("Thread"))
}

async fn thread_media(
    state: &ServerState,
    thread_id: &str,
    path: String,
    inline: bool,
) -> io::Result<ResolvedAsset> {
    let requested = Path::new(&path);
    if requested.is_absolute()
        && let Some(image) = state.orchestration.read(|ws| {
            let thread = ws.threads.get(thread_id)?;
            let directories = state.orchestration.thread_image_directories(thread);
            ThreadImage::resolve(&directories, requested)
        })?
    {
        return web::block(move || inspect_thread_image(image, &path, inline))
            .await
            .map_err(io::Error::other)?;
    }
    let root = thread_root(state, thread_id)?;
    web::block(move || inspect_workspace_media(root, &path, inline))
        .await
        .map_err(io::Error::other)?
}

fn inspect_thread_image(image: ThreadImage, path: &str, inline: bool) -> io::Result<ResolvedAsset> {
    let file = image.open().map_err(|_| missing("Asset"))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_ASSET_BYTES {
        return Err(missing("Asset"));
    }
    let path = Path::new(path);
    let download_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| missing("Asset"))?
        .to_owned();
    let mime_type = normalize_mime_type(mime_for_path(path));
    Ok(ResolvedAsset {
        file: AssetFile::ThreadImage(image),
        url_name: safe_url_name(&download_name),
        download_name,
        image_dimensions: read_image_dimensions(&mime_type, || Ok(file)),
        mime_type,
        inline,
        source_path: None,
        file_revision: file_revision(&metadata),
    })
}

fn inspect_favicon(root: PathBuf, relative_or_abs: String) -> io::Result<ResolvedAsset> {
    let (canonical_root, path, relative_path) = resolve_contained_file(&root, &relative_or_abs)?;
    let mime_type = normalize_mime_type(mime_for_path(&path));
    if !mime_type.starts_with("image/") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Only image files can be used as a project favicon",
        ));
    }
    inspect_file_asset(canonical_root, path, relative_path, mime_type, true)
}

fn inspect_workspace_media(
    root: PathBuf,
    relative_or_abs: &str,
    inline: bool,
) -> io::Result<ResolvedAsset> {
    let (canonical_root, path, relative_path) = resolve_contained_file(&root, relative_or_abs)?;
    let mime_type = normalize_mime_type(mime_for_path(&path));
    if !is_previewable_media_mime(&mime_type) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Only images, videos, audio, HTML, and PDF files can be previewed",
        ));
    }
    inspect_file_asset(canonical_root, path, relative_path, mime_type, inline)
}

fn inspect_file_asset(
    canonical_root: PathBuf,
    path: PathBuf,
    relative_path: PathBuf,
    mime_type: String,
    inline: bool,
) -> io::Result<ResolvedAsset> {
    let metadata = fs::metadata(&path).map_err(|_| missing("Asset"))?;
    if !metadata.is_file() || metadata.len() > MAX_ASSET_BYTES {
        return Err(missing("Asset"));
    }
    let download_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("asset")
        .to_owned();
    let source_path = {
        let rel = relative_path.to_string_lossy().replace('\\', "/");
        (!rel.is_empty()).then_some(rel)
    };
    let image_dimensions = read_image_dimensions(&mime_type, || fs::File::open(&path));
    Ok(ResolvedAsset {
        file: AssetFile::Contained {
            root: canonical_root,
            relative_path,
        },
        url_name: safe_url_name(&download_name),
        download_name,
        mime_type,
        inline,
        source_path,
        image_dimensions,
        file_revision: file_revision(&metadata),
    })
}

fn resolve_contained_file(
    root: &Path,
    path_input: &str,
) -> io::Result<(PathBuf, PathBuf, PathBuf)> {
    let trimmed = path_input.trim();
    if trimmed.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Asset path cannot be empty",
        ));
    }
    let canonical_root = root.canonicalize()?;
    let candidate = if Path::new(trimmed).is_absolute() {
        PathBuf::from(trimmed)
    } else {
        canonical_root.join(trimmed)
    };
    let canonical_file = candidate.canonicalize().map_err(|_| missing("Asset"))?;
    let relative_path = strip_normal_relative(&canonical_root, &canonical_file)?;
    Ok((canonical_root, canonical_file, relative_path))
}

fn strip_normal_relative(canonical_root: &Path, canonical_file: &Path) -> io::Result<PathBuf> {
    let relative = canonical_file.strip_prefix(canonical_root).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Workspace file path must be inside the project root",
        )
    })?;
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Workspace file path must be inside the project root",
        ));
    }
    Ok(relative.to_owned())
}

fn read_asset(asset: AssetFile) -> io::Result<Vec<u8>> {
    let file = match asset {
        AssetFile::Contained {
            root,
            relative_path,
        } => open_contained_file(&root, &relative_path)?,
        AssetFile::ThreadImage(image) => image.open()?,
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_ASSET_BYTES {
        return Err(missing("Asset"));
    }
    let mut bytes = Vec::with_capacity(metadata.len().min(MAX_ASSET_BYTES) as usize);
    file.take(MAX_ASSET_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(missing("Asset"));
    }
    Ok(bytes)
}

#[cfg(unix)]
fn open_contained_file(root: &Path, relative_path: &Path) -> io::Result<fs::File> {
    use rustix::fs::{CWD, Mode, OFlags, openat};

    let segments: Vec<&std::ffi::OsStr> = relative_path
        .components()
        .map(|component| match component {
            Component::Normal(segment) => Ok(segment),
            _ => Err(missing("Asset")),
        })
        .collect::<io::Result<_>>()?;
    let Some((leaf, parents)) = segments.split_last() else {
        return Err(missing("Asset"));
    };
    let mut dir = openat(
        CWD,
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    for segment in parents {
        dir = openat(
            &dir,
            *segment,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?;
    }
    let fd = openat(
        &dir,
        *leaf,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    Ok(fs::File::from(fd))
}

#[cfg(windows)]
fn open_contained_file(root: &Path, relative_path: &Path) -> io::Result<fs::File> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_TYPE_DISK, GetFileType,
    };

    if relative_path.as_os_str().is_empty()
        || !relative_path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(missing("Asset"));
    }
    let root_handle = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)?;
    let final_root = windows_final_path(&root_handle)?;
    let file = fs::File::open(root.join(relative_path))?;
    // SAFETY: `file` is a valid open Windows file handle for the duration of this call.
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
        return Err(missing("Asset"));
    }
    let final_file = windows_final_path(&file)?;
    if !windows_path_within(&final_file, &final_root) {
        return Err(missing("Asset"));
    }
    Ok(file)
}

#[cfg(windows)]
fn windows_final_path(file: &fs::File) -> io::Result<PathBuf> {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStringExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };

    let handle = file.as_raw_handle();
    let flags = FILE_NAME_NORMALIZED | VOLUME_NAME_DOS;
    // SAFETY: passing null buffer with length 0 queries the required UTF-16 buffer length.
    let required = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, flags) };
    if required == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0u16; required as usize];
    // SAFETY: `buffer` has length `required` UTF-16 code units.
    let written =
        unsafe { GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), required, flags) };
    if written == 0 || written >= required {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(
        &buffer[..written as usize],
    )))
}

#[cfg(windows)]
fn windows_path_within(candidate: &Path, root: &Path) -> bool {
    let mut root_parts = root.components();
    let mut candidate_parts = candidate.components();
    loop {
        match (root_parts.next(), candidate_parts.next()) {
            (None, Some(_)) => return true,
            (None, None) | (Some(_), None) => return false,
            (Some(a), Some(b)) => {
                if a.as_os_str().to_string_lossy().to_lowercase()
                    != b.as_os_str().to_string_lossy().to_lowercase()
                {
                    return false;
                }
            }
        }
    }
}

#[cfg(not(any(unix, windows)))]
fn open_contained_file(root: &Path, relative_path: &Path) -> io::Result<fs::File> {
    let canonical_root = root.canonicalize()?;
    let canonical_file = canonical_root.join(relative_path).canonicalize()?;
    strip_normal_relative(&canonical_root, &canonical_file)?;
    fs::File::open(&canonical_file)
}

fn read_image_dimensions(
    mime_type: &str,
    open: impl FnOnce() -> io::Result<fs::File>,
) -> Option<(u32, u32)> {
    if !matches!(
        mime_type,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/bmp" | "image/x-icon"
    ) {
        return None;
    }
    ImageReader::new(io::BufReader::new(open().ok()?))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
        .filter(|(w, h)| *w > 0 && *h > 0)
}

fn file_revision(metadata: &fs::Metadata) -> Option<String> {
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis();
    Some(format!("{modified}:{}", metadata.len()))
}

fn safe_url_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.starts_with('.')
        || trimmed.chars().all(|c| c == '.')
    {
        let ext = Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()));
        match ext {
            Some(ext) => format!("asset.{ext}"),
            None => "asset".to_owned(),
        }
    } else {
        trimmed.chars().take(128).collect()
    }
}

fn sanitize_header_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|ch| !ch.is_control() && !matches!(ch, '"' | '\\' | '/' | '\r' | '\n'))
        .take(180)
        .collect();
    if cleaned.is_empty() {
        "asset".to_owned()
    } else {
        cleaned
    }
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html",
        "txt" | "md" => "text/plain; charset=utf-8",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

fn normalize_mime_type(raw: &str) -> String {
    let essence = raw
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let Some((kind, subtype)) = essence.split_once('/') else {
        return "application/octet-stream".to_owned();
    };
    if !is_mime_token(kind) || !is_mime_token(subtype) {
        return "application/octet-stream".to_owned();
    }
    format!("{kind}/{subtype}")
}

fn is_mime_token(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 64
        && part.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#' | b'$' | b'&' | b'^' | b'_' | b'.' | b'+' | b'-'
                )
        })
}

fn needs_csp_sandbox(mime: &str) -> bool {
    matches!(
        mime,
        "image/svg+xml"
            | "image/svg"
            | "text/html"
            | "application/xhtml+xml"
            | "text/xml"
            | "application/xml"
    ) || mime.ends_with("+xml")
}

fn is_previewable_media_mime(mime: &str) -> bool {
    mime.starts_with("image/")
        || mime.starts_with("video/")
        || mime.starts_with("audio/")
        || matches!(mime, "application/pdf" | "text/html")
}

fn is_safe_inline_mime(mime: &str) -> bool {
    mime.starts_with("image/")
        || mime.starts_with("video/")
        || mime.starts_with("audio/")
        || mime == "application/pdf"
}
