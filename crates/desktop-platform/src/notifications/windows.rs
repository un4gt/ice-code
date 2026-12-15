use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};
use tokio::sync::oneshot;
use url::Url;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{
        NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
    },
    Win32::{
        Foundation::{ERROR_NOT_FOUND, RPC_E_CHANGED_MODE},
        Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
        UI::Shell::SetCurrentProcessExplicitAppUserModelID,
    },
    core::{HSTRING, PCWSTR},
};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

const APP_ICON_PNG: &[u8] = include_bytes!("../../../../assets/brand/public/icon-192x192.png");

const APP_ID: &str = "IceCode.Desktop";

enum ToastCommand {
    Show {
        id: u64,
        title: String,
        body: String,
        tag: String,
        long: bool,
        clicked: oneshot::Sender<()>,
        reply: oneshot::Sender<io::Result<()>>,
    },
    Hide {
        id: u64,
        reply: Option<oneshot::Sender<()>>,
    },
}

struct ToastWorker {
    sender: mpsc::Sender<ToastCommand>,
    next_id: AtomicU64,
}

static WORKER: OnceLock<Result<ToastWorker, String>> = OnceLock::new();

fn worker() -> io::Result<&'static ToastWorker> {
    match WORKER.get_or_init(spawn_worker) {
        Ok(worker) => Ok(worker),
        Err(message) => Err(io::Error::other(message.clone())),
    }
}

fn spawn_worker() -> Result<ToastWorker, String> {
    let (tx, rx) = mpsc::channel::<ToastCommand>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    thread::Builder::new()
        .name("ice-win-toast".into())
        .spawn(move || run_worker(rx, ready_tx))
        .map_err(|error| format!("failed to spawn Windows notification thread: {error}"))?;
    ready_rx
        .recv()
        .map_err(|_| "Windows notification thread exited during startup".to_owned())??;
    Ok(ToastWorker {
        sender: tx,
        next_id: AtomicU64::new(1),
    })
}

fn run_worker(rx: mpsc::Receiver<ToastCommand>, ready: mpsc::Sender<Result<(), String>>) {
    // Keep all WinRT/COM toast objects confined to one MTA thread so async task
    // resumption on arbitrary Tokio workers never triggers RPC_E_WRONG_THREAD.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        let _ = ready.send(Err(
            io::Error::other(windows::core::Error::from(hr)).to_string()
        ));
        return;
    }
    let _ = ready.send(Ok(()));

    let mut active: HashMap<u64, (ToastNotifier, ToastNotification)> = HashMap::new();
    while let Ok(command) = rx.recv() {
        match command {
            ToastCommand::Show {
                id,
                title,
                body,
                tag,
                long,
                clicked,
                reply,
            } => {
                let result = show_on_worker(&title, &body, &tag, long, clicked).map(|pair| {
                    active.insert(id, pair);
                });
                let _ = reply.send(result);
            }
            ToastCommand::Hide { id, reply } => {
                if let Some((notifier, toast)) = active.remove(&id) {
                    // Ignoring Hide errors avoids surfacing benign failures when the user
                    // already dismissed the toast from Notification Center.
                    let _ = notifier.Hide(&toast);
                }
                if let Some(reply) = reply {
                    let _ = reply.send(());
                }
            }
        }
    }
}

fn notification_icon_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(|dir| {
            PathBuf::from(dir)
                .join("IceCode")
                .join("notification-icon.png")
        })
        .unwrap_or_else(|| std::env::temp_dir().join("ice-code-notification-icon.png"))
}

fn ensure_notification_icon(path: &Path) -> io::Result<()> {
    if std::fs::read(path).ok().as_deref() == Some(APP_ICON_PNG) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, APP_ICON_PNG)
}

fn register() -> io::Result<Option<PathBuf>> {
    let icon_path = notification_icon_path();
    let icon = ensure_notification_icon(&icon_path)
        .ok()
        .map(|()| icon_path);
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))?;
    key.set_value("DisplayName", &"Ice Code")?;
    if let Some(path) = &icon {
        key.set_value("IconUri", &path.to_string_lossy().as_ref())?;
        key.set_value("IconBackgroundColor", &"0")?;
    }
    let id = HSTRING::from(APP_ID);
    // The HSTRING owns a null-terminated UTF-16 buffer for the duration of the call.
    unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(id.as_ptr())) }
        .map_err(io::Error::other)?;
    Ok(icon)
}

fn build_toast_xml(
    title: &str,
    body: &str,
    long: bool,
    icon_path: Option<&Path>,
) -> io::Result<XmlDocument> {
    let xml = XmlDocument::new()?;
    let (attributes, actions) = if long {
        (
            r#"scenario="reminder""#,
            r#"<actions><action content="Open thread" arguments="open"/></actions>"#,
        )
    } else {
        ("", "")
    };
    xml.LoadXml(&HSTRING::from(format!(
        r#"<toast {attributes}><visual><binding template="ToastGeneric"><text/><text/></binding></visual>{actions}<audio silent="true"/></toast>"#
    )))?;
    if let Some(uri) = icon_path.and_then(|path| Url::from_file_path(path).ok()) {
        let binding = xml
            .GetElementsByTagName(&HSTRING::from("binding"))?
            .Item(0)?;
        let image = xml.CreateElement(&HSTRING::from("image"))?;
        image.SetAttribute(
            &HSTRING::from("placement"),
            &HSTRING::from("appLogoOverride"),
        )?;
        image.SetAttribute(&HSTRING::from("src"), &HSTRING::from(uri.as_str()))?;
        binding.AppendChild(&image)?;
    }
    let nodes = xml.GetElementsByTagName(&HSTRING::from("text"))?;
    for (index, value) in [title, body].into_iter().enumerate() {
        let node = xml.CreateTextNode(&HSTRING::from(value))?;
        nodes.Item(index as u32)?.AppendChild(&node)?;
    }
    Ok(xml)
}

fn show_on_worker(
    title: &str,
    body: &str,
    tag: &str,
    long: bool,
    clicked_tx: oneshot::Sender<()>,
) -> io::Result<(ToastNotifier, ToastNotification)> {
    let icon = register()?;
    let xml = build_toast_xml(title, body, long, icon.as_deref())?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    toast.SetTag(&HSTRING::from(tag))?;
    let clicked = Mutex::new(Some(clicked_tx));
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        if let Ok(mut slot) = clicked.lock()
            && let Some(tx) = slot.take()
        {
            let _ = tx.send(());
        }
        Ok(())
    }))?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?;
    // Windows may only create the settings entry after the first Show.
    match notifier.Setting() {
        Ok(NotificationSetting::Enabled) => {}
        Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => {}
        Err(error) => return Err(io::Error::other(error)),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Allow notifications for Ice Code in Windows Settings.",
            ));
        }
    }
    notifier.Show(&toast)?;
    Ok((notifier, toast))
}

struct ActiveToastGuard {
    id: Option<u64>,
    sender: mpsc::Sender<ToastCommand>,
}

impl ActiveToastGuard {
    async fn hide(mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .sender
            .send(ToastCommand::Hide {
                id,
                reply: Some(reply_tx),
            })
            .is_ok()
        {
            let _ = reply_rx.await;
        }
    }
}

impl Drop for ActiveToastGuard {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            let _ = self.sender.send(ToastCommand::Hide { id, reply: None });
        }
    }
}

pub(super) async fn show(
    title: &str,
    body: &str,
    tag: &str,
    long: bool,
    mut cancel: oneshot::Receiver<()>,
) -> io::Result<bool> {
    let worker = worker()?;
    let id = worker.next_id.fetch_add(1, Ordering::Relaxed);
    let (clicked_tx, clicked_rx) = oneshot::channel();
    let (reply_tx, reply_rx) = oneshot::channel();
    worker
        .sender
        .send(ToastCommand::Show {
            id,
            title: title.to_owned(),
            body: body.to_owned(),
            tag: tag.to_owned(),
            long,
            clicked: clicked_tx,
            reply: reply_tx,
        })
        .map_err(|_| io::Error::other("Windows notification thread stopped"))?;
    reply_rx.await.map_err(|_| {
        io::Error::other("Windows notification thread closed before showing toast")
    })??;
    let guard = ActiveToastGuard {
        id: Some(id),
        sender: worker.sender.clone(),
    };
    let clicked = tokio::select! {
        biased;
        value = clicked_rx => value.is_ok(),
        _ = &mut cancel => false,
    };
    guard.hide().await;
    Ok(clicked)
}

pub(super) async fn sound(completion: bool) {
    let wav = super::audio(completion);
    // SND_MEMORY expects a RIFF byte buffer. It remains live even after asynchronous playback returns.
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(wav.as_ptr().cast()),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_icon_materializes_and_builds_escaped_toast_xml() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let icon_path = dir
            .path()
            .join("Ice Code & Co")
            .join("notification-icon.png");
        ensure_notification_icon(&icon_path)?;
        assert_eq!(std::fs::read(&icon_path)?, APP_ICON_PNG);
        // Second call is idempotent.
        ensure_notification_icon(&icon_path)?;

        let xml = build_toast_xml("Done & <ready>", "Thread title", true, Some(&icon_path))?;
        let rendered = xml.GetXml()?.to_string();
        assert!(
            rendered.contains(r#"placement="appLogoOverride""#),
            "{rendered}"
        );
        assert!(rendered.contains("notification-icon.png"), "{rendered}");
        assert!(rendered.contains("Done &amp; &lt;ready&gt;"), "{rendered}");
        assert!(rendered.contains("Thread title"), "{rendered}");
        Ok(())
    }

    #[tokio::test]
    #[ignore = "shows a real Windows notification and reads it back from Notification Center"]
    async fn notification_center_receives_and_clears_ice_toast() -> io::Result<()> {
        use tokio::time::{Duration, sleep, timeout};
        let tag = uuid::Uuid::new_v4().simple().to_string()[..16].to_owned();
        let (cancel, rx) = oneshot::channel();
        let id = tag.clone();
        let mut task = tokio::spawn(async move {
            show(
                "Ice Code notification test",
                "Checking system notifications",
                &id,
                false,
                rx,
            )
            .await
        });
        let in_history = || -> io::Result<bool> {
            let items =
                ToastNotificationManager::History()?.GetHistoryWithId(&HSTRING::from(APP_ID))?;
            for index in 0..items.Size()? {
                if items.GetAt(index)?.Tag()? == tag.as_str() {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        timeout(Duration::from_secs(10), async {
            loop {
                tokio::select! {
                    result = &mut task => return Err(io::Error::other(format!("Toast ended before verification: {result:?}"))),
                    _ = sleep(Duration::from_millis(150)) => if in_history()? { return Ok(()) }
                }
            }
        })
        .await
        .map_err(io::Error::other)??;
        drop(cancel);
        assert!(!task.await.map_err(io::Error::other)??);
        timeout(Duration::from_secs(5), async {
            while in_history()? {
                sleep(Duration::from_millis(100)).await
            }
            Ok::<_, io::Error>(())
        })
        .await
        .map_err(io::Error::other)??;
        Ok(())
    }
}
