use super::*;
use tokio::sync::{mpsc, oneshot, watch};

struct Context {
    wire: Wire,
    id: String,
}

impl Drop for Context {
    fn drop(&mut self) {
        self.wire.send(
            None,
            "Target.disposeBrowserContext",
            json!({"browserContextId":self.id}),
        );
    }
}

pub struct LiveSession {
    context: Context,
    id: String,
    input_scale: f64,
    casting: bool,
    surface_size: watch::Sender<(u32, u32)>,
    pub frames: watch::Receiver<Option<String>>,
    pub events: mpsc::Receiver<Value>,
}

impl Drop for LiveSession {
    fn drop(&mut self) {
        self.context.wire.detach(std::mem::take(&mut self.id));
    }
}

fn field(value: &Value, name: &str) -> io::Result<String> {
    value[name]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other(format!("Missing CDP {name}")))
}

fn theme_params(view: &Viewport) -> Value {
    json!({
        "appearance": if view.dark { "dark" } else { "light" },
        "variables": view.variables,
    })
}

fn parse_hex_rgb(value: &str) -> Option<(u8, u8, u8)> {
    let hex = value.trim().strip_prefix('#')?;
    if !hex.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    match hex.len() {
        3 => {
            let expand = |ch| u8::from_str_radix(ch, 16).ok().map(|n| (n << 4) | n);
            Some((
                expand(&hex[0..1])?,
                expand(&hex[1..2])?,
                expand(&hex[2..3])?,
            ))
        }
        6 => Some((
            u8::from_str_radix(&hex[0..2], 16).ok()?,
            u8::from_str_radix(&hex[2..4], 16).ok()?,
            u8::from_str_radix(&hex[4..6], 16).ok()?,
        )),
        _ => None,
    }
}

impl LiveSession {
    pub(super) async fn open(wire: Wire, html: &str, view: &Viewport) -> io::Result<Self> {
        let created = wire
            .call(
                None,
                "Target.createBrowserContext",
                json!({"disposeOnDetach":true}),
            )
            .await?;
        let context = Context {
            wire: wire.clone(),
            id: field(&created, "browserContextId")?,
        };
        wire.call(
            None,
            "Browser.setDownloadBehavior",
            json!({"behavior":"deny","browserContextId":context.id}),
        )
        .await?;
        let target = wire
            .call(
                None,
                "Target.createTarget",
                json!({"url":"about:blank","browserContextId":context.id,"background":true}),
            )
            .await?;
        let attached = wire
            .call(
                None,
                "Target.attachToTarget",
                json!({"targetId":target["targetId"],"flatten":true}),
            )
            .await?;
        let id = field(&attached, "sessionId")?;
        let (ready, loaded) = oneshot::channel();
        let (images, frames) = watch::channel(None);
        let (surface_size, size) = watch::channel((0, 0));
        let (out, events) = mpsc::channel(32);
        wire.attach(
            id.clone(),
            wire::PageEvents {
                body: Some(STANDARD.encode(html)),
                loaded: Some(ready),
                frames: images,
                surface_size: size,
                events: out,
                console: vec![],
            },
        );
        let mut page = Self {
            context,
            id,
            input_scale: 1.,
            casting: false,
            surface_size,
            frames,
            events,
        };
        page.call("Page.enable", json!({})).await?;
        page.call("Runtime.enable", json!({})).await?;
        page.call(
            "Page.setInterceptFileChooserDialog",
            json!({"enabled":true}),
        )
        .await?;
        page.call("Fetch.enable", json!({"patterns":[{"urlPattern":"*"}]}))
            .await?;
        page.call(
            "Runtime.addBinding",
            json!({"name":"__iceHtmlBridge","executionContextName":"ice-host"}),
        )
        .await?;
        page.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source":include_str!("bridge.js"),"worldName":"ice-host"}),
        )
        .await?;
        page.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": r#"
                for (const key of ["RTCPeerConnection", "webkitRTCPeerConnection", "RTCDataChannel"]) {
                    delete globalThis[key];
                }
            "#}),
        ).await?;
        page.metrics(view, 1).await?;
        page.appearance(view).await?;
        // The bootstrap must know the host palette before user scripts draw
        // into a canvas. A fragment never leaves the document in a request.
        let theme = theme_params(view).to_string();
        let fragment = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("t3-theme", &theme)
            .append_key_only("t3-contain-scroll")
            .finish();
        let url = format!("{PAGE}#{fragment}");
        let result = page.call("Page.navigate", json!({"url":url})).await?;
        if let Some(err) = result["errorText"].as_str() {
            return Err(io::Error::other(err.to_owned()));
        }
        loaded.await.map_err(io::Error::other)?;
        page.theme(view).await?;
        Ok(page)
    }

    pub(super) async fn call(&self, name: &str, params: Value) -> io::Result<Value> {
        self.context.wire.call(Some(&self.id), name, params).await
    }
    pub(super) async fn console(&self) -> io::Result<Value> {
        self.context.wire.console(&self.id).await
    }
    pub async fn evaluate(&self, expression: &str) -> io::Result<Value> {
        let mut result = self
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": expression, "awaitPromise": true,
                    "returnByValue": true, "timeout": 5000,
                }),
            )
            .await?;
        if result.get("exceptionDetails").is_some() {
            return Err(io::Error::other("HTML script evaluation failed"));
        }
        Ok(result["result"]["value"].take())
    }
    pub async fn height(&self) -> io::Result<u32> {
        let value = self
            .evaluate(
                r#"
            document.fonts.ready.then(() => new Promise(resolve => {
                requestAnimationFrame(() => requestAnimationFrame(() => {
                    const height = document.documentElement.getBoundingClientRect().height;
                    resolve(Math.ceil(Math.max(1, height, document.body?.scrollHeight || 0)));
                }));
            }))
        "#,
            )
            .await?;
        Ok(value.as_u64().unwrap_or(1).clamp(1, 20000) as u32)
    }
    pub async fn metrics(&mut self, view: &Viewport, height: u32) -> io::Result<()> {
        // Capture is tied to the compositor surface. Rebind it after resizing
        // so Chromium also emits the new size for an otherwise static page.
        if self.casting {
            self.call("Page.stopScreencast", json!({})).await?;
            self.frames.mark_unchanged();
        }
        // Keep unusually tall documents within the GPU texture and RGBA
        // allocation budgets without changing their CSS layout or input space.
        let area = f64::from(view.width) * f64::from(height);
        let max_side = f64::from(view.width.max(height));
        let scale = f64::from(view.scale)
            .min(16_000. / max_side)
            .min((16_000_000. / area).sqrt());
        // Chrome screenshots use the emulated DPR, but screencast frames
        // come from the visible compositor surface. Keep both grids equal
        // without changing the CSS viewport seen by responsive documents.
        let physical = |css: u32| (f64::from(css) * scale).round().max(1.) as u32;
        let size = (physical(view.width), physical(height));
        self.surface_size.send_replace(size);
        let scaled = scale != 1.;
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": view.width, "height": height, "mobile": false,
                "deviceScaleFactor": scale, "scale": scale,
                "dontSetVisibleSize": scaled,
            }),
        )
        .await?;
        if scaled {
            self.call(
                "Emulation.setVisibleSize",
                json!({"width": size.0, "height": size.1}),
            )
            .await?;
        }
        self.input_scale = scale;
        if self.casting {
            self.cast().await?;
        }
        Ok(())
    }
    async fn appearance(&self, view: &Viewport) -> io::Result<()> {
        let scheme = if view.dark { "dark" } else { "light" };
        self.call(
            "Emulation.setEmulatedMedia",
            json!({"features":[{"name":"prefers-color-scheme","value":scheme}]}),
        )
        .await?;
        if let Some((r, g, b)) = view.variables["--background"]
            .as_str()
            .and_then(parse_hex_rgb)
        {
            self.call(
                "Emulation.setDefaultBackgroundColorOverride",
                json!({"color":{"r":r,"g":g,"b":b,"a":1}}),
            )
            .await?;
        }
        Ok(())
    }
    pub async fn theme(&self, view: &Viewport) -> io::Result<()> {
        self.appearance(view).await?;
        let theme = theme_params(view);
        self.evaluate(&format!(
            r#"(() => {{
            const theme = {theme};
            const root = document.documentElement;
            root.style.colorScheme = theme.appearance;
            for (const [name, value] of Object.entries(theme.variables)) {{
                root.style.setProperty(name, value);
            }}
            window.postMessage({{
                jsonrpc: "2.0", method: "ui/notifications/host-context-changed",
                params: {{theme: theme.appearance, styles: {{variables: theme.variables}}}}
            }}, "*");
        }})()"#
        ))
        .await?;
        Ok(())
    }
    pub async fn capture(&self) -> io::Result<String> {
        let mut result = self
            .call(
                "Page.captureScreenshot",
                json!({"format":"png","fromSurface":true}),
            )
            .await?;
        match result["data"].take() {
            Value::String(png) => Ok(png),
            _ => Err(io::Error::other("Missing screenshot")),
        }
    }
    pub async fn start(&mut self) -> io::Result<()> {
        self.call("Page.bringToFront", json!({})).await?;
        self.call(
            "Emulation.setFocusEmulationEnabled",
            json!({"enabled":true}),
        )
        .await?;
        self.cast().await?;
        self.casting = true;
        Ok(())
    }
    async fn cast(&self) -> io::Result<()> {
        self.call(
            "Page.startScreencast",
            json!({"format":"png","everyNthFrame":1}),
        )
        .await?;
        Ok(())
    }
    /// Use this document's already loaded resources. Never refetch a page-supplied
    /// URL through the desktop HTTP client outside the isolated proxy.
    pub async fn image(&self, url: &str) -> Option<String> {
        if url.starts_with("data:image/") {
            return Some(url.to_owned());
        }
        if !url.starts_with("https://") {
            return None;
        }
        let tree = self.call("Page.getResourceTree", json!({})).await.ok()?;
        let frame = &tree["frameTree"];
        let resource = frame["resources"]
            .as_array()?
            .iter()
            .find(|r| r["url"] == url && r["type"] == "Image")?;
        let mime = resource["mimeType"].as_str()?.strip_prefix("image/")?;
        let result = self
            .call(
                "Page.getResourceContent",
                json!({"frameId":frame["frame"]["id"],"url":url}),
            )
            .await
            .ok()?;
        let content = result["content"].as_str()?;
        if content.len() > 16 * 1024 * 1024 {
            return None;
        }
        let data = if result["base64Encoded"] == true {
            content.to_owned()
        } else {
            STANDARD.encode(content)
        };
        Some(format!("data:image/{mime};base64,{data}"))
    }
    pub fn input(&self, method: &str, mut params: Value) {
        // Mouse positions address the compositor surface. Wheel distances
        // already describe page scrolling, so only transform the hit point.
        if method == "Input.dispatchMouseEvent" && self.input_scale != 1. {
            for axis in ["x", "y"] {
                if let Some(value) = params[axis].as_f64() {
                    params[axis] = (value * self.input_scale).into();
                }
            }
        }
        if method.starts_with("Input.") {
            self.context.wire.send(Some(&self.id), method, params);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_hex_rgb;

    #[test]
    fn preview_background_requires_ascii_hex_digits() {
        assert_eq!(parse_hex_rgb("#3aF"), Some((51, 170, 255)));
        assert_eq!(parse_hex_rgb(" #33AAff "), Some((51, 170, 255)));
        for invalid in ["#蓝", "#蓝色", "#+1aabb"] {
            assert_eq!(parse_hex_rgb(invalid), None);
        }
    }
}
