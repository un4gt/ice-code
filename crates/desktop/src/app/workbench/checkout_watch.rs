use super::Message;
use iced::futures::{SinkExt, Stream};
use notify::{EventKind, RecursiveMode, Watcher};
use std::{path::Path, time::Duration};

pub(super) fn changes(path: &Path) -> impl Stream<Item = Message> + use<> {
    let path = path.to_owned();
    iced::stream::channel(1, async move |mut output| {
        let (signal, mut events) = tokio::sync::mpsc::channel(1);
        let root = path.clone();
        let watcher = tokio::task::spawn_blocking(move || {
            let mut watcher =
                notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                    if !matches!(event, Ok(ref event) if matches!(event.kind, EventKind::Access(_)))
                    {
                        let _ = signal.try_send(());
                    }
                })?;
            let directories =
                t3coder_server::local::files::WorkspaceFiles(root.clone()).git_directories();
            if let Ok((worktree, git, common)) = directories {
                watcher.watch(&worktree, RecursiveMode::Recursive)?;
                if !git.starts_with(&worktree) {
                    watcher.watch(&git, RecursiveMode::NonRecursive)?;
                }
                if !common.starts_with(&worktree) {
                    if common != git {
                        watcher.watch(&common, RecursiveMode::NonRecursive)?;
                    }
                    let refs = common.join("refs");
                    if refs.is_dir() {
                        watcher.watch(&refs, RecursiveMode::Recursive)?;
                    }
                }
            } else {
                watcher.watch(&root, RecursiveMode::Recursive)?;
            }
            Ok::<_, notify::Error>(watcher)
        })
        .await;
        let watched = matches!(watcher, Ok(Ok(_)));
        loop {
            if output
                .send(Message::CheckoutChanged(path.clone()))
                .await
                .is_err()
            {
                break;
            }
            if watched {
                // Reconcile missed notifications, including OS watcher queue overflows.
                if tokio::time::timeout(Duration::from_secs(8), events.recv())
                    .await
                    .is_ok()
                {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    while events.try_recv().is_ok() {}
                }
            } else {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    })
}
