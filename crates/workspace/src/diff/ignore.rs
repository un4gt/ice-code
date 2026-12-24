use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use git2::Repository;
use ignore::gitignore::{Gitignore, GitignoreBuilder};

/// libgit2 1.9 can discard a negation when the positive rule lives in
/// another file (libgit2#6461). Only inspect paths Git classified as ignored.
/// Matching exceptions are scoped to this read and never written to disk.
pub struct IgnoreRules<'repo> {
    repo: &'repo Repository,
    root: &'repo Path,
    case_insensitive: bool,
    files: HashMap<PathBuf, Gitignore>,
    restored: HashSet<PathBuf>,
}

impl<'repo> IgnoreRules<'repo> {
    pub fn new(repo: &'repo Repository) -> Result<Self, git2::Error> {
        let root = repo
            .workdir()
            .ok_or_else(|| git2::Error::from_str("Missing worktree"))?;
        Ok(Self {
            repo,
            root,
            case_insensitive: repo.config()?.get_bool("core.ignorecase").unwrap_or(false),
            files: HashMap::new(),
            restored: HashSet::new(),
        })
    }

    fn whitelisted(&mut self, path: &Path, is_dir: bool) -> bool {
        let absolute = self.root.join(path);
        for parent in path.ancestors().skip(1) {
            let rules = self.files.entry(parent.to_owned()).or_insert_with(|| {
                let dir = self.root.join(parent);
                let file = dir.join(".gitignore");
                if !file.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
                    return Gitignore::empty();
                }
                let mut builder = GitignoreBuilder::new(dir);
                if builder.case_insensitive(self.case_insensitive).is_err() {
                    return Gitignore::empty();
                }
                // An invalid glob does not invalidate the other rules.
                let _ = builder.add(file);
                builder.build().unwrap_or_else(|_| Gitignore::empty())
            });
            let matched = rules.matched(&absolute, is_dir);
            if !matched.is_none() {
                return matched.is_whitelist();
            }
        }
        false
    }

    pub fn ignored(&mut self, path: &Path) -> Result<bool, git2::Error> {
        if !self.repo.status_should_ignore(path)? {
            return Ok(false);
        }
        self.restore(path)?;
        self.repo.status_should_ignore(path)
    }

    pub(super) fn restore(&mut self, path: &Path) -> Result<(), git2::Error> {
        // A negative rule inside an excluded directory cannot re-open it.
        let mut relative = PathBuf::new();
        for part in path.components() {
            let std::path::Component::Normal(name) = part else {
                break;
            };
            if name.eq_ignore_ascii_case(".git") {
                break;
            }
            relative.push(name);
            if self.restored.contains(&relative) || !self.repo.status_should_ignore(&relative)? {
                continue;
            }
            let directory = relative != path
                || self
                    .root
                    .join(path)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_dir());
            if !self.whitelisted(&relative, directory) {
                break;
            }
            let Some(name) = relative.to_str() else { break };
            if name.contains(['\r', '\n']) {
                break;
            }
            // Pair the exact positive and negative rules in one internal source
            // so libgit2 retains the negation. Never interpret names as globs.
            let mut literal = String::from("/");
            for ch in name.chars() {
                if ch == std::path::MAIN_SEPARATOR {
                    literal.push('/');
                } else {
                    if matches!(ch, '\\' | '*' | '?' | '[' | ']' | ' ') {
                        literal.push('\\');
                    }
                    literal.push(ch);
                }
            }
            self.repo
                .add_ignore_rule(&format!("{literal}\n!{literal}\n"))?;
            self.restored.insert(relative.clone());
        }
        Ok(())
    }

    pub(super) fn count(&self) -> usize {
        self.restored.len()
    }
}

impl Drop for IgnoreRules<'_> {
    fn drop(&mut self) {
        if !self.restored.is_empty() {
            let _ = self.repo.clear_ignore_rules();
        }
    }
}
