use std::{fs::File, io, path::Path};

use super::{Entry, Kind, allowed_name};

#[cfg(target_os = "linux")]
pub(super) use linux::{check_file, list, read, with_parent};

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        ffi::OsStr,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
    };

    use rustix::{
        fd::OwnedFd,
        fs::{self, AtFlags, CWD, Dir, FileType, Mode, OFlags, ResolveFlags},
    };

    use super::*;

    const NO_LINKS: ResolveFlags = ResolveFlags::NO_SYMLINKS.union(ResolveFlags::NO_MAGICLINKS);

    fn open(root: &Path, relative: &Path, flags: OFlags) -> io::Result<OwnedFd> {
        let root = fs::openat2(
            CWD,
            root,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            NO_LINKS,
        )?;
        let relative = if relative.as_os_str().is_empty() {
            Path::new(".")
        } else {
            relative
        };
        Ok(fs::openat2(
            &root,
            relative,
            flags | OFlags::CLOEXEC,
            Mode::empty(),
            NO_LINKS | ResolveFlags::BENEATH,
        )?)
    }

    pub(in crate::files) fn list(root: &Path, relative: &Path) -> io::Result<Vec<Entry>> {
        let directory = open(root, relative, OFlags::RDONLY | OFlags::DIRECTORY)?;
        let mut entries = Vec::new();
        for entry in Dir::read_from(&directory)? {
            let entry = entry?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." || !allowed_name(name) {
                continue;
            }
            let kind = match entry.file_type() {
                FileType::Unknown => FileType::from_raw_mode(
                    fs::statat(&directory, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW)?.st_mode,
                ),
                kind => kind,
            };
            let kind = match kind {
                FileType::Directory => Kind::Directory,
                FileType::RegularFile => Kind::File,
                _ => continue,
            };
            entries.push(Entry {
                path: relative.join(name),
                kind,
            });
        }
        Ok(entries)
    }

    fn regular_file(root: &Path, relative: &Path) -> io::Result<OwnedFd> {
        let file = open(root, relative, OFlags::PATH)?;
        if FileType::from_raw_mode(fs::fstat(&file)?.st_mode) != FileType::RegularFile {
            return Err(not_regular_file());
        }
        Ok(file)
    }

    pub(in crate::files) fn read(root: &Path, relative: &Path) -> io::Result<File> {
        // Reopen the validated inode, even if the entry is moved before the read.
        let file = regular_file(root, relative)?;
        File::open(format!("/proc/self/fd/{}", file.as_raw_fd()))
    }

    pub(in crate::files) fn check_file(root: &Path, relative: &Path) -> io::Result<()> {
        regular_file(root, relative).map(drop)
    }

    pub(in crate::files) fn with_parent<T>(
        root: &Path,
        parent: &Path,
        action: impl FnOnce(&Path) -> io::Result<T>,
    ) -> io::Result<T> {
        let dir = open(root, parent, OFlags::PATH | OFlags::DIRECTORY)?;
        // Resolve both the temporary file and its final name against the pinned directory.
        action(Path::new(&format!("/proc/self/fd/{}", dir.as_raw_fd())))
    }
}

#[cfg(target_os = "windows")]
pub(super) use native::read_selected;
#[cfg(not(target_os = "linux"))]
pub(super) use native::{check_file, list, read, with_parent};

#[cfg(not(target_os = "linux"))]
mod native {
    use std::{
        fs::{self, Metadata},
        path::PathBuf,
    };

    use ice::workspace;

    use super::*;

    fn kind(metadata: &Metadata) -> Option<Kind> {
        if metadata.is_symlink() {
            return None;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return None;
            }
        }
        if metadata.is_dir() {
            Some(Kind::Directory)
        } else if metadata.is_file() {
            Some(Kind::File)
        } else {
            None
        }
    }

    fn verify(metadata: &Metadata, expected: Kind) -> io::Result<()> {
        match kind(metadata) {
            Some(actual) if actual == expected => Ok(()),
            None => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Links and special files cannot be opened",
            )),
            Some(_) if expected == Kind::File => Err(not_regular_file()),
            Some(_) => Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "Expected a directory",
            )),
        }
    }

    #[cfg(windows)]
    fn open_verified(path: &Path, expected: Kind) -> io::Result<File> {
        open_guard(path, expected, expected == Kind::File)
    }

    #[cfg(windows)]
    fn open_guard(path: &Path, expected: Kind, share_write: bool) -> io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        let share = if share_write {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        } else {
            FILE_SHARE_READ
        };
        let file = File::options()
            .read(true)
            .share_mode(share)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        verify(&file.metadata()?, expected)?;
        Ok(file)
    }

    #[cfg(windows)]
    pub(in crate::files) fn read_selected(path: &Path) -> io::Result<File> {
        open_verified(path, Kind::File)
    }

    struct Directory {
        path: PathBuf,
        #[cfg(windows)]
        _handles: Vec<File>,
    }

    impl Directory {
        fn open(root: &Path, relative: &Path) -> io::Result<Self> {
            #[cfg(windows)]
            // Keep ancestors open without write or delete sharing while using paths below them.
            let mut handles = {
                let ancestors: Vec<_> = root.ancestors().collect();
                let mut handles = Vec::with_capacity(ancestors.len());
                for ancestor in ancestors.into_iter().rev() {
                    handles.push(open_verified(ancestor, Kind::Directory)?);
                }
                handles
            };
            if workspace::open_directory(root, root, false)? != root {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "The registered project root has changed",
                ));
            }
            let mut path = root.to_owned();
            for component in relative {
                path.push(component);
                #[cfg(windows)]
                handles.push(open_verified(&path, Kind::Directory)?);
                #[cfg(not(windows))]
                verify(&path.symlink_metadata()?, Kind::Directory)?;
            }
            Ok(Self {
                path,
                #[cfg(windows)]
                _handles: handles,
            })
        }
    }

    pub(in crate::files) fn list(root: &Path, relative: &Path) -> io::Result<Vec<Entry>> {
        list_bounded(root, relative, usize::MAX)
    }

    fn list_bounded(root: &Path, relative: &Path, limit: usize) -> io::Result<Vec<Entry>> {
        let directory = Directory::open(root, relative)?;
        let mut entries = Vec::new();
        for entry in fs::read_dir(&directory.path)? {
            let entry = entry?;
            let name = entry.file_name();
            if allowed_name(&name)
                && let Some(kind) = kind(&entry.metadata()?)
            {
                entries.push(Entry {
                    path: relative.join(name),
                    kind,
                });
                if entries.len() == limit {
                    break;
                }
            }
        }
        Ok(entries)
    }

    pub(in crate::files) fn read(root: &Path, relative: &Path) -> io::Result<File> {
        let parent = relative.parent().expect("validated file path");
        let name = relative.file_name().expect("validated file name");
        let directory = Directory::open(root, parent)?;
        let path = directory.path.join(name);
        #[cfg(windows)]
        {
            open_verified(&path, Kind::File)
        }
        #[cfg(not(windows))]
        {
            verify(&path.symlink_metadata()?, Kind::File)?;
            let file = File::open(path)?;
            verify(&file.metadata()?, Kind::File)?;
            Ok(file)
        }
    }

    pub(in crate::files) fn check_file(root: &Path, relative: &Path) -> io::Result<()> {
        read(root, relative).map(drop)
    }

    pub(in crate::files) fn with_parent<T>(
        root: &Path,
        parent: &Path,
        action: impl FnOnce(&Path) -> io::Result<T>,
    ) -> io::Result<T> {
        let directory = Directory::open(root, parent)?;
        #[cfg(windows)]
        let (_ancestors, _parent) = {
            // MoveFileEx needs write sharing on the immediate parent. Pin it
            // against deletion before releasing its stricter read-only guard.
            let parent = open_guard(&directory.path, Kind::Directory, true)?;
            let mut ancestors = directory._handles;
            ancestors.pop();
            (ancestors, parent)
        };
        action(&directory.path)
    }
}

fn not_regular_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Expected a regular file")
}

#[cfg(not(windows))]
pub(super) fn read_selected(path: &Path) -> io::Result<File> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(not_regular_file());
    };
    read(parent, Path::new(name))
}
