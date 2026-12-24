use futures_util::StreamExt;
use ice_workspace::{diff::IgnoreRules, repository::CheckoutStats};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::mpsc, time::Instant};

// Limit the paths retained while a slow consumer is still reading the last diff.
const MAX_PENDING_PATHS: usize = 4096;
const BATCH_WINDOW: Duration = Duration::from_millis(250);
const INDEX_WAIT_LIMIT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Changes {
    rescan: bool,
    paths: HashMap<PathBuf, Change>,
    last_change: Option<Instant>,
}

// A rename, creation or deletion must survive any later modification in the batch.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    Metadata,
    Content,
    Create,
    Structure,
}

enum Impact {
    None,
    Edits(Vec<String>),
    Rescan,
}

impl Changes {
    fn is_empty(&self) -> bool {
        !self.rescan && self.paths.is_empty()
    }

    fn record(&mut self, event: Event) {
        if event.need_rescan() || event.paths.is_empty() {
            self.rescan = true;
            return;
        }
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        self.last_change = Some(Instant::now());
        if self.rescan {
            return;
        }
        let change = match event.kind {
            EventKind::Modify(ModifyKind::Any | ModifyKind::Metadata(_)) => Change::Metadata,
            EventKind::Modify(ModifyKind::Data(_)) => Change::Content,
            EventKind::Create(_) => Change::Create,
            _ => Change::Structure,
        };
        for path in event.paths {
            self.paths
                .entry(path)
                .and_modify(|old| *old = (*old).max(change))
                .or_insert(change);
            if self.paths.len() > MAX_PENDING_PATHS {
                self.rescan = true;
                return;
            }
        }
    }

    fn impact(self, repo: &git2::Repository) -> Result<Impact, git2::Error> {
        let Some(worktree) = repo.workdir() else {
            return Ok(Impact::Rescan);
        };
        let mut paths = Vec::new();
        for (path, change) in self.paths {
            // Windows also reports parent directory changes. A create, delete
            // or rename of that directory itself must still reach Git.
            if change == Change::Metadata && path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
            {
                continue;
            }
            if let Ok(relative) = path
                .strip_prefix(repo.path())
                .or_else(|_| path.strip_prefix(repo.commondir()))
            {
                if relative.extension().is_some_and(|ext| ext == "lock")
                    || relative.starts_with("objects")
                    || relative.starts_with("logs")
                {
                    continue;
                }
                return Ok(Impact::Rescan);
            }
            let Ok(relative) = path.strip_prefix(worktree) else {
                return Ok(Impact::Rescan);
            };
            if relative.as_os_str().is_empty()
                || relative.file_name().is_some_and(|name| {
                    name.eq_ignore_ascii_case(".gitignore")
                        || name.eq_ignore_ascii_case(".gitattributes")
                        || name.eq_ignore_ascii_case(".gitmodules")
                        || name.eq_ignore_ascii_case(".git")
                })
            {
                return Ok(Impact::Rescan);
            }
            paths.push((relative.to_owned(), change));
        }
        if paths.is_empty() {
            return Ok(Impact::None);
        }

        let mut index = repo.index()?;
        index.read(false)?;
        let mut rules = IgnoreRules::new(repo)?;
        let mut edits = Vec::new();
        for (path, change) in paths {
            if rules.ignored(&path)? && !tracked(&index, &path)? {
                continue;
            }
            // Never split a rename, removal, directory or symlink across diffs.
            if change == Change::Structure
                || !worktree
                    .join(&path)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file())
            {
                return Ok(Impact::Rescan);
            }
            if let Some(entry) = index.get_path(&path, 0) {
                if !matches!(entry.mode, 0o100644 | 0o100755) || change == Change::Create {
                    return Ok(Impact::Rescan);
                }
                let Ok(name) = String::from_utf8(entry.path) else {
                    return Ok(Impact::Rescan);
                };
                edits.push(name);
            } else {
                // A path inside a submodule belongs to the submodule's index.
                let Some(name) = path.to_str() else {
                    return Ok(Impact::Rescan);
                };
                if index.has_conflicts()
                    || path.ancestors().skip(1).any(|dir| {
                        !dir.as_os_str().is_empty() && worktree.join(dir).join(".git").exists()
                    })
                {
                    return Ok(Impact::Rescan);
                }
                edits.push(name.replace(std::path::MAIN_SEPARATOR, "/"));
            }
        }
        if edits.is_empty() {
            return Ok(Impact::None);
        }
        edits.sort_unstable();
        edits.dedup();
        Ok(Impact::Edits(edits))
    }
}

// Ignore rules can also match tracked files or entire folders containing them.
fn tracked(index: &git2::Index, path: &Path) -> Result<bool, git2::Error> {
    let Some(name) = path.to_str() else {
        return Ok(true);
    };
    // Stage 0 is a normal entry. Stages 1–3 hold unresolved conflicts.
    if (0..=3).any(|stage| index.get_path(path, stage).is_some()) {
        return Ok(true);
    }
    #[cfg(windows)]
    let name = name.replace('\\', "/");
    match index.find_prefix(format!("{name}/")) {
        Ok(_) => Ok(true),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

struct Registration {
    _watcher: RecommendedWatcher,
    index_lock: Option<PathBuf>,
}

impl Registration {
    // A checkout can spend several batches rewriting the worktree while HEAD
    // still describes the old branch. Bound the wait in case the lock is stale.
    async fn wait_for_index(&self) {
        let Some(lock) = &self.index_lock else { return };
        let deadline = Instant::now() + INDEX_WAIT_LIMIT;
        while tokio::fs::try_exists(lock).await.unwrap_or(false) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

fn watch(
    root: &Path,
    signal: mpsc::Sender<()>,
    pending: Arc<Mutex<Changes>>,
) -> notify::Result<Registration> {
    let directories = ice_workspace::files::WorkspaceFiles(root.to_owned())
        .git_directories()
        .ok();
    let mut signal = Some(signal);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        match event {
            Ok(event) => {
                let mut changes = pending.lock().unwrap_or_else(|error| error.into_inner());
                let empty = changes.is_empty();
                changes.record(event);
                if empty
                    && !changes.is_empty()
                    && let Some(sender) = &signal
                {
                    let _ = sender.try_send(());
                }
            }
            Err(_) => {
                // Closing the channel tells the subscription to re-establish the watch.
                pending
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .rescan = true;
                signal.take();
            }
        }
    })?;
    let index_lock = if let Some((worktree, git, common)) = directories {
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
        Some(git.join("index.lock"))
    } else {
        watcher.watch(root, RecursiveMode::Recursive)?;
        None
    };
    Ok(Registration {
        _watcher: watcher,
        index_lock,
    })
}

struct CheckoutWatch {
    watcher: Option<Registration>,
    events: mpsc::Receiver<()>,
    pending: Arc<Mutex<Changes>>,
    repository: Option<git2::Repository>,
    stats: CheckoutStats,
}

impl CheckoutWatch {
    async fn take_batch(&mut self) -> Changes {
        tokio::time::sleep(BATCH_WINDOW).await;
        if let Some(watcher) = &self.watcher {
            watcher.wait_for_index().await;
        }
        // Allow the last ref updates after Git replaces the index, without
        // starving visible edits under continuous build output.
        let deadline = Instant::now() + Duration::from_millis(750);
        loop {
            let until = {
                let mut pending = self
                    .pending
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let now = Instant::now();
                let quiet_at = pending
                    .last_change
                    .map(|last| last + Duration::from_millis(100));
                match quiet_at {
                    Some(until) if now < until && now < deadline => until.min(deadline),
                    _ => return std::mem::take(&mut *pending),
                }
            };
            tokio::time::sleep_until(until).await;
        }
    }

    async fn changed(&mut self, root: &Path) -> bool {
        let changes = self.take_batch().await;
        let cached = self.repository.take();
        let mut stats = std::mem::take(&mut self.stats);
        if changes.rescan {
            return true;
        }
        // Only the worker touches file metadata, the index and ignore rules.
        let root = root.to_owned();
        let result = tokio::task::spawn_blocking(move || {
            let repo = cached.or_else(|| ice_workspace::repository::open(&root).ok().flatten())?;
            let visible = match changes.impact(&repo).ok()? {
                Impact::None => false,
                Impact::Edits(paths) => {
                    stats = stats.edited(paths);
                    true
                }
                Impact::Rescan => return None,
            };
            Some((repo, stats, visible))
        })
        .await;
        let Ok(Some((repo, stats, visible))) = result else {
            // Ambiguous events or unreadable Git state must never mask an edit.
            return true;
        };
        self.repository = Some(repo);
        self.stats = stats;
        visible
    }
}

/// Emits once after registration and then only on changes or watch recovery.
pub fn checkout_changes(path: &Path) -> impl futures_util::Stream<Item = ()> + use<> {
    checkout_updates(path).map(|_| ())
}

/// Each subscription owns its line counts. A recovered watch always starts cold.
pub fn checkout_updates(path: &Path) -> impl futures_util::Stream<Item = CheckoutStats> + use<> {
    let path = path.to_owned();
    futures_util::stream::unfold(None::<CheckoutWatch>, move |active| {
        let root = path.clone();
        async move {
            if let Some(mut watch) = active {
                while watch.watcher.is_some() && watch.events.recv().await.is_some() {
                    if watch.changed(&root).await {
                        return Some((watch.stats.clone(), Some(watch)));
                    }
                }
                // Recover immediately after a live watch fails. Back off only
                // when registration itself failed, never poll a healthy checkout.
                if watch.watcher.is_none() {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            }
            let (signal, events) = mpsc::channel(1);
            let pending = Arc::new(Mutex::new(Changes::default()));
            let buffer = Arc::clone(&pending);
            let watcher = tokio::task::spawn_blocking(move || watch(&root, signal, buffer))
                .await
                .ok()
                .and_then(Result::ok);
            if let Some(registered) = &watcher {
                registered.wait_for_index().await;
            }
            let stats = CheckoutStats::default();
            Some((
                stats.clone(),
                Some(CheckoutWatch {
                    watcher,
                    events,
                    pending,
                    repository: None,
                    stats,
                }),
            ))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{StreamExt, pin_mut};
    use std::fs;

    #[test]
    fn structural_events_and_lost_notifications_force_a_full_comparison()
    -> Result<(), Box<dyn std::error::Error>> {
        use notify::event::{Flag, RenameMode};
        let temp = tempfile::tempdir()?;
        let repo = git2::Repository::init(temp.path())?;
        let root = repo.workdir().ok_or("missing worktree")?;
        let file = root.join("edited.txt");
        fs::write(&file, "updated")?;
        let modification = Event::new(EventKind::Modify(ModifyKind::Any)).add_path(file.clone());
        for event in [
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::To))).add_path(file),
            Event::new(EventKind::Modify(ModifyKind::Any)).add_path(repo.path().join("HEAD")),
            Event::new(EventKind::Modify(ModifyKind::Any)).add_path(repo.path().join("index")),
            Event::new(EventKind::Any).add_path(root.join(".gitignore")),
            Event::new(EventKind::Any).add_path(root.join(".gitattributes")),
        ] {
            let mut changes = Changes::default();
            changes.record(event);
            changes.record(modification.clone());
            assert!(matches!(changes.impact(&repo)?, Impact::Rescan));
        }
        let mut changes = Changes::default();
        changes.record(modification.clone().set_flag(Flag::Rescan));
        assert!(changes.rescan);
        let mut overflow = Changes::default();
        for i in 0..=MAX_PENDING_PATHS {
            overflow.record(Event::new(EventKind::Any).add_path(root.join(i.to_string())));
        }
        assert!(overflow.rescan);
        Ok(())
    }

    #[tokio::test]
    async fn checkout_waits_for_git_to_finish_replacing_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let repo = git2::Repository::init(root)?;
        let events = checkout_updates(root);
        pin_mut!(events);
        events.next().await.ok_or("watch stopped")?;

        let lock = repo.path().join("index.lock");
        fs::write(&lock, "")?;
        fs::write(root.join("first.txt"), "first\n")?;
        let update = events.next();
        pin_mut!(update);
        assert!(
            tokio::time::timeout(BATCH_WINDOW * 2, &mut update)
                .await
                .is_err(),
            "published a checkout while Git was still replacing files"
        );
        fs::write(root.join("second.txt"), "second\n")?;
        fs::remove_file(lock)?;
        let stats = tokio::time::timeout(Duration::from_secs(4), update)
            .await?
            .ok_or("watch stopped")?;
        assert_eq!(stats.working_tree_comparison(&repo)?.files.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn edits_invalidate_cached_counts_even_with_identical_size_and_time()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let repo = git2::Repository::init(root)?;
        let file = root.join("tracked");
        fs::write(&file, "base\n")?;
        let mut index = repo.index()?;
        index.add_path(Path::new("tracked"))?;
        index.write()?;
        let tree = repo.find_tree(index.write_tree()?)?;
        let author = git2::Signature::now("Test", "test@example.invalid")?;
        repo.commit(Some("HEAD"), &author, &author, "base", &tree, &[])?;

        fs::write(&file, "abcde\n")?;
        let modified = file.metadata()?.modified()?;
        let updates = checkout_updates(root);
        pin_mut!(updates);
        let snapshot = |stats: CheckoutStats| {
            stats
                .repository(root)?
                .ok_or_else(|| std::io::Error::other("missing checkout"))
        };
        let first = snapshot(updates.next().await.ok_or("watch stopped")?)?;
        assert_eq!(first.comparison.added, 1);

        fs::write(&file, "ab\ncd\n")?;
        fs::File::options()
            .write(true)
            .open(&file)?
            .set_modified(modified)?;
        let update = tokio::time::timeout(Duration::from_secs(4), updates.next()).await?;
        let next = snapshot(update.ok_or("watch stopped")?)?;
        assert_eq!((next.comparison.added, next.comparison.removed), (2, 1));
        Ok(())
    }

    #[tokio::test]
    async fn only_git_visible_changes_wake_the_checkout() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let repo = git2::Repository::init(root)?;
        fs::create_dir(root.join("out"))?;
        fs::create_dir(root.join("src"))?;
        fs::write(root.join("out/tracked"), "before")?;
        fs::write(root.join("temp.tmp.example"), "same prefix")?;
        let mut index = repo.index()?;
        index.add_path(Path::new("out/tracked"))?;
        index.add_path(Path::new("temp.tmp.example"))?;
        index.write()?;
        fs::write(root.join(".gitignore"), "out/\n*.tmp\n!keep.tmp\n")?;
        fs::write(root.join("src/.gitignore"), "*.generated\n")?;

        let events = checkout_changes(&root.join("src"));
        pin_mut!(events);
        events.next().await.ok_or("watcher stopped")?;
        fs::write(root.join("out/build"), "ignored")?;
        fs::write(root.join("temp.tmp"), "ignored")?;
        fs::write(root.join("src/code.generated"), "ignored")?;
        assert!(
            tokio::time::timeout(Duration::from_millis(800), events.next())
                .await
                .is_err(),
            "ignored build output triggered a Git refresh"
        );

        for path in ["out/tracked", "keep.tmp", "src/main.rs"] {
            fs::write(root.join("out/build"), "more output")?;
            fs::write(root.join(path), "updated")?;
            tokio::time::timeout(Duration::from_secs(4), events.next())
                .await?
                .ok_or("missed visible change")?;
        }

        fs::rename(root.join("src/main.rs"), root.join("out/main.rs"))?;
        tokio::time::timeout(Duration::from_secs(4), events.next())
            .await?
            .ok_or("missed a move into an ignored directory")?;
        fs::write(root.join("src/.gitignore"), "!nested.tmp\n")?;
        tokio::time::timeout(Duration::from_secs(4), events.next())
            .await?
            .ok_or("missed an ignore rule change")?;
        fs::write(root.join("src/code.generated"), "now visible")?;
        tokio::time::timeout(Duration::from_secs(4), events.next())
            .await?
            .ok_or("kept using obsolete ignore rules")?;
        fs::write(root.join("src/nested.tmp"), "visible by nested exception")?;
        tokio::time::timeout(Duration::from_secs(4), events.next())
            .await?
            .ok_or("missed an untracked file re-included by a nested rule")?;
        Ok(())
    }
}
