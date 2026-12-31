//! Asynchronous HTTP transport shared by desktop and server.
use std::{
    error::Error as _,
    future::Future,
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
pub use hyper::{Method, StatusCode, header};
use hyper_http_proxy::{Intercept, Proxy, ProxyConnector};
use hyper_tls::HttpsConnector;
use hyper_util::{
    client::{
        legacy::{Client as Pool, connect::HttpConnector},
        proxy::matcher::Matcher,
    },
    rt::{TokioExecutor, TokioTimer},
};
use serde::Serialize;
use tokio::time::{Instant, timeout_at};
use tower_service::Service;
use url::Url;

#[cfg(test)]
mod tests;

type Connector = ProxyConnector<HttpsConnector<HttpConnector>>;
type HttpPool = Pool<HttpConnection, Full<Bytes>>;

#[derive(Clone)]
struct HttpConnection {
    inner: Connector,
    proxies: Option<Arc<Matcher>>,
    timeout: Option<Duration>,
}

impl Service<hyper::Uri> for HttpConnection {
    type Response = <Connector as Service<hyper::Uri>>::Response;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<Self::Response>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, uri: hyper::Uri) -> Self::Future {
        let mut connector = self.inner.clone();
        if let Some(proxy) = self.proxies.as_ref().and_then(|m| m.intercept(&uri)) {
            if !matches!(proxy.uri().scheme_str(), Some("http" | "https")) {
                return Box::pin(async {
                    Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Unsupported HTTP proxy scheme",
                    ))
                });
            }
            let mut tunnel = Proxy::new(Intercept::All, proxy.uri().clone());
            if let Some(auth) = proxy.basic_auth() {
                tunnel.set_header(header::PROXY_AUTHORIZATION, auth.clone());
            }
            connector.add_proxy(tunnel);
        }
        let connecting = connector.call(uri);
        let timeout = self.timeout;
        Box::pin(async move { limited(None, timeout, connecting).await })
    }
}

#[derive(Default)]
pub struct Options {
    pub connect_timeout: Option<Duration>,
    pub read_timeout: Option<Duration>,
    pub timeout: Option<Duration>,
    pub https_only: bool,
    /// Follow redirects for unauthenticated downloads.
    pub follow_redirects: bool,
    pub use_env_proxy: bool,
}

pub struct Client {
    options: Options,
    pool: HttpPool,
    proxies: Option<Arc<Matcher>>,
    forwarded_host: Option<String>,
}

impl Client {
    pub fn new(options: Options) -> io::Result<Self> {
        let tls = native_tls::TlsConnector::new().map_err(io::Error::other)?;
        let mut tcp = HttpConnector::new();
        tcp.enforce_http(false);
        let https = HttpsConnector::from((tcp, tls.clone().into()));
        let mut connector = ProxyConnector::unsecured(https);
        connector.set_tls(Some(tls));
        let proxies = options.use_env_proxy.then(|| Arc::new(Matcher::from_env()));
        let pool = Pool::builder(TokioExecutor::new())
            .pool_timer(TokioTimer::new())
            .build(HttpConnection {
                inner: connector,
                proxies: proxies.clone(),
                timeout: options.connect_timeout,
            });
        Ok(Self {
            pool,
            proxies,
            options,
            forwarded_host: None,
        })
    }

    /// Keep the listener's authority while dialing the local end of an SSH tunnel.
    pub fn loopback(timeout: Duration, remote_port: u16) -> io::Result<Self> {
        let mut client = Self::new(Options {
            timeout: Some(timeout),
            ..Options::default()
        })?;
        client.forwarded_host = Some(format!("127.0.0.1:{remote_port}"));
        Ok(client)
    }

    pub fn request(&self, method: Method, url: impl AsRef<str>) -> Request<'_> {
        let mut builder = hyper::Request::builder().method(method);
        if let Some(host) = &self.forwarded_host {
            builder = builder.header(header::HOST, host);
        }
        Request {
            client: self,
            builder,
            url: Url::parse(url.as_ref()).map_err(io::Error::other),
            body: Ok(Bytes::new()),
            timeout: self.options.timeout,
        }
    }

    pub fn get(&self, url: impl AsRef<str>) -> Request<'_> {
        self.request(Method::GET, url)
    }

    async fn execute(
        &self,
        mut request: hyper::Request<Full<Bytes>>,
    ) -> io::Result<hyper::Response<Incoming>> {
        // CONNECT sends these credentials during the tunnel handshake. Only a
        // plain HTTP proxy request needs them on the application request.
        if request.uri().scheme_str() == Some("http")
            && let Some(proxy) = self
                .proxies
                .as_ref()
                .and_then(|m| m.intercept(request.uri()))
            && let Some(auth) = proxy.basic_auth()
        {
            request
                .headers_mut()
                .insert(header::PROXY_AUTHORIZATION, auth.clone());
        }
        self.pool.request(request).await.map_err(|error| {
            let timed_out = std::iter::successors(error.source(), |&e| e.source())
                .filter_map(|e| e.downcast_ref::<io::Error>())
                .any(|e| e.kind() == io::ErrorKind::TimedOut);
            let kind = if timed_out {
                io::ErrorKind::TimedOut
            } else {
                io::ErrorKind::ConnectionAborted
            };
            io::Error::new(kind, error)
        })
    }
}

pub struct Request<'a> {
    client: &'a Client,
    builder: hyper::http::request::Builder,
    url: io::Result<Url>,
    body: io::Result<Bytes>,
    timeout: Option<Duration>,
}

impl Request<'_> {
    pub fn header(mut self, name: impl AsRef<str>, value: impl AsRef<str>) -> Self {
        self.builder = self.builder.header(name.as_ref(), value.as_ref());
        self
    }

    pub fn body(mut self, data: Vec<u8>) -> Self {
        self.body = Ok(Bytes::from(data));
        self
    }

    pub fn json(mut self, value: &impl Serialize) -> Self {
        self.body = serde_json::to_vec(value)
            .map(Bytes::from)
            .map_err(io::Error::other);
        self.header(header::CONTENT_TYPE, "application/json")
    }

    pub fn query(mut self, pairs: &[(&str, impl AsRef<str>)]) -> Self {
        if let Ok(url) = &mut self.url {
            url.query_pairs_mut()
                .extend_pairs(pairs.iter().map(|(k, v)| (*k, v.as_ref())));
        }
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    pub async fn send(self) -> io::Result<Response> {
        let options = &self.client.options;
        let deadline = self.timeout.map(|duration| Instant::now() + duration);
        let mut url = self.url?;
        if self.client.forwarded_host.is_some()
            && (url.scheme() != "http" || url.host_str() != Some("127.0.0.1"))
        {
            return Err(io::Error::other("Expected a loopback tunnel URL"));
        }
        let mut request = self
            .builder
            .body(Full::new(self.body?))
            .map_err(io::Error::other)?;
        if !url.username().is_empty() || url.password().is_some() {
            let username = percent_encoding::percent_decode_str(url.username())
                .decode_utf8()
                .map_err(io::Error::other)?;
            let password = percent_encoding::percent_decode_str(url.password().unwrap_or_default())
                .decode_utf8()
                .map_err(io::Error::other)?;
            let auth = format!(
                "Basic {}",
                STANDARD.encode(format!("{username}:{password}"))
            );
            request
                .headers_mut()
                .entry(header::AUTHORIZATION)
                .or_insert(auth.parse().map_err(io::Error::other)?);
        }
        let mut redirects = 0;
        loop {
            if !matches!(url.scheme(), "http" | "https")
                || (options.https_only && url.scheme() != "https")
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Unsupported HTTP URL scheme",
                ));
            }
            // Never put URL userinfo on the wire, including redirect targets.
            url.set_username("")
                .map_err(|_| io::Error::other("Invalid HTTP credentials"))?;
            url.set_password(None)
                .map_err(|_| io::Error::other("Invalid HTTP credentials"))?;
            url.set_fragment(None);
            *request.uri_mut() = url.as_str().parse().map_err(io::Error::other)?;
            let response = limited(
                deadline,
                options.read_timeout,
                self.client.execute(request.clone()),
            )
            .await?;
            let status = response.status();
            if options.follow_redirects
                && request.method() == Method::GET
                && matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
                && let Some(location) = response.headers().get(header::LOCATION)
                && let Some(next) = location
                    .to_str()
                    .ok()
                    .and_then(|value| url.join(value).ok())
            {
                if redirects == 10 {
                    return Err(io::Error::other("Too many HTTP redirects"));
                }
                if url.origin() != next.origin() {
                    request.headers_mut().remove(header::AUTHORIZATION);
                    request.headers_mut().remove(header::COOKIE);
                }
                redirects += 1;
                url = next;
                continue;
            }
            return Ok(Response {
                inner: response,
                url,
                deadline,
                read_timeout: options.read_timeout,
            });
        }
    }
}

async fn limited<T>(
    deadline: Option<Instant>,
    read_timeout: Option<Duration>,
    future: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    let read_deadline = read_timeout.map(|duration| Instant::now() + duration);
    match deadline.into_iter().chain(read_deadline).min() {
        Some(end) => timeout_at(end, future)
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?,
        None => future.await,
    }
}

pub struct Response {
    inner: hyper::Response<Incoming>,
    url: Url,
    deadline: Option<Instant>,
    read_timeout: Option<Duration>,
}

impl Response {
    pub fn status(&self) -> StatusCode {
        self.inner.status()
    }
    pub fn headers(&self) -> &header::HeaderMap {
        self.inner.headers()
    }
    pub fn url(&self) -> &Url {
        &self.url
    }

    pub fn content_length(&self) -> Option<u64> {
        self.headers()
            .get(header::CONTENT_LENGTH)?
            .to_str()
            .ok()?
            .parse()
            .ok()
    }

    pub fn error_for_status(self) -> io::Result<Self> {
        let status = self.status();
        if status.is_client_error() || status.is_server_error() {
            return Err(io::Error::other(format!("HTTP {status}")));
        }
        Ok(self)
    }

    pub async fn chunk(&mut self) -> io::Result<Option<Bytes>> {
        while let Some(frame) = limited(self.deadline, self.read_timeout, async {
            self.inner
                .body_mut()
                .frame()
                .await
                .transpose()
                .map_err(io::Error::other)
        })
        .await?
        {
            if let Ok(data) = frame.into_data() {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }
}
