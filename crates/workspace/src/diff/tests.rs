use std::fs;

use git2::{RepositoryInitOptions, Signature};

use super::*;

fn fixture() -> Result<(tempfile::TempDir, Repository), Box<dyn std::error::Error>> {
    let root = tempfile::Builder::new().prefix("id").tempdir()?;
    let mut options = RepositoryInitOptions::new();
    options.initial_head("main").external_template(false);
    let repo = Repository::init_opts(root.path(), &options)?;
    Ok((root, repo))
}

fn commit(repo: &Repository, paths: &[&str], parent: Option<Oid>) -> Result<Oid, git2::Error> {
    let mut index = repo.index()?;
    for path in paths {
        index.add_path(Path::new(path))?;
    }
    index.write()?;
    let tree = repo.find_tree(index.write_tree()?)?;
    let signature = Signature::new("Ice test", "ice@example.test", &git2::Time::new(42, 0))?;
    let parent = parent.map(|id| repo.find_commit(id)).transpose()?;
    let parents: Vec<_> = parent.iter().collect();
    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "Fixture",
        &tree,
        &parents,
    )
}

fn position(list: &FileList, path: &[u8]) -> Option<usize> {
    list.files()
        .iter()
        .position(|file| file.new_path().or(file.old_path()) == Some(path))
}

fn patch_at(root: &Path, list: &FileList, path: &[u8]) -> io::Result<FilePatch> {
    read_patch(
        root,
        "project",
        list,
        position(list, path).ok_or_else(|| io::Error::other("missing diff entry"))?,
    )
}

#[test]
fn incremental_edits_match_fresh_snapshots_and_drop_stale_paths()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::repository::{CheckoutStats, working_tree_comparison};

    let (root, repo) = fixture()?;
    let root = root.path();
    let changed = "[edit] 中文.txt";
    fs::write(root.join(changed), "base\n")?;
    fs::write(root.join("other"), "original\n")?;
    let head = commit(&repo, &[changed, "other"], None)?;
    fs::write(root.join("other"), "already modified\n")?;
    let index_before = fs::read(repo.path().join("index"))?;
    let check =
        |stats: &CheckoutStats, incremental: bool| -> Result<(), Box<dyn std::error::Error>> {
            let actual = stats.working_tree_comparison(&repo)?;
            let expected = working_tree_comparison(&repo)?;
            assert_eq!(
                (actual.added, actual.removed),
                (expected.added, expected.removed)
            );
            let rows = |comparison: crate::repository::Comparison| {
                comparison
                    .files
                    .into_iter()
                    .map(|f| (f.path, f.lines))
                    .collect::<std::collections::BTreeMap<_, _>>()
            };
            assert_eq!(rows(actual), rows(expected));
            let list = stats.diff_files(root, "project", Scope::Uncommitted)?;
            assert_eq!(list.incremental, incremental);
            let full = read_files(root, "project", Scope::Uncommitted)?;
            let paths = |files: &FileList| {
                files
                    .files()
                    .iter()
                    .map(|entry| {
                        (
                            entry.new_path().or(entry.old_path()).map(<[u8]>::to_vec),
                            entry.status(),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(paths(&list), paths(&full));
            assert_eq!(stats.reuses_patch(&list, b"other"), incremental);
            Ok(())
        };
    let initial = CheckoutStats::default();
    check(&initial, false)?;
    fs::write(root.join(changed), "one\ntwo\n")?;
    let first = initial.edited(vec![changed.into()]);
    check(&first, true)?;
    fs::write(root.join(changed), "base\n")?;
    fs::write(root.join("new.txt"), "draft\n")?;
    let second = first.edited(vec![changed.into(), "new.txt".into()]);
    check(&second, true)?;
    assert_eq!(fs::read(repo.path().join("index"))?, index_before);

    // Simulate a late file notification racing a branch or index change.
    repo.branch("same-tip", &repo.find_commit(head)?, false)?;
    repo.set_head("refs/heads/same-tip")?;
    let branch = second.edited(vec![changed.into()]);
    check(&branch, false)?;
    let mut index = repo.index()?;
    index.add_path(Path::new("new.txt"))?;
    index.write()?;
    let staged = branch.edited(vec![changed.into()]);
    check(&staged, false)?;
    // A skipped update cannot borrow the snapshot from two batches ago.
    fs::write(root.join("other"), "new\nother\n")?;
    let skipped = staged.edited(vec!["other".into()]);
    check(&skipped.edited(vec![changed.into()]), false)?;
    Ok(())
}

#[test]
fn nested_negations_are_visible_in_counts_lists_and_patches()
-> Result<(), Box<dyn std::error::Error>> {
    let (root, repo) = fixture()?;
    let root = root.path();
    fs::create_dir_all(root.join("bar/vendor"))?;
    fs::create_dir_all(root.join("bar/private"))?;
    fs::write(
        root.join(".gitignore"),
        "foo.txt\n*.tmp\nvendor/\nprivate/\n",
    )?;
    fs::write(
        root.join("bar/.gitignore"),
        "!foo.txt\n!nested.tmp\n!vendor/\n!private/secret.tmp\n",
    )?;
    commit(&repo, &[".gitignore", "bar/.gitignore"], None)?;
    let visible = ["bar/foo.txt", "bar/nested.tmp", "bar/vendor/ok.rs"];
    for path in visible
        .into_iter()
        .chain(["bar/private/secret.tmp", "bar/hidden.tmp", "foo.txt"])
    {
        fs::write(root.join(path), "visible text\n")?;
    }
    let comparison = crate::repository::working_tree_comparison(&repo)?;
    assert_eq!(comparison.files.len(), visible.len(), "{comparison:?}");
    assert_eq!(comparison.added, 3);
    let list = read_files(root, "project", Scope::Uncommitted)?;
    assert_eq!(list.files().len(), visible.len());
    for path in visible {
        let patch = patch_at(root, &list, path.as_bytes())?;
        assert!(patch.contents.contains("+visible text"), "{path}");
    }
    Ok(())
}

#[test]
fn merge_base_and_head_use_the_current_worktree_with_literal_renames()
-> Result<(), Box<dyn std::error::Error>> {
    let (root, repo) = fixture()?;
    let root = root.path();
    let old = "[old] 中文.txt";
    let new = "[new] 中文.txt";
    fs::write(root.join(old), "unchanged rename text\nsecond line\n")?;
    fs::write(root.join("tracked"), "original\nkeep\n")?;
    fs::write(root.join("restored"), "original\n")?;
    fs::write(root.join("gone"), "delete me\n")?;
    fs::write(root.join(".gitignore"), "ignored\n")?;
    let main = commit(
        &repo,
        &[old, "tracked", "gone", "restored", ".gitignore"],
        None,
    )?;
    repo.branch("topic", &repo.find_commit(main)?, false)?;

    fs::write(root.join("main-only"), "main change\n")?;
    commit(&repo, &["main-only"], Some(main))?;
    fs::remove_file(root.join("main-only"))?;
    repo.set_head("refs/heads/topic")?;
    let mut index = repo.index()?;
    index.remove_path(Path::new("main-only"))?;
    index.write()?;
    fs::write(root.join("topic-only"), "topic change\n")?;
    let head = commit(&repo, &["topic-only"], Some(main))?;

    fs::write(root.join("tracked"), "staged\nkeep\n")?;
    fs::write(root.join("restored"), "staged but then restored\n")?;
    let mut index = repo.index()?;
    index.add_path(Path::new("tracked"))?;
    index.add_path(Path::new("restored"))?;
    index.write()?;
    fs::write(root.join("tracked"), "unstaged\nkeep\n")?;
    fs::write(root.join("restored"), "original\n")?;
    fs::remove_file(root.join("gone"))?;
    fs::rename(root.join(old), root.join(new))?;
    fs::write(root.join("[draft]"), "untracked text\n")?;
    fs::write(root.join("d"), "different untracked text\n")?;
    fs::write(root.join("ignored"), "ignored\n")?;

    let index_path = repo.path().join("index");
    let index_bytes = fs::read(&index_path)?;
    let changes = read_files(root, "project", Scope::Changes)?;
    assert_eq!(changes.base_label(), "main");
    assert_eq!(changes.base.commit, Some(main));
    assert!(position(&changes, b"topic-only").is_some());
    assert!(position(&changes, b"main-only").is_none());
    assert!(position(&changes, b"ignored").is_none());

    let uncommitted = read_files(root, "project", Scope::Uncommitted)?;
    assert_eq!(uncommitted.base_label(), "HEAD");
    assert_eq!(uncommitted.base.commit, Some(head));
    assert!(position(&uncommitted, b"topic-only").is_none());
    assert!(position(&uncommitted, b"restored").is_none());
    let changed = patch_at(root, &uncommitted, b"tracked")?;
    assert!(changed.contents.contains("-original\n+unstaged\n"));
    assert!(!changed.contents.contains("+staged"));

    let index = position(&changes, new.as_bytes()).ok_or("missing changed path")?;
    let rename = &changes.files()[index];
    assert_eq!(rename.status(), FileStatus::Renamed);
    assert_eq!(rename.old_path(), Some(old.as_bytes()));
    assert_eq!(rename.new_path(), Some(new.as_bytes()));
    let patch = read_patch(root, "project", &changes, index)?;
    assert_eq!(patch.kind, PatchKind::Metadata);
    assert_eq!(patch.project_path, Some(PathBuf::from(new)));
    assert!(patch.contents.contains("rename from"));
    assert!(patch.contents.contains("rename to"));

    let new = patch_at(root, &changes, b"[draft]")?;
    assert!(new.contents.contains("+untracked text"));
    assert!(!new.contents.contains("different untracked text"));
    let deleted = patch_at(root, &changes, b"gone")?;
    assert!(deleted.contents.contains("-delete me"));
    assert_eq!(deleted.project_path, None);
    let gone = position(&changes, b"gone").ok_or("missing deleted file")?;
    assert_eq!(changes.working_file(gone), None);
    fs::write(root.join("tracked"), "original\nkeep\n")?;
    let index = position(&uncommitted, b"tracked").ok_or("missing changed path")?;
    assert_eq!(
        read_patch(root, "project", &uncommitted, index)
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(fs::read(index_path)?, index_bytes);
    Ok(())
}

#[test]
fn unborn_head_distinguishes_binary_empty_large_and_truncated_patches()
-> Result<(), Box<dyn std::error::Error>> {
    let (root, repo) = fixture()?;
    let root = root.path();
    let index_path = repo.path().join("index");
    assert!(!index_path.exists());
    fs::write(root.join("binary"), b"a\0b\0c")?;
    fs::write(root.join("empty"), b"")?;
    fs::write(
        root.join("large"),
        vec![b'\n'; MAX_INPUT_BYTES as usize + 1],
    )?;
    fs::write(root.join("many-lines"), "line\n".repeat(MAX_PATCH_LINES))?;

    for scope in [Scope::Changes, Scope::Uncommitted] {
        let list = read_files(root, "project", scope)?;
        assert_eq!(list.base_label(), "Empty tree");
        assert_eq!(list.files().len(), 4);
        let binary = patch_at(root, &list, b"binary")?;
        assert_eq!(binary.kind, PatchKind::Binary);
        assert_eq!(binary.project_path, Some(PathBuf::from("binary")));
        assert_eq!(patch_at(root, &list, b"empty")?.kind, PatchKind::Metadata);
        assert_eq!(patch_at(root, &list, b"large")?.kind, PatchKind::TooLarge);
        let many = patch_at(root, &list, b"many-lines")?;
        assert_eq!(
            many.kind,
            PatchKind::Text {
                added: MAX_PATCH_LINES,
                removed: 0,
            }
        );
        assert!(many.truncated);
        assert_eq!(many.contents.lines().count(), MAX_PATCH_LINES);
    }
    assert!(!index_path.exists());
    Ok(())
}

#[test]
fn oversized_deleted_blobs_and_many_rename_candidates_are_bounded()
-> Result<(), Box<dyn std::error::Error>> {
    let (root, repo) = fixture()?;
    let root = root.path();
    fs::write(root.join("old"), vec![b'x'; MAX_INPUT_BYTES as usize + 1])?;
    commit(&repo, &["old"], None)?;
    fs::remove_file(root.join("old"))?;
    for index in 0..MAX_FILES {
        fs::write(root.join(format!("untracked-{index:04}")), b"one line\n")?;
    }
    let list = read_files(root, "project", Scope::Changes)?;
    assert_eq!(list.files().len(), MAX_FILES);
    assert!(list.truncated);
    assert!(list.rename_detection_limited);
    assert_eq!(patch_at(root, &list, b"old")?.kind, PatchKind::TooLarge);
    assert_eq!(
        patch_at(root, &list, b"untracked-0000")?.kind,
        PatchKind::Text {
            added: 1,
            removed: 0,
        }
    );
    Ok(())
}

#[test]
fn linked_checkout_and_nested_project_paths_stay_distinct() -> Result<(), Box<dyn std::error::Error>>
{
    let (root, repo) = fixture()?;
    let (linked, nested) = (root.path().join("linked"), root.path().join("nested"));
    fs::write(root.path().join("shared"), "base\n")?;
    let head = commit(&repo, &["shared"], None)?;
    let _worktree = repo.worktree("linked", &linked, None)?;
    fs::create_dir(&nested)?;
    fs::write(nested.join("[open]"), "nested text\n")?;
    fs::write(root.path().join("shared"), "outside project\n")?;
    fs::write(linked.join("shared"), "linked checkout\n")?;

    let list = read_files(&nested, "project", Scope::Changes)?;
    let inside = position(&list, b"nested/[open]").ok_or("missing nested file")?;
    let outside = position(&list, b"shared").ok_or("missing sibling file")?;
    assert_eq!(
        list.working_file(inside),
        Some(nested.canonicalize()?.join("[open]"))
    );
    assert_eq!(list.working_file(outside), None);
    assert_eq!(
        patch_at(&nested, &list, b"nested/[open]")?.project_path,
        Some(PathBuf::from("[open]"))
    );
    assert_eq!(patch_at(&nested, &list, b"shared")?.project_path, None);
    let linked_list = read_files(&linked, "project", Scope::Uncommitted)?;
    let linked_patch = patch_at(&linked, &linked_list, b"shared")?;
    assert!(linked_patch.contents.contains("+linked checkout"));
    assert!(!linked_patch.contents.contains("outside project"));
    assert_eq!(linked_patch.project_path, Some("shared".into()));
    assert!(read_patch(&linked, "project", &list, 0).is_err());
    assert!(read_patch(&linked, "other", &linked_list, 0).is_err());

    repo.branch("other", &repo.find_commit(head)?, false)?;
    repo.set_head("refs/heads/other")?;
    assert!(read_patch(&nested, "project", &list, 0).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn non_utf8_git_paths_match_original_bytes() -> Result<(), Box<dyn std::error::Error>> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let (root, _) = fixture()?;
    let root = root.path();
    for (name, text) in [
        (b"[raw]\xff".as_slice(), b"first\n".as_slice()),
        (b"[raw]\xfe".as_slice(), b"second\n".as_slice()),
    ] {
        fs::write(root.join(OsStr::from_bytes(name)), text)?;
    }
    let list = read_files(root, "project", Scope::Changes)?;
    let patch = patch_at(root, &list, b"[raw]\xff")?;
    assert!(patch.contents.contains("+first"));
    assert!(!patch.contents.contains("+second"));
    assert_eq!(
        patch
            .project_path
            .as_deref()
            .ok_or("expected project path")?
            .as_os_str()
            .as_bytes(),
        b"[raw]\xff"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn long_file_paths_use_the_checkout_configuration() -> Result<(), Box<dyn std::error::Error>> {
    let (root, repo) = fixture()?;
    let root = root.path();
    repo.config()?.set_bool("core.longpaths", true)?;
    let name = format!("{0}/{0}/{0}/[draft] 中文.txt", "x".repeat(100));
    let file = root.join(&name);
    fs::create_dir_all(file.parent().ok_or("missing fixture directory")?)?;
    fs::write(file, "long file path\n")?;
    assert!(root.join(&name).as_os_str().len() > 260);
    let list = read_files(root, "project", Scope::Uncommitted)?;
    let patch = patch_at(root, &list, name.as_bytes())?;
    assert!(patch.contents.contains("+long file path"));
    assert!(patch.project_path.is_some());
    Ok(())
}
