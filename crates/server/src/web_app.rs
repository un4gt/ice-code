use std::path::{Component, PathBuf};

use actix_files::NamedFile;
use actix_web::{Error, HttpRequest, HttpResponse, http::header, web};

use crate::ServerState;

mod brand;

pub(super) static BUNDLED: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

fn embedded(key: &str) -> Option<&'static [u8]> {
    BUNDLED
        .binary_search_by_key(&key, |(name, _)| *name)
        .ok()
        .map(|i| BUNDLED[i].1)
}

pub(super) async fn file(
    request: HttpRequest,
    path: web::Path<String>,
    state: web::Data<ServerState>,
) -> Result<HttpResponse, Error> {
    let relative = PathBuf::from(path.into_inner());
    if !relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
        || ["api", "oauth", "ws", ".well-known", "mcp"]
            .iter()
            .any(|prefix| relative.starts_with(prefix))
    {
        return Ok(HttpResponse::NotFound().finish());
    }

    if let Some((content_type, bytes)) = brand::asset(&relative) {
        let mut response = HttpResponse::Ok()
            .content_type(content_type)
            .body(web::Bytes::from_static(bytes));
        set_asset_headers(&mut response, false);
        return Ok(response);
    }

    let accepts_html = request
        .headers()
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|accept| {
            accept
                .split(',')
                .any(|value| value.trim().starts_with("text/html"))
        });
    let use_index = relative.as_os_str().is_empty()
        || (accepts_html && !relative.starts_with("assets") && relative.extension().is_none());
    if let Some(dev_url) = &state.dev_url
        && use_index
    {
        let mut redirect = dev_url.clone();
        redirect.set_path(request.path());
        redirect.set_query(request.uri().query());
        return Ok(HttpResponse::TemporaryRedirect()
            .insert_header((header::LOCATION, redirect.as_str()))
            .finish());
    }
    if state.web_dir.is_none() && state.dev_url.is_none() {
        if relative == std::path::Path::new("pair") && BUNDLED.is_empty() {
            return Ok(HttpResponse::Ok()
                .insert_header((header::CACHE_CONTROL, "no-store"))
                .insert_header(("Referrer-Policy", "no-referrer"))
                .content_type("text/html; charset=utf-8")
                .body(include_str!("web_app/pair.html")));
        }
        let key = relative
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        let (name, bytes) = if let Some(bytes) = embedded(&key) {
            (key.as_str(), bytes)
        } else if use_index && let Some(index) = embedded("index.html") {
            ("index.html", index)
        } else if use_index && BUNDLED.is_empty() {
            let mut response = HttpResponse::Ok()
                .content_type("text/html; charset=utf-8")
                .body(include_str!("web_app/landing.html"));
            set_asset_headers(&mut response, true);
            return Ok(response);
        } else {
            return Ok(HttpResponse::NotFound().finish());
        };
        let mut response = HttpResponse::Ok()
            .content_type(mime_guess::from_path(name).first_or_octet_stream().as_ref())
            .body(web::Bytes::from_static(bytes));
        set_asset_headers(&mut response, name.ends_with(".html"));
        return Ok(response);
    }
    let file = web::block(move || {
        let Some(web_dir) = &state.web_dir else {
            return Ok(None);
        };
        let path = match web_dir.join(relative).canonicalize() {
            Ok(path) if path.is_file() => Some(path),
            _ if use_index => web_dir.join("index.html").canonicalize().ok(),
            _ => None,
        };
        path.filter(|path| path.starts_with(web_dir))
            .map(NamedFile::open)
            .transpose()
    })
    .await??;
    let Some(file) = file else {
        return Ok(HttpResponse::NotFound().finish());
    };
    let is_html = file
        .path()
        .extension()
        .is_some_and(|extension| extension == "html");
    let mut response = file.into_response(&request);
    set_asset_headers(&mut response, is_html);
    Ok(response)
}

fn set_asset_headers(response: &mut HttpResponse, is_html: bool) {
    if is_html {
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            header::HeaderValue::from_static("frame-ancestors 'none'"),
        );
    }
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
}
