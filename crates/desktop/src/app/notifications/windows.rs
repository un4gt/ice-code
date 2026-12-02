use std::{io, sync::Mutex};
use tokio::sync::oneshot;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
    Win32::{
        Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
        UI::Shell::SetCurrentProcessExplicitAppUserModelID,
    },
    core::{HSTRING, PCWSTR},
};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

const APP_ID: &str = "IceCode.Desktop";
fn register() -> io::Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))?;
    key.set_value("DisplayName", &"Ice Code")?;
    let id = HSTRING::from(APP_ID);
    // The HSTRING owns a null-terminated UTF-16 buffer for the duration of the call.
    unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(id.as_ptr())) }
        .map_err(io::Error::other)
}

pub(super) async fn show(
    title: &str,
    body: &str,
    tag: &str,
    long: bool,
    mut cancel: oneshot::Receiver<()>,
) -> io::Result<bool> {
    register()?;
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
    let nodes = xml.GetElementsByTagName(&HSTRING::from("text"))?;
    for (index, value) in [title, body].into_iter().enumerate() {
        let node = xml.CreateTextNode(&HSTRING::from(value))?;
        nodes.Item(index as u32)?.AppendChild(&node)?;
    }
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    toast.SetTag(&HSTRING::from(tag))?;
    let (tx, rx) = oneshot::channel();
    let clicked = Mutex::new(Some(tx));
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
        Err(error) if error.code() == windows::Win32::Foundation::ERROR_NOT_FOUND.to_hresult() => {}
        Err(error) => return Err(io::Error::other(error)),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Allow notifications for Ice Code in Windows Settings.",
            ));
        }
    }
    notifier.Show(&toast)?;
    let clicked = tokio::select! { biased; value=rx=>value.is_ok(), _=&mut cancel=>false };
    notifier.Hide(&toast)?;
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
        timeout(Duration::from_secs(10),async{
            loop {
                tokio::select! {
                    result=&mut task=>return Err(io::Error::other(format!("Toast ended before verification: {result:?}"))),
                    _=sleep(Duration::from_millis(150))=>if in_history()?{return Ok(())}
                }
            }
        }).await.map_err(io::Error::other)??;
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
