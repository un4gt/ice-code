use std::{io, time::Duration};

use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, header, redirect};
use serde::{Deserialize, de::DeserializeOwned};
use url::Url;

pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_JSON_BYTES: usize = 64 * 1024 * 1024;

pub(super) struct Api {
    client: Client,
    origin: Url,
    password: String,
}

impl Api {
    pub(super) fn new(address: &str, password: String) -> io::Result<Self> {
        let origin = Url::parse(address).map_err(|_| protocol("Invalid OpenCode readiness URL"))?;
        if origin.scheme() != "http"
            || origin.host_str() != Some("127.0.0.1")
            || origin.port().is_none_or(|port| port == 0)
            || origin.path() != "/"
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
        {
            return Err(protocol(
                "OpenCode readiness URL must be a loopback HTTP origin",
            ));
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .build()
            .map_err(transport)?;
        Ok(Self {
            client,
            origin,
            password,
        })
    }

    pub(super) fn request(&self, method: Method, segments: &[&str]) -> RequestBuilder {
        let mut url = self.origin.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().push("api").extend(segments);
        }
        self.client
            .request(method, url)
            .basic_auth("opencode", Some(&self.password))
    }

    pub(super) fn get(&self, segments: &[&str]) -> RequestBuilder {
        self.request(Method::GET, segments)
    }

    pub(super) async fn data<T: DeserializeOwned>(&self, request: RequestBuilder) -> io::Result<T> {
        #[derive(Deserialize)]
        struct Data<T> {
            data: T,
        }
        Ok(Self::json::<Data<T>>(request).await?.data)
    }

    pub(super) async fn json<T: DeserializeOwned>(request: RequestBuilder) -> io::Result<T> {
        let mut response = Self::send(
            request
                .header(header::ACCEPT, "application/json")
                .timeout(REQUEST_TIMEOUT),
        )
        .await?;
        if !content_type(&response, "application/json") {
            return Err(protocol(
                "OpenCode returned a response without a JSON content type",
            ));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if body.len() + chunk.len() > MAX_JSON_BYTES {
                return Err(protocol("OpenCode JSON response exceeded the size limit"));
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    pub(super) async fn empty(request: RequestBuilder) -> io::Result<()> {
        let response = Self::send(request.timeout(REQUEST_TIMEOUT)).await?;
        if response.status() != StatusCode::NO_CONTENT {
            return Err(protocol("OpenCode did not return the expected HTTP 204"));
        }
        Ok(())
    }

    pub(super) async fn send(request: RequestBuilder) -> io::Result<Response> {
        let response = request.send().await.map_err(transport)?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let kind = match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => io::ErrorKind::PermissionDenied,
            StatusCode::NOT_FOUND => io::ErrorKind::NotFound,
            StatusCode::CONFLICT => io::ErrorKind::AlreadyExists,
            status if status.is_client_error() => io::ErrorKind::InvalidInput,
            _ => io::ErrorKind::ConnectionAborted,
        };
        // An error response can contain a provider URL, credentials, or HTML.
        Err(io::Error::new(
            kind,
            format!("OpenCode API returned HTTP {status}"),
        ))
    }
}

pub(super) fn content_type(response: &Response, expected: &str) -> bool {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case(expected))
}

pub(super) fn transport(error: reqwest::Error) -> io::Error {
    let kind = if error.is_timeout() {
        io::ErrorKind::TimedOut
    } else {
        io::ErrorKind::ConnectionAborted
    };
    io::Error::new(kind, error.without_url())
}

pub(super) fn protocol(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
