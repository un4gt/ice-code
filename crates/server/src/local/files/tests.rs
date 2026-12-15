use std::{
    fs,
    path::{Path, PathBuf},
};

use tempfile::{TempDir, tempdir};

use super::*;

fn project() -> (TempDir, PathBuf, Session, String) {
    let sandbox = tempdir().unwrap();
    let root = sandbox.path().join("work");
    fs::create_dir(&root).unwrap();
    let session = Session::open_with_config(
        &sandbox.path().join("state"),
        ice::config::ConfigFile::new(sandbox.path().join("config.toml")),
    )
    .expect("open the isolated local service");
    let id = session.open_project(&root, sandbox.path()).unwrap().id;
    (sandbox, root, session, id)
}

#[tokio::test]
async fn lists_only_immediate_entries_from_the_registered_root() {
    let (sandbox, root, session, id) = project();
    fs::create_dir(root.join("sub")).unwrap();
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(root.join("得 分.txt"), "tracked").unwrap();
    fs::write(root.join("sub/nested"), "nested").unwrap();
    fs::write(sandbox.path().join("outside"), "outside").unwrap();
    let entries = session.list_project_directory(&id, Path::new("")).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].path, Path::new("sub"));
    assert_eq!(entries[0].kind, Kind::Directory);
    assert_eq!(entries[1].path, Path::new("得 分.txt"));
    assert_eq!(entries[1].kind, Kind::File);
    assert_eq!(
        session
            .list_project_directory(&id, Path::new("sub"))
            .unwrap()[0]
            .path,
        Path::new("sub/nested")
    );
    for path in [
        Path::new("../outside"),
        Path::new("sub/../../outside"),
        Path::new("sub/./nested"),
        Path::new(".git/config"),
        sandbox.path(),
        Path::new(""),
        Path::new("sub"),
    ] {
        assert!(session.preview_project_file(&id, path).is_err(), "{path:?}");
    }
    assert!(
        session
            .list_project_directory("missing", Path::new(""))
            .is_err()
    );
    #[cfg(windows)]
    for path in [
        "C:outside",
        r"C:\outside",
        "得 分.txt:stream",
        "sub.",
        "NUL.txt",
        "COM¹",
    ] {
        assert_eq!(
            session
                .preview_project_file(&id, Path::new(path))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput,
            "{path}"
        );
    }
}

#[tokio::test]
async fn reads_bounded_utf8_and_reports_non_text() {
    let (_sandbox, root, session, id) = project();
    let mut content = vec![b'a'; PREVIEW_LIMIT - 1];
    content.extend("界".as_bytes());
    content.extend([b'b'; 64]);
    fs::write(root.join("large"), &content).unwrap();
    let preview = session
        .preview_project_file(&id, Path::new("large"))
        .unwrap();
    assert!(preview.truncated);
    assert_eq!(preview.byte_len, content.len() as u64);
    assert_eq!(
        preview.text.unwrap().as_bytes(),
        &content[..PREVIEW_LIMIT - 1]
    );

    for content in [b"hello\0world".as_slice(), b"\xff", b"\xe7"] {
        fs::write(root.join("binary"), content).unwrap();
        let preview = session
            .preview_project_file(&id, Path::new("binary"))
            .unwrap();
        assert!(preview.text.is_none());
        assert_eq!(preview.byte_len, content.len() as u64);
        assert!(!preview.truncated);
    }
    fs::write(root.join("empty"), "").unwrap();
    let preview = session
        .preview_project_file(&id, Path::new("empty"))
        .unwrap();
    assert_eq!(preview.text.as_deref(), Some(""));
    assert_eq!(preview.byte_len, 0);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn rejects_links_and_fifos_and_preserves_non_utf8_paths() {
    use std::{
        ffi::OsStr,
        os::unix::{ffi::OsStrExt, fs::symlink},
    };

    let (sandbox, root, session, id) = project();
    let outside = sandbox.path().join("work-other");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), "outside").unwrap();
    symlink(&outside, root.join("outside")).unwrap();
    symlink(root.join("missing"), root.join("dangling")).unwrap();
    symlink(&root, root.join("loop")).unwrap();
    symlink(outside.join("secret"), root.join("link")).unwrap();
    let fifo = root.join("pipe");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )
    .unwrap();
    let name = Path::new(OsStr::from_bytes(b"x\xff:back\\slash"));
    fs::write(root.join(name), "text").unwrap();
    let entries = session.list_project_directory(&id, Path::new("")).unwrap();
    assert_eq!(
        entries,
        [Entry {
            path: name.to_owned(),
            kind: Kind::File
        }]
    );
    assert_eq!(
        session
            .preview_project_file(&id, name)
            .unwrap()
            .text
            .as_deref(),
        Some("text")
    );
    for path in ["outside/secret", "link", "dangling", "loop/link", "pipe"] {
        assert!(
            session.preview_project_file(&id, Path::new(path)).is_err(),
            "{path}"
        );
    }
    assert!(
        session
            .list_project_directory(&id, Path::new("outside"))
            .is_err()
    );

    fs::rename(&root, sandbox.path().join("old-root")).unwrap();
    symlink(&outside, &root).unwrap();
    assert!(session.list_project_directory(&id, Path::new("")).is_err());
}

#[cfg(windows)]
#[tokio::test]
async fn rejects_junctions_to_inside_or_outside_the_root() {
    use std::process::Command;

    let (sandbox, root, session, id) = project();
    let outside = sandbox.path().join("work-other");
    let inside = root.join("inside");
    for target in [&outside, &inside] {
        fs::create_dir(target).unwrap();
        fs::write(target.join("file"), "text").unwrap();
        let link = root.join(format!(
            "link-{}",
            target.file_name().unwrap().to_string_lossy()
        ));
        let output = Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&link)
            .arg(target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let relative = link.strip_prefix(&root).unwrap();
        let desktop = DesktopFiles(root.clone());
        assert!(
            desktop
                .list_directory(Path::new(""))
                .expect("desktop root")
                .iter()
                .any(|e| e.path == relative && e.kind == Kind::Directory)
        );
        assert_eq!(
            desktop.list_directory(relative).expect("linked directory")[0].path,
            relative.join("file")
        );
        assert_eq!(
            desktop
                .preview(&relative.join("file"))
                .expect("linked preview")
                .text
                .as_deref(),
            Some("text")
        );
        assert!(session.list_project_directory(&id, relative).is_err());
        assert!(
            session
                .preview_project_file(&id, &relative.join("file"))
                .is_err()
        );
        assert!(
            session
                .list_project_directory(&id, Path::new(""))
                .unwrap()
                .iter()
                .all(|entry| entry.path != relative)
        );
        fs::remove_dir(&link).unwrap();
    }
}
