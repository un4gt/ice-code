use ice::provider::inventory::Skill;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
struct Source {
    path: PathBuf,
    include_only: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
}
impl Source {
    fn allows(&self, name: &str) -> bool {
        self.include_only
            .as_ref()
            .is_none_or(|items| items.is_empty() || items.iter().any(|s| s == name))
            && !self.exclude.iter().flatten().any(|s| s == name)
    }
}
#[derive(Default, Deserialize)]
struct Manifest {
    inherits: Option<Vec<Source>>,
    entries: Option<Vec<Source>>,
}
struct Scanner {
    skills: Vec<Skill>,
    bytes: usize,
    entries: usize,
}
impl Scanner {
    fn read(&mut self, path: &Path) -> io::Result<Option<String>> {
        let file = match fs::File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if !file.metadata()?.is_file() {
            return Ok(None);
        }
        let limit = self.bytes.min(1_000_000);
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > limit {
            return Err(io::Error::other(
                "Antigravity skill scan byte limit exceeded",
            ));
        }
        self.bytes -= bytes.len();
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }
    fn skill(&mut self, path: &Path, scope: &str, filters: &[&Source]) -> io::Result<()> {
        let name = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if !filters.iter().all(|f| f.allows(name)) {
            return Ok(());
        }
        let Some(data) = self.read(path)? else {
            return Ok(());
        };
        let mut lines = data.lines();
        if lines.next() != Some("---") {
            return Ok(());
        }
        let mut name = None;
        let mut description = None;
        for line in lines.take_while(|s| *s != "---") {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim().trim_matches(['\'', '"']);
            match key {
                "name" if !value.is_empty() => name = Some(value),
                "description" if !value.is_empty() => description = Some(value.to_owned()),
                _ => {}
            }
        }
        let Some(name) = name else { return Ok(()) };
        if !self.skills.iter().any(|s| s.name == name) {
            self.skills.push(Skill {
                name: name.into(),
                path: path.to_string_lossy().into_owned(),
                scope: Some(scope.into()),
                enabled: true,
                description,
                short_description: None,
                display_name: None,
                user_invocable: None,
            });
        }
        Ok(())
    }
    fn directory(
        &mut self,
        dir: &Path,
        scope: &str,
        root_only: bool,
        filters: &[&Source],
    ) -> io::Result<()> {
        if dir.is_file() {
            return if dir
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("SKILL.md"))
            {
                self.skill(dir, scope, filters)
            } else {
                Ok(())
            };
        }
        if !dir.is_dir() {
            return Ok(());
        }
        let own = dir.join("SKILL.md");
        if !root_only && own.is_file() {
            return self.skill(&own, scope, filters);
        }
        let mut children = Vec::new();
        for entry in fs::read_dir(dir)? {
            self.entries = self
                .entries
                .checked_sub(1)
                .ok_or_else(|| io::Error::other("Antigravity skill scan entry limit exceeded"))?;
            children.push(entry?.path());
        }
        children.sort();
        for child in children.into_iter().filter(|p| p.is_dir()) {
            self.skill(&child.join("SKILL.md"), scope, filters)?;
        }
        Ok(())
    }
    fn manifest(
        &mut self,
        path: &Path,
        base: &Path,
        scope: &str,
        filters: &[&Source],
        visiting: &mut BTreeSet<PathBuf>,
    ) -> io::Result<()> {
        if filters.len() > 10 || !visiting.insert(path.to_owned()) {
            return Ok(());
        }
        if let Some(data) = self.read(path)?
            && let Ok(manifest) = serde_json::from_str::<Manifest>(&data)
        {
            for source in manifest.inherits.iter().flatten() {
                let child = base.join(&source.path);
                let mut next = filters.to_vec();
                next.push(source);
                self.manifest(
                    &child,
                    child.parent().unwrap_or(base),
                    scope,
                    &next,
                    visiting,
                )?;
            }
            for source in manifest.entries.iter().flatten() {
                let mut next = filters.to_vec();
                next.push(source);
                self.directory(&base.join(&source.path), scope, false, &next)?;
            }
        }
        visiting.remove(path);
        Ok(())
    }
}

pub fn discover(cwd: &Path, profile: &Path, home: Option<&Path>) -> io::Result<Vec<Skill>> {
    let mut scan = Scanner {
        skills: Vec::new(),
        bytes: 8_000_000,
        entries: 10_000,
    };
    if let Some(home) = home {
        scan.directory(&home.join(".gemini/config/skills"), "user", false, &[])?;
        scan.directory(&home.join(".gemini/skills"), "user", false, &[])?;
    }
    scan.directory(&cwd.join(".gemini/skills"), "project", false, &[])?;
    if let Some(home) = home {
        scan.directory(
            &home.join(".gemini/antigravity-cli/skills"),
            "user",
            false,
            &[],
        )?;
        scan.directory(
            &home.join(".gemini/antigravity-cli/builtin/skills"),
            "builtin",
            true,
            &[],
        )?;
        for parent in [".agents", ".agent"] {
            scan.directory(&home.join(parent).join("skills"), "user", true, &[])?;
        }
    }
    for parent in [".agents", ".agent"] {
        scan.directory(&cwd.join(parent).join("skills"), "project", true, &[])?;
    }
    let mut visited = BTreeSet::new();
    for parent in [".agents", ".agent"] {
        scan.manifest(
            &cwd.join(parent).join("skills.json"),
            cwd,
            "project",
            &[],
            &mut visited,
        )?;
        if let Some(home) = home {
            scan.manifest(
                &home.join(parent).join("skills.json"),
                home,
                "user",
                &[],
                &mut visited,
            )?;
        }
    }
    for dir in [
        Some(profile.join("config")),
        home.map(|h| h.join(".gemini/config")),
    ]
    .into_iter()
    .flatten()
    {
        scan.manifest(&dir.join("skills.json"), &dir, "user", &[], &mut visited)?;
    }
    Ok(scan.skills)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_includes_user_agents_and_builtin_skills() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let cwd = root.path().join("workspace");
        let profile = root.path().join("profile");
        let home = root.path().join("home");
        fs::create_dir_all(&cwd)?;
        fs::create_dir_all(&profile)?;
        let global_skill = home.join(".agents/skills/git-commit");
        let builtin_skill = home.join(".gemini/antigravity-cli/builtin/skills/agy-guide");
        fs::create_dir_all(&global_skill)?;
        fs::create_dir_all(&builtin_skill)?;
        fs::write(
            global_skill.join("SKILL.md"),
            "---\nname: git-commit\ndescription: Commit changes\n---\n",
        )?;
        fs::write(
            builtin_skill.join("SKILL.md"),
            "---\nname: agy-guide\ndescription: Builtin guide\n---\n",
        )?;

        let skills = discover(&cwd, &profile, Some(&home))?;
        let names: Vec<_> = skills.iter().map(|skill| skill.name.as_str()).collect();
        assert!(names.contains(&"git-commit"), "found: {names:?}");
        assert!(names.contains(&"agy-guide"), "found: {names:?}");
        Ok(())
    }
}
