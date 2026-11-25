use std::fs;

use git2::{RepositoryInitOptions, Signature};

use super::*;

fn fixture() -> (tempfile::TempDir, Repository) {
    let root = tempfile::Builder::new().prefix("id").tempdir().unwrap();
    let mut options = RepositoryInitOptions::new();
    options.initial_head("main").external_template(false);
    let repo = Repository::init_opts(root.path(), &options).unwrap();
    (root, repo)
}

fn commit(repo: &Repository, paths: &[&str], parent: Option<Oid>) -> Oid {
    let mut index = repo.index().unwrap();
    for path in paths {
        index.add_path(Path::new(path)).unwrap();
    }
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature =
        Signature::new("Ice test", "ice@example.test", &git2::Time::new(42, 0)).unwrap();
    let parent = parent.map(|id| repo.find_commit(id).unwrap());
    let parents: Vec<_> = parent.iter().collect();
    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "Fixture",
        &tree,
        &parents,
    )
    .unwrap()
}

fn position(list: &FileList, path: &[u8]) -> Option<usize> {
    list.files()
        .iter()
        .position(|file| file.new_path().or(file.old_path()) == Some(path))
}

fn patch_at(root: &Path, list: &FileList, path: &[u8]) -> FilePatch {
    read_patch(root, "project", list, position(list, path).unwrap()).unwrap()
}

#[test]
fn merge_base_and_head_use_the_current_worktree_with_literal_renames() {
    let (root, repo) = fixture();
    let root = root.path();
    let old = "[old] 中文.txt";
    let new = "[new] 中文.txt";
    fs::write(root.join(old), "unchanged rename text\nsecond line\n").unwrap();
    fs::write(root.join("tracked"), "original\nkeep\n").unwrap();
    fs::write(root.join("restored"), "original\n").unwrap();
    fs::write(root.join("gone"), "delete me\n").unwrap();
    fs::write(root.join(".gitignore"), "ignored\n").unwrap();
    let main = commit(
        &repo,
        &[old, "tracked", "gone", "restored", ".gitignore"],
        None,
    );
    repo.branch("topic", &repo.find_commit(main).unwrap(), false)
        .unwrap();

    fs::write(root.join("main-only"), "main change\n").unwrap();
    commit(&repo, &["main-only"], Some(main));
    fs::remove_file(root.join("main-only")).unwrap();
    repo.set_head("refs/heads/topic").unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new("main-only")).unwrap();
    index.write().unwrap();
    fs::write(root.join("topic-only"), "topic change\n").unwrap();
    let head = commit(&repo, &["topic-only"], Some(main));

    fs::write(root.join("tracked"), "staged\nkeep\n").unwrap();
    fs::write(root.join("restored"), "staged but then restored\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("tracked")).unwrap();
    index.add_path(Path::new("restored")).unwrap();
    index.write().unwrap();
    fs::write(root.join("tracked"), "unstaged\nkeep\n").unwrap();
    fs::write(root.join("restored"), "original\n").unwrap();
    fs::remove_file(root.join("gone")).unwrap();
    fs::rename(root.join(old), root.join(new)).unwrap();
    fs::write(root.join("[draft]"), "untracked text\n").unwrap();
    fs::write(root.join("d"), "different untracked text\n").unwrap();
    fs::write(root.join("ignored"), "ignored\n").unwrap();

    let index_path = repo.path().join("index");
    let index_bytes = fs::read(&index_path).unwrap();
    let changes = read_files(root, "project", Scope::Changes).unwrap();
    assert_eq!(changes.base_label(), "main");
    assert_eq!(changes.base.commit, Some(main));
    assert!(position(&changes, b"topic-only").is_some());
    assert!(position(&changes, b"main-only").is_none());
    assert!(position(&changes, b"ignored").is_none());

    let uncommitted = read_files(root, "project", Scope::Uncommitted).unwrap();
    assert_eq!(uncommitted.base_label(), "HEAD");
    assert_eq!(uncommitted.base.commit, Some(head));
    assert!(position(&uncommitted, b"topic-only").is_none());
    assert!(position(&uncommitted, b"restored").is_none());
    let changed = patch_at(root, &uncommitted, b"tracked");
    assert!(changed.contents.contains("-original\n+unstaged\n"));
    assert!(!changed.contents.contains("+staged"));

    let index = position(&changes, new.as_bytes()).unwrap();
    let rename = &changes.files()[index];
    assert_eq!(rename.status(), FileStatus::Renamed);
    assert_eq!(rename.old_path(), Some(old.as_bytes()));
    assert_eq!(rename.new_path(), Some(new.as_bytes()));
    let patch = read_patch(root, "project", &changes, index).unwrap();
    assert_eq!(patch.kind, PatchKind::Metadata);
    assert_eq!(patch.project_path, Some(PathBuf::from(new)));
    assert!(patch.contents.contains("rename from"));
    assert!(patch.contents.contains("rename to"));

    let new = patch_at(root, &changes, b"[draft]");
    assert!(new.contents.contains("+untracked text"));
    assert!(!new.contents.contains("different untracked text"));
    let deleted = patch_at(root, &changes, b"gone");
    assert!(deleted.contents.contains("-delete me"));
    assert_eq!(deleted.project_path, None);
    fs::write(root.join("tracked"), "original\nkeep\n").unwrap();
    let index = position(&uncommitted, b"tracked").unwrap();
    assert_eq!(
        read_patch(root, "project", &uncommitted, index)
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(fs::read(index_path).unwrap(), index_bytes);
}

#[test]
fn unborn_head_distinguishes_binary_empty_large_and_truncated_patches() {
    let (root, repo) = fixture();
    let root = root.path();
    let index_path = repo.path().join("index");
    assert!(!index_path.exists());
    fs::write(root.join("binary"), b"a\0b\0c").unwrap();
    fs::write(root.join("empty"), b"").unwrap();
    fs::write(
        root.join("large"),
        vec![b'\n'; MAX_INPUT_BYTES as usize + 1],
    )
    .unwrap();
    fs::write(root.join("many-lines"), "line\n".repeat(MAX_PATCH_LINES)).unwrap();

    for scope in [Scope::Changes, Scope::Uncommitted] {
        let list = read_files(root, "project", scope).unwrap();
        assert_eq!(list.base_label(), "Empty tree");
        assert_eq!(list.files().len(), 4);
        let binary = patch_at(root, &list, b"binary");
        assert_eq!(binary.kind, PatchKind::Binary);
        assert_eq!(binary.project_path, Some(PathBuf::from("binary")));
        assert_eq!(patch_at(root, &list, b"empty").kind, PatchKind::Metadata);
        assert_eq!(patch_at(root, &list, b"large").kind, PatchKind::TooLarge);
        let many = patch_at(root, &list, b"many-lines");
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
}

#[test]
fn oversized_deleted_blobs_and_many_rename_candidates_are_bounded() {
    let (root, repo) = fixture();
    let root = root.path();
    fs::write(root.join("old"), vec![b'x'; MAX_INPUT_BYTES as usize + 1]).unwrap();
    commit(&repo, &["old"], None);
    fs::remove_file(root.join("old")).unwrap();
    for index in 0..MAX_FILES {
        fs::write(root.join(format!("untracked-{index:04}")), b"one line\n").unwrap();
    }
    let list = read_files(root, "project", Scope::Changes).unwrap();
    assert_eq!(list.files().len(), MAX_FILES);
    assert!(list.truncated);
    assert!(list.rename_detection_limited);
    assert_eq!(patch_at(root, &list, b"old").kind, PatchKind::TooLarge);
    assert_eq!(
        patch_at(root, &list, b"untracked-0000").kind,
        PatchKind::Text {
            added: 1,
            removed: 0,
        }
    );
}

#[test]
fn linked_checkout_and_nested_project_paths_stay_distinct() {
    let (root, repo) = fixture();
    let (linked, nested) = (root.path().join("linked"), root.path().join("nested"));
    fs::write(root.path().join("shared"), "base\n").unwrap();
    let head = commit(&repo, &["shared"], None);
    let _worktree = repo.worktree("linked", &linked, None).unwrap();
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("[open]"), "nested text\n").unwrap();
    fs::write(root.path().join("shared"), "outside project\n").unwrap();
    fs::write(linked.join("shared"), "linked checkout\n").unwrap();

    let list = read_files(&nested, "project", Scope::Changes).unwrap();
    assert_eq!(
        patch_at(&nested, &list, b"nested/[open]").project_path,
        Some(PathBuf::from("[open]"))
    );
    assert_eq!(patch_at(&nested, &list, b"shared").project_path, None);
    let linked_list = read_files(&linked, "project", Scope::Uncommitted).unwrap();
    let linked_patch = patch_at(&linked, &linked_list, b"shared");
    assert!(linked_patch.contents.contains("+linked checkout"));
    assert!(!linked_patch.contents.contains("outside project"));
    assert_eq!(linked_patch.project_path, Some("shared".into()));
    assert!(read_patch(&linked, "project", &list, 0).is_err());
    assert!(read_patch(&linked, "other", &linked_list, 0).is_err());

    repo.branch("other", &repo.find_commit(head).unwrap(), false)
        .unwrap();
    repo.set_head("refs/heads/other").unwrap();
    assert!(read_patch(&nested, "project", &list, 0).is_err());
}

#[cfg(unix)]
#[test]
fn non_utf8_git_paths_match_original_bytes() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let (root, _) = fixture();
    let root = root.path();
    for (name, text) in [
        (b"[raw]\xff".as_slice(), b"first\n".as_slice()),
        (b"[raw]\xfe".as_slice(), b"second\n".as_slice()),
    ] {
        fs::write(root.join(OsStr::from_bytes(name)), text).unwrap();
    }
    let list = read_files(root, "project", Scope::Changes).unwrap();
    let patch = patch_at(root, &list, b"[raw]\xff");
    assert!(patch.contents.contains("+first"));
    assert!(!patch.contents.contains("+second"));
    assert_eq!(
        patch
            .project_path
            .as_deref()
            .unwrap()
            .as_os_str()
            .as_bytes(),
        b"[raw]\xff"
    );
}

#[cfg(windows)]
#[test]
fn long_file_paths_use_the_checkout_configuration() {
    let (root, repo) = fixture();
    let root = root.path();
    repo.config()
        .unwrap()
        .set_bool("core.longpaths", true)
        .unwrap();
    let name = format!("{0}/{0}/{0}/[draft] 中文.txt", "x".repeat(100));
    let file = root.join(&name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, "long file path\n").unwrap();
    assert!(root.join(&name).as_os_str().len() > 260);
    let list = read_files(root, "project", Scope::Uncommitted).unwrap();
    let patch = patch_at(root, &list, name.as_bytes());
    assert!(patch.contents.contains("+long file path"));
    assert!(patch.project_path.is_some());
}
