//! Isolated HTML documents. Browser automation owns separate profiles and tabs.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{io, time::Duration};
use tokio::time::timeout;
mod live;
mod process;
mod proxy;
mod wire;
pub use live::LiveSession;
pub use process::executable;
use wire::Wire;

const PAGE: &str = "http://ice-page.localhost/page.html";
const WIDTHS: [u32; 9] = [320, 375, 430, 520, 640, 728, 860, 1000, 1144];
static MEASUREMENTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub struct Browser {
    wire: Wire,
    process: process::Process,
    proxy: Proxy,
}

struct Proxy(tokio::task::JoinHandle<()>);
impl Drop for Proxy {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Viewport {
    pub width: u32,
    pub scale: f32,
    pub dark: bool,
    pub variables: Value,
}

impl Viewport {
    pub fn new(width: u32, dark: bool) -> Self {
        Self {
            width,
            scale: 1.,
            dark,
            variables: json!({}),
        }
    }
}

impl Browser {
    pub async fn launch() -> io::Result<Self> {
        timeout(Duration::from_secs(10), async {
            let (addr, task) = proxy::start().await?;
            let proxy = Proxy(task);
            let mut process = process::Process::launch(addr)?;
            let wire = Wire::open(&process.endpoint().await?).await?;
            Ok(Self {
                wire,
                process,
                proxy,
            })
        })
        .await
        .map_err(|_| io::Error::other("Chromium startup timed out"))?
    }

    pub fn connected(&self) -> bool {
        !self.wire.closed() && !self.proxy.0.is_finished()
    }

    pub async fn close(mut self) {
        self.wire.send(None, "Browser.close", json!({}));
        self.process.wait().await;
    }

    pub async fn open(&self, html: &str, view: &Viewport) -> io::Result<LiveSession> {
        timeout(
            Duration::from_secs(15),
            LiveSession::open(self.wire.clone(), html, view),
        )
        .await
        .map_err(|_| io::Error::other("HTML loading timed out"))?
    }
}

pub async fn measure(html: &str) -> Option<Vec<(u32, u32)>> {
    timeout(Duration::from_secs(6), async {
        let _slot = MEASUREMENTS.acquire().await.ok()?;
        let browser = Browser::launch().await.ok()?;
        let mut view = Viewport::new(728, false);
        let mut page = browser.open(html, &view).await.ok()?;
        let mut heights = Vec::with_capacity(WIDTHS.len());
        for width in WIDTHS {
            view.width = width;
            page.metrics(&view, 1).await.ok()?;
            heights.push((width, page.height().await.ok()?));
        }
        drop(page);
        browser.close().await;
        Some(heights)
    })
    .await
    .ok()
    .flatten()
}

pub async fn preview(html: &str, width: u32, dark: bool) -> io::Result<Value> {
    let _slot = MEASUREMENTS.acquire().await.map_err(io::Error::other)?;
    let browser = Browser::launch().await?;
    let view = Viewport::new(width, dark);
    let mut page = browser.open(html, &view).await?;
    let height = page.height().await?;
    let captured = height.min(4000);
    page.metrics(&view, captured).await?;
    let missing = page
        .evaluate(
            r#"
        Array.from(document.images)
            .filter(image => !image.naturalWidth)
            .map(image => image.getAttribute("src")?.slice(0, 4096))
            .slice(0, 50)
    "#,
        )
        .await?;
    let png = page.capture().await?;
    let messages = page.console().await?;
    drop(page);
    browser.close().await;
    Ok(
        json!({"width":width,"contentHeight":height,"capturedHeight":captured,"consoleMessages":messages,"missingImages":missing,"screenshot":{"mimeType":"image/png","width":width,"height":captured,"data":png}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires a locally installed Chromium"]
    async fn html_interaction_and_isolation() -> io::Result<()> {
        let browser = Browser::launch().await?;
        let html = r#"<style>body{margin:0}button,select,input{display:block;width:200px;height:40px}footer{height:200px}</style>
        <button onclick="this.textContent='ok'">Click</button><input><select><option>A</option><option>B</option></select><footer></footer>
        <script>console.log("ready");</script>"#;
        let mut view = Viewport::new(400, false);
        view.scale = 1.25;
        let mut page = browser.open(html, &view).await?;
        page.metrics(&view, 400).await?;
        let other = browser.open(html, &view).await?;
        assert_eq!(page.console().await?[0]["text"], "ready");
        let initial = page.capture().await?;
        page.start().await?;
        // At fractional DPI the old screencast was 400x400 while the
        // screenshot was 500x500. Alternating the two moved glyphs on hover.
        timeout(Duration::from_secs(3), page.frames.changed())
            .await
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        assert_eq!(wire::png_size(&initial), Some((500, 500)));
        {
            let frame = page.frames.borrow_and_update();
            assert_eq!(frame.as_deref().and_then(wire::png_size), Some((500, 500)));
        }
        // Input dispatch is asynchronous. Let evaluate("window.hit") await
        // the actual event even if Chromium is still processing the click.
        page.evaluate(
            r#"window.hit = new Promise(resolve => {
                addEventListener("mousedown", e => resolve([e.clientX, e.clientY]), {once:true});
            }); void 0"#,
        )
        .await?;
        let click = |y| {
            for (kind, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
                page.input(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": kind, "x": 50, "y": y, "button": "left",
                        "buttons": buttons, "clickCount": 1,
                    }),
                );
            }
        };
        click(15);
        assert_eq!(page.evaluate("window.hit").await?, json!([50, 15]));
        click(55);
        page.input(
            "Input.imeSetComposition",
            json!({"text":"ni","selectionStart":2,"selectionEnd":2}),
        );
        page.input("Input.insertText", json!({"text":"你好"}));
        click(105);
        assert_eq!(
            page.evaluate("document.querySelectorAll('[role=option]').length")
                .await?,
            2
        );
        click(165);
        assert_eq!(
            page.evaluate("document.querySelector('button').textContent")
                .await?,
            "ok"
        );
        assert_eq!(
            page.evaluate("document.querySelector('input').value")
                .await?,
            "你好"
        );
        assert_eq!(
            page.evaluate("document.querySelector('select').value")
                .await?,
            "B"
        );
        assert_eq!(
            other
                .evaluate("document.querySelector('button').textContent")
                .await?,
            "Click"
        );
        assert_ne!(initial, page.capture().await?);
        timeout(Duration::from_secs(3), page.frames.changed())
            .await
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        assert!(page.events.try_recv().is_ok());
        assert_eq!(
            page.evaluate("typeof RTCPeerConnection").await?,
            "undefined"
        );
        let mut dark = view.clone();
        dark.dark = true;
        dark.variables = json!({"--accent":"#123456"});
        page.theme(&dark).await?;
        assert_eq!(
            page.evaluate("document.documentElement.style.getPropertyValue('--accent')")
                .await?,
            "#123456"
        );
        assert_eq!(
            page.evaluate("document.querySelector('input').value")
                .await?,
            "你好"
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("https://{}/private", listener.local_addr()?);
        let probe = format!("fetch('{url}').then(() => true, () => false)");
        assert_eq!(page.evaluate(&probe).await?, false);
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
        drop(other);
        drop(page);
        let large = format!(
            "<div style='height:90px'>large</div><!--{}-->",
            "a".repeat(25 * 1024 * 1024 - 100)
        );
        let page = browser.open(&large, &view).await?;
        assert!(page.height().await? >= 90);
        drop(page);
        browser.close().await;
        let heights = measure(html).await.expect("multi-width measurements");
        assert_eq!(heights.len(), WIDTHS.len());
        Ok(())
    }
}
