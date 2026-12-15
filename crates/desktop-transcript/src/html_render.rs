//! Only visible HTML cards ask the shared, private Chromium process for pixels.
use ice_code_mcp::html_osr::{Browser, LiveSession, Viewport};
use iced::widget::image::Handle;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io,
    sync::{
        Arc, LazyLock, Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep_until},
};
use uuid::Uuid;

pub mod dialog;
mod theme;
mod widget;
pub use widget::view;

const COOLDOWN: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(120);
const MAX_HOT: usize = 2;
static SCALE: AtomicU32 = AtomicU32::new(1f32.to_bits());
static REDRAW: LazyLock<watch::Sender<()>> = LazyLock::new(|| watch::channel(()).0);
static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
static STOPPING: AtomicBool = AtomicBool::new(false);

pub fn scale_factor(scale: f32) {
    SCALE.store(scale.to_bits(), Ordering::Relaxed);
}
pub fn changes() -> impl iced::futures::Stream<Item = ()> {
    iced::futures::stream::unfold(REDRAW.subscribe(), |mut rx| async move {
        rx.changed().await.ok()?;
        Some(((), rx))
    })
}

#[derive(Debug, Default)]
struct Frame {
    image: Option<Handle>,
    presented: Option<iced::advanced::image::Allocation>,
    uploading: Option<iced::advanced::image::Id>,
    height: u32,
    viewport: Option<Viewport>,
    busy: bool,
    hot: bool,
    failed: bool,
    pointer: Value,
    actions: VecDeque<Action>,
}

#[derive(Debug, Clone)]
pub enum Action {
    Copy(String),
    Link(String),
    Images(Vec<String>, usize),
}

pub struct Card {
    id: Uuid,
    source: Arc<str>,
    frame: Mutex<Frame>,
}

impl std::fmt::Debug for Card {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("HTML").field(&self.id).finish()
    }
}

impl Card {
    pub fn new(source: Arc<str>) -> Arc<Self> {
        Arc::new(Self {
            id: Uuid::new_v4(),
            source,
            frame: Mutex::default(),
        })
    }
    pub fn failed(&self) -> bool {
        self.frame().failed
    }
    pub fn fail(&self, error: io::Error) {
        eprintln!("HTML renderer: {error}");
        self.change(|frame| {
            frame.failed = true;
            frame.busy = false;
        });
    }
    fn frame(&self) -> std::sync::MutexGuard<'_, Frame> {
        self.frame.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn change(&self, update: impl FnOnce(&mut Frame)) {
        update(&mut self.frame());
        REDRAW.send_replace(());
    }
    fn request(self: &Arc<Self>, view: Viewport, hot: bool) {
        self.frame().busy = true;
        send(Command::Show(self.clone(), view, hot));
    }
    fn input(&self, method: &'static str, params: Value) {
        send(Command::Input(self.id, Input::Dispatch(method, params)));
    }
}

enum Command {
    Show(Arc<Card>, Viewport, bool),
    Input(Uuid, Input),
    Away(Uuid, bool),
    Remove(Uuid),
    #[cfg(test)]
    Inspect(tokio::sync::oneshot::Sender<Weak<Browser>>),
}
enum Input {
    Dispatch(&'static str, Value),
    Resize(Viewport),
    Copy(bool),
}

struct Engine {
    tx: mpsc::UnboundedSender<Command>,
    thread: std::thread::JoinHandle<()>,
}
fn send(command: Command) {
    if STOPPING.load(Ordering::Relaxed) {
        return;
    }
    let mut host = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    if host.is_none() && matches!(command, Command::Show(..)) {
        let (tx, rx) = mpsc::unbounded_channel();
        let thread = std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(pool(rx));
            }
        });
        *host = Some(Engine { tx, thread });
    }
    if let Some(engine) = host.as_ref() {
        let _ = engine.tx.send(command);
    }
}

pub fn shutdown() {
    STOPPING.store(true, Ordering::Relaxed);
    let engine = ENGINE.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(Engine { tx, thread }) = engine {
        drop(tx);
        let _ = thread.join();
    }
}

struct Job {
    card: Arc<Card>,
    input: mpsc::UnboundedSender<Input>,
    task: tokio::task::JoinHandle<()>,
    touched: Instant,
    expires: Option<Instant>,
    hot: bool,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort();
        self.card.change(|f| {
            f.busy = false;
            f.hot = false;
            f.pointer = Value::Null;
        });
    }
}

async fn deadline(at: Option<Instant>) {
    match at {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

// Live jobs cannot be evicted here. Count physical pixels after each job
// becomes cold, so a handful of tall HiDPI documents cannot exhaust memory.
fn trim_cache(cache: &mut VecDeque<Weak<Card>>, jobs: &HashMap<Uuid, Job>) {
    let mut remaining = 48 * 1024 * 1024usize;
    let mut slots = 24;
    cache.retain(|card| {
        let Some(card) = card.upgrade() else {
            return false;
        };
        if jobs.contains_key(&card.id) {
            return true;
        }
        let mut frame = card.frame();
        let Some(Handle::Rgba { width, height, .. }) = frame.image.as_ref() else {
            return false;
        };
        let pixels = *width as usize * *height as usize;
        if slots == 0 || pixels > remaining {
            frame.image = None;
            frame.presented = None;
            frame.uploading = None;
            return false;
        }
        remaining -= pixels;
        slots -= 1;
        true
    });
}

async fn pool(mut rx: mpsc::UnboundedReceiver<Command>) {
    let mut browser: Option<Arc<Browser>> = None;
    let mut jobs = HashMap::<Uuid, Job>::new();
    let mut cache = VecDeque::<Weak<Card>>::new();
    let (done, mut finished) = mpsc::unbounded_channel();
    let slots = Arc::new(tokio::sync::Semaphore::new(2));
    let mut idle = None;
    loop {
        let now = Instant::now();
        jobs.retain(|_, j| j.expires.is_none_or(|t| t > now));
        trim_cache(&mut cache, &jobs);
        // Baking a cold snapshot may finish before shutdown, but does not
        // restart the idle timer while the user scrolls through old cards.
        if browser.is_none() || jobs.values().any(|job| job.hot) {
            idle = None;
        } else if *idle.get_or_insert(now + IDLE) <= now && jobs.is_empty() {
            close(&mut browser).await;
            idle = None;
        }
        let shutdown = idle.filter(|_| jobs.is_empty());
        let next = jobs
            .values()
            .filter_map(|job| job.expires)
            .chain(shutdown)
            .min();
        let command = tokio::select! {
            _ = deadline(next) => continue,
            Some((key, task)) = finished.recv() => {
                if jobs.get(&key).is_some_and(|job| job.task.id() == task) {
                    jobs.remove(&key);
                }
                continue;
            }
            command = rx.recv() => match command {
                Some(command) => command,
                None => break,
            }
        };
        match command {
            #[cfg(test)]
            Command::Inspect(reply) => {
                let _ = reply.send(browser.as_ref().map(Arc::downgrade).unwrap_or_default());
            }
            Command::Show(card, view, hot) => {
                let key = card.id;
                let entry = Arc::downgrade(&card);
                cache.retain(|weak| !weak.ptr_eq(&entry));
                cache.push_front(entry);
                if let Some(job) = jobs.get_mut(&key)
                    && job.hot
                {
                    job.touched = Instant::now();
                    let _ = job.input.send(Input::Resize(view));
                    continue;
                }
                jobs.remove(&key);
                if hot
                    && jobs.values().filter(|j| j.hot).count() >= MAX_HOT
                    && let Some(old) = jobs
                        .values()
                        .filter(|j| j.hot)
                        .min_by_key(|j| (j.expires.is_none(), j.touched))
                        .map(|j| j.card.id)
                {
                    jobs.remove(&old);
                }
                if browser.as_ref().is_some_and(|b| !b.connected()) {
                    jobs.clear();
                    close(&mut browser).await;
                }
                if browser.is_none() {
                    match Browser::launch().await {
                        Ok(b) => browser = Some(Arc::new(b)),
                        Err(e) => {
                            card.fail(e);
                            continue;
                        }
                    }
                }
                let Some(shared) = browser.clone() else {
                    continue;
                };
                let (input, events) = mpsc::unbounded_channel();
                let target = card.clone();
                let notify = done.clone();
                let permits = slots.clone();
                card.frame().busy = true;
                let task = tokio::spawn(async move {
                    if let Err(e) = render(shared, &target, view, hot, events, permits).await {
                        target.fail(e);
                    }
                    let _ = notify.send((key, tokio::task::id()));
                });
                jobs.insert(
                    key,
                    Job {
                        card,
                        input,
                        task,
                        touched: Instant::now(),
                        expires: None,
                        hot,
                    },
                );
            }
            Command::Input(key, event) => {
                if let Some(job) = jobs.get_mut(&key) {
                    job.touched = Instant::now();
                    let _ = job.input.send(event);
                }
            }
            Command::Away(key, away) => {
                if let Some(job) = jobs.get_mut(&key)
                    && job.hot
                {
                    if away && !job.card.frame().hot {
                        jobs.remove(&key);
                    } else {
                        if !away {
                            job.touched = Instant::now();
                        }
                        job.expires = away.then(|| Instant::now() + COOLDOWN);
                    }
                }
            }
            Command::Remove(key) => {
                jobs.remove(&key);
            }
        }
    }
    jobs.clear();
    close(&mut browser).await;
}

async fn close(browser: &mut Option<Arc<Browser>>) {
    tokio::task::yield_now().await;
    if let Some(owner) = browser.take().and_then(Arc::into_inner) {
        owner.close().await;
    }
}

async fn pixels(data: String) -> io::Result<Handle> {
    tokio::task::spawn_blocking(move || {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let bytes = STANDARD.decode(data).map_err(io::Error::other)?;
        let image = image::load_from_memory(&bytes)
            .map_err(io::Error::other)?
            .into_rgba8();
        Ok(Handle::from_rgba(
            image.width(),
            image.height(),
            image.into_raw(),
        ))
    })
    .await
    .map_err(io::Error::other)?
}

async fn render(
    browser: Arc<Browser>,
    card: &Card,
    mut view: Viewport,
    hot: bool,
    mut input: mpsc::UnboundedReceiver<Input>,
    slots: Arc<tokio::sync::Semaphore>,
) -> io::Result<()> {
    let permit = slots.acquire().await.map_err(io::Error::other)?;
    let mut page = browser.open(&card.source, &view).await?;
    drop(browser);
    let mut height = page.height().await?.clamp(80, 20000);
    page.metrics(&view, height).await?;
    let image = pixels(page.capture().await?).await?;
    card.change(|frame| {
        frame.height = height;
        frame.image = Some(image);
        frame.viewport = Some(view.clone());
    });
    drop(permit);
    if !hot {
        return Ok(());
    }
    // Screencast already supplies lossless PNGs at the physical resolution.
    // Taking another screenshot while casting temporarily resizes Chromium's
    // surface at fractional DPI, causing new frames even on a static page.
    page.start().await?;
    card.change(|frame| {
        frame.hot = true;
        frame.busy = false;
    });
    let mut recent = None;
    loop {
        tokio::select! {
            Some(event) = input.recv() => match event {
                Input::Resize(next) if next != view => {
                    if next.variables != view.variables || next.dark != view.dark {
                        page.theme(&next).await?;
                    }
                    page.metrics(&next, height).await?;
                    view = next;
                    card.change(|frame| {
                        frame.viewport = Some(view.clone());
                        frame.busy = false;
                    });
                }
                Input::Resize(_) => card.frame().busy = false,
                Input::Dispatch(method, args) => {
                    if args["type"] == "mouseReleased" || args["type"] == "keyDown" {
                        recent = Some(Instant::now());
                    }
                    page.input(method, args);
                }
                Input::Copy(cut) => copy_selection(&page, card, cut).await?,
            },
            frame = page.frames.changed() => {
                frame.map_err(io::Error::other)?;
                let data = page.frames.borrow_and_update().clone();
                if let Some(data) = data {
                    let image = pixels(data).await?;
                    card.change(|frame| frame.image = Some(image));
                }
            }
            Some(event) = page.events.recv() => match event["type"].as_str() {
                Some("size") => {
                    let next = event["height"].as_u64().unwrap_or(1).clamp(80, 20000) as u32;
                    if height != next {
                        height = next;
                        page.metrics(&view, height).await?;
                        card.change(|frame| frame.height = height);
                    }
                }
                Some("pointer") => card.change(|frame| frame.pointer = event),
                Some("link" | "images")
                    if recent.take().is_some_and(|at| at.elapsed() < Duration::from_secs(1)) =>
                {
                    if let Some(action) = open_action(&page, event).await {
                        card.change(|frame| frame.actions.push_back(action));
                    }
                }
                _ => {}
            },
        }
    }
}

async fn copy_selection(page: &LiveSession, card: &Card, cut: bool) -> io::Result<()> {
    let selection = page
        .evaluate(
            r#"(() => {
        const el = document.activeElement;
        if (el?.type === "password") return "";
        if (typeof el?.selectionStart === "number") {
            return el.value.slice(el.selectionStart, el.selectionEnd);
        }
        return getSelection()?.toString();
    })()"#,
        )
        .await?;
    if let Some(text) = selection
        .as_str()
        .filter(|s| !s.is_empty() && s.len() < 4 * 1024 * 1024)
    {
        card.change(|frame| frame.actions.push_back(Action::Copy(text.to_owned())));
        if cut {
            page.evaluate("document.execCommand('delete')").await?;
        }
    }
    Ok(())
}

async fn open_action(page: &LiveSession, event: Value) -> Option<Action> {
    if let Some(link) = event["url"].as_str() {
        let url = url::Url::parse(link).ok()?;
        return (matches!(url.scheme(), "http" | "https") && url.host().is_some())
            .then(|| Action::Link(url.into()));
    }
    let urls = event["urls"].as_array()?;
    let selected = event["index"].as_u64()? as usize;
    let mut images = vec![];
    let mut index = None;
    let mut remaining = 48 * 1024 * 1024usize;
    for (i, url) in urls.iter().enumerate() {
        let Some(data) = page.image(url.as_str()?).await else {
            continue;
        };
        if data.len() > remaining {
            if selected == i {
                return Some(Action::Images(vec![data], 0));
            }
            continue;
        }
        remaining -= data.len();
        if selected == i {
            index = Some(images.len());
        }
        images.push(data);
    }
    Some(Action::Images(images, index?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{sleep, timeout};

    async fn wait_for(card: &Card, ready: impl Fn(&Frame) -> bool) -> io::Result<()> {
        let mut changes = REDRAW.subscribe();
        timeout(Duration::from_secs(20), async {
            while !ready(&card.frame()) {
                if card.failed() {
                    return Err(io::Error::other("HTML rendering failed"));
                }
                changes.changed().await.map_err(io::Error::other)?;
            }
            Ok(())
        })
        .await?
    }

    #[tokio::test]
    #[ignore = "requires a locally installed Chromium and 150 seconds"]
    async fn cold_hot_and_idle_shutdown() -> io::Result<()> {
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(pool(rx));
        // A 502 CSS px page at 125% used to alternate between 627 and 628
        // physical rows when an idle screenshot triggered another live frame.
        let card =
            Card::new("<style>body{margin:0;height:502px}</style><button>Test</button>".into());
        let mut view = Viewport::new(400, false);
        view.scale = 1.25;
        let show = |hot| {
            tx.send(Command::Show(card.clone(), view.clone(), hot))
                .map_err(io::Error::other)
        };
        show(false)?;
        wait_for(&card, |f| !f.busy && f.image.is_some()).await?;
        assert!(!card.frame().hot);
        let (inspect, result) = tokio::sync::oneshot::channel();
        tx.send(Command::Inspect(inspect))
            .map_err(io::Error::other)?;
        let browser = result.await.map_err(io::Error::other)?;
        assert!(browser.upgrade().is_some_and(|b| b.connected()));
        show(true)?;
        wait_for(&card, |f| f.hot).await?;
        // A third live page must evict only the least recently used page.
        let second = Card::new("<div>Second</div>".into());
        let third = Card::new("<div>Third</div>".into());
        for page in [&second, &third] {
            tx.send(Command::Show(page.clone(), view.clone(), true))
                .map_err(io::Error::other)?;
            wait_for(page, |frame| frame.hot).await?;
        }
        assert!(!card.frame().hot);
        assert!(card.frame().image.is_some());
        assert!(second.frame().hot && third.frame().hot);
        let (inspect, result) = tokio::sync::oneshot::channel();
        tx.send(Command::Inspect(inspect))
            .map_err(io::Error::other)?;
        assert!(browser.ptr_eq(&result.await.map_err(io::Error::other)?));
        for page in [&second, &third] {
            tx.send(Command::Remove(page.id))
                .map_err(io::Error::other)?;
        }
        show(true)?;
        wait_for(&card, |frame| frame.hot).await?;
        let start = Instant::now();
        tx.send(Command::Away(card.id, true))
            .map_err(io::Error::other)?;
        // A theme update must not cancel the pending cooldown.
        let mut updated = view.clone();
        updated.width = 420;
        updated.dark = true;
        tx.send(Command::Show(card.clone(), updated, true))
            .map_err(io::Error::other)?;
        sleep(Duration::from_secs(2)).await;
        {
            let frame = card.frame();
            let size = match &frame.image {
                Some(Handle::Rgba { width, height, .. }) => Some((*width, *height)),
                _ => None,
            };
            assert_eq!((frame.height, size), (502, Some((525, 628))));
        }
        let settled = card.frame().image.as_ref().map(Handle::id);
        sleep_until(start + Duration::from_secs(29)).await;
        assert_eq!(
            card.frame().image.as_ref().map(Handle::id),
            settled,
            "static page kept repainting"
        );
        assert!(card.frame().hot);
        wait_for(&card, |f| !f.hot && f.image.is_some()).await?;
        assert!((30..33).contains(&start.elapsed().as_secs()));
        eprintln!("Cold snapshot after {:?}", start.elapsed());
        sleep_until(start + Duration::from_secs(149)).await;
        assert!(browser.upgrade().is_some_and(|b| b.connected()));
        sleep_until(start + Duration::from_secs(152)).await;
        assert!(browser.upgrade().is_none());
        assert!(card.frame().image.is_some());
        drop(tx);
        worker.await.map_err(io::Error::other)
    }
}
