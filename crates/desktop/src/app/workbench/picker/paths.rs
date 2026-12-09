use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BrowsePath {
    pub(super) directory: String,
    pub(super) filter: String,
    pub(super) has_trailing_separator: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TabCompletion {
    Enter(String),
    Extend(String),
}

pub(super) fn initial_query(base_dir: Option<&str>, remote: bool) -> String {
    if remote {
        return "~/".to_owned();
    }
    let trimmed = base_dir.map_or("", str::trim);
    if trimmed.is_empty() {
        return "~/".to_owned();
    }
    let anchored = trimmed == "~"
        || trimmed.starts_with("~/")
        || trimmed.starts_with('/')
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
        || trimmed.starts_with(".\\")
        || trimmed.starts_with("..\\")
        || is_windows_absolute(trimmed);
    let candidate = if anchored {
        trimmed.to_owned()
    } else {
        format!("~/{trimmed}")
    };
    ensure_trailing_separator(&candidate)
}

pub(super) fn preferred_separator(value: &str) -> char {
    if is_windows_absolute(value) {
        '\\'
    } else if value.starts_with('/') || value.starts_with("~/") {
        '/'
    } else if value.contains('\\') {
        '\\'
    } else {
        '/'
    }
}

pub(super) fn ensure_trailing_separator(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed == "~" {
        return "~/".to_owned();
    }
    if has_trailing_separator(trimmed) {
        return trimmed.to_owned();
    }
    format!("{trimmed}{}", preferred_separator(trimmed))
}

pub(super) fn directory_input(path: &Path) -> String {
    let mut text = path.to_string_lossy().into_owned();
    if !has_trailing_separator(&text) {
        text.push(std::path::MAIN_SEPARATOR);
    }
    text
}

pub(super) fn has_trailing_separator(value: &str) -> bool {
    value.ends_with('/') || value.ends_with('\\')
}

pub(super) fn clean_pasted_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].to_owned()
    } else {
        raw.to_owned()
    }
}

pub(super) fn parse_browse_path(query: &str) -> BrowsePath {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return BrowsePath {
            directory: String::new(),
            filter: String::new(),
            has_trailing_separator: false,
        };
    }
    if is_bare_windows_drive(trimmed) {
        return BrowsePath {
            directory: format!("{trimmed}\\"),
            filter: String::new(),
            has_trailing_separator: true,
        };
    }
    if trimmed == "~" {
        return BrowsePath {
            directory: "~/".to_owned(),
            filter: String::new(),
            has_trailing_separator: true,
        };
    }
    if trimmed == ".." {
        return BrowsePath {
            directory: "../".to_owned(),
            filter: String::new(),
            has_trailing_separator: true,
        };
    }
    if has_trailing_separator(trimmed) {
        return BrowsePath {
            directory: trimmed.to_owned(),
            filter: String::new(),
            has_trailing_separator: true,
        };
    }
    match trimmed.rfind(['/', '\\']) {
        Some(sep) => BrowsePath {
            directory: trimmed[..=sep].to_owned(),
            filter: trimmed[sep + 1..].to_owned(),
            has_trailing_separator: false,
        },
        None => BrowsePath {
            directory: String::new(),
            filter: trimmed.to_owned(),
            has_trailing_separator: false,
        },
    }
}

pub(super) fn append_segment(directory: &str, segment: &str, trailing_sep: bool) -> String {
    let base = ensure_trailing_separator(directory);
    if trailing_sep {
        let sep = preferred_separator(&base);
        format!("{base}{segment}{sep}")
    } else {
        format!("{base}{segment}")
    }
}

pub(super) fn clone_destination_for_folder(folder: &str, repo_name: &str) -> String {
    let repo = repo_name.trim();
    if repo.is_empty() {
        return ensure_trailing_separator(folder);
    }
    let trimmed = folder.trim().trim_end_matches(['/', '\\']);
    let leaf = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let already_named = if cfg!(windows) {
        leaf.eq_ignore_ascii_case(repo)
    } else {
        leaf == repo
    };
    if already_named {
        trimmed.to_owned()
    } else {
        append_segment(folder, repo, false)
    }
}

pub(super) fn split_parent_and_leaf(destination: &str) -> Option<(PathBuf, String)> {
    let trimmed = destination.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed == "~" || is_bare_windows_drive(trimmed) {
        return None;
    }
    let sep = trimmed.rfind(['/', '\\'])?;
    let leaf = trimmed[sep + 1..].trim();
    if leaf.is_empty() || leaf == "." || leaf == ".." {
        return None;
    }
    let parent = &trimmed[..=sep];
    Some((PathBuf::from(parent), leaf.to_owned()))
}

pub(super) fn entry_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub(super) fn filter_entries<'a>(
    entries: &'a [PathBuf],
    filter_query: &str,
    pinned_leaf: Option<&str>,
) -> (Vec<&'a PathBuf>, Option<&'a PathBuf>) {
    let names_match = |left: &str, right: &str| {
        if cfg!(windows) {
            left.eq_ignore_ascii_case(right)
        } else {
            left == right
        }
    };
    let effective_query = match pinned_leaf {
        Some(pinned) if !pinned.is_empty() && names_match(filter_query, pinned) => "",
        _ => filter_query,
    };
    let show_hidden = effective_query.starts_with('.');
    let lower_query = effective_query.to_lowercase();

    let mut scored = Vec::new();
    for entry in entries {
        let name = entry_name(entry);
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        if lower_query.is_empty() {
            scored.push((0usize, name.len(), entry));
        } else if let Some(score) = score_name(&name.to_lowercase(), &lower_query) {
            scored.push((score, name.len(), entry));
        }
    }
    if !lower_query.is_empty() {
        scored.sort_by_key(|(score, len, _)| (*score, *len));
    }

    let visible = scored
        .into_iter()
        .map(|(_, _, entry)| entry)
        .collect::<Vec<_>>();
    let exact = (!filter_query.is_empty()).then(|| {
        entries
            .iter()
            .find(|entry| names_match(&entry_name(entry), filter_query))
    });
    (visible, exact.flatten())
}

pub(super) fn tab_complete(visible: &[&PathBuf], filter_query: &str) -> Option<TabCompletion> {
    let lower_query = filter_query.to_lowercase();
    let matches = visible
        .iter()
        .map(|path| entry_name(path))
        .filter(|name| name.to_lowercase().starts_with(&lower_query))
        .collect::<Vec<_>>();
    let first = matches.first()?;
    if matches.len() == 1 {
        return Some(TabCompletion::Enter(first.clone()));
    }
    let mut prefix: Vec<char> = first.chars().collect();
    for candidate in &matches[1..] {
        let chars: Vec<char> = candidate.chars().collect();
        let mut common = 0;
        while common < prefix.len()
            && common < chars.len()
            && prefix[common]
                .to_lowercase()
                .eq(chars[common].to_lowercase())
        {
            common += 1;
        }
        prefix.truncate(common);
        if prefix.is_empty() {
            return None;
        }
    }
    let extended: String = prefix.into_iter().collect();
    (extended.len() > filter_query.len()).then_some(TabCompletion::Extend(extended))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloneUrlError {
    Empty,
    IncompleteGithubRepo,
}

pub(super) fn normalize_clone_url(raw: &str, github_mode: bool) -> Result<String, CloneUrlError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CloneUrlError::Empty);
    }
    if github_mode && is_incomplete_owner(trimmed) {
        return Err(CloneUrlError::IncompleteGithubRepo);
    }
    if is_repo_shorthand(trimmed) {
        let slug = trimmed.trim_end_matches(".git");
        return Ok(format!("https://github.com/{slug}.git"));
    }
    if let Some(github_url) = extract_github_web_clone_url(trimmed) {
        return Ok(github_url);
    }
    if github_mode {
        return Err(CloneUrlError::IncompleteGithubRepo);
    }
    Ok(trimmed.to_owned())
}

pub(super) fn infer_repo_folder_name(remote_url: &str) -> String {
    let trimmed = remote_url.trim();
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let trimmed_end = without_query.trim_end_matches(['/', '\\']);
    let tail = trimmed_end
        .rsplit(['/', '\\', ':'])
        .next()
        .unwrap_or(trimmed_end)
        .trim();
    let name = tail.strip_suffix(".git").unwrap_or(tail);
    if name.is_empty() || name == "." || name == ".." {
        String::new()
    } else {
        name.to_owned()
    }
}

pub(super) fn sanitize_project_folder_name(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        let invalid =
            matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_control();
        if invalid {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        } else {
            out.push(ch);
            prev_dash = false;
        }
    }
    let cleaned = out.trim_matches(['.', ' ', '-']).to_owned();
    if cleaned == "." || cleaned == ".." {
        String::new()
    } else {
        cleaned
    }
}

fn score_name(value: &str, query: &str) -> Option<usize> {
    if value == query {
        return Some(0);
    }
    if value.starts_with(query) {
        return Some(1000);
    }
    if let Some(index) = value.find(query) {
        let boundary = index == 0
            || value[..index]
                .chars()
                .next_back()
                .is_some_and(|ch| matches!(ch, ' ' | '-' | '_' | '.'));
        return Some(if boundary { 2000 } else { 3000 } + index);
    }
    // Ordered fuzzy subsequence match.
    let mut chars = query.chars().peekable();
    let mut first_pos = None;
    for (idx, ch) in value.chars().enumerate() {
        if chars.peek() == Some(&ch) {
            first_pos.get_or_insert(idx);
            chars.next();
            if chars.peek().is_none() {
                return Some(4000 + first_pos.unwrap_or(0));
            }
        }
    }
    None
}

fn is_bare_windows_drive(value: &str) -> bool {
    value.len() == 2 && value.as_bytes()[0].is_ascii_alphabetic() && value.as_bytes()[1] == b':'
}

fn is_windows_absolute(value: &str) -> bool {
    let bytes = value.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || value.starts_with("\\\\")
}

fn is_incomplete_owner(value: &str) -> bool {
    if let Some(owner) = value.strip_suffix('/') {
        let owner = owner.trim_end_matches('/');
        return !owner.is_empty()
            && !owner.contains('/')
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    }
    false
}

fn is_repo_shorthand(value: &str) -> bool {
    let Some((owner, repo)) = value.split_once('/') else {
        return false;
    };
    if owner.is_empty() || repo.is_empty() || repo.contains('/') || value.contains("://") {
        return false;
    }
    owner.len() <= 39
        && owner.as_bytes()[0].is_ascii_alphanumeric()
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn extract_github_web_clone_url(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    if !url.host_str()?.eq_ignore_ascii_case("github.com") {
        return None;
    }
    let mut segments = url.path_segments()?.filter(|s| !s.is_empty());
    let owner = segments.next()?;
    let repo = segments.next()?.trim_end_matches(".git");
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some(format!("https://github.com/{owner}/{repo}.git"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_query_defaults_to_home_and_normalizes_configured_dir() {
        assert_eq!(initial_query(None, false), "~/");
        assert_eq!(initial_query(Some(""), false), "~/");
        assert_eq!(initial_query(Some("Projects"), false), "~/Projects/");
        assert_eq!(initial_query(Some("D:\\work"), false), "D:\\work\\");
        assert_eq!(initial_query(Some("D:\\work"), true), "~/");
    }

    #[test]
    fn parse_browse_path_splits_directory_and_filter_and_handles_bare_drive() {
        assert_eq!(
            parse_browse_path("~/"),
            BrowsePath {
                directory: "~/".into(),
                filter: String::new(),
                has_trailing_separator: true,
            }
        );
        assert_eq!(
            parse_browse_path("~/pro"),
            BrowsePath {
                directory: "~/".into(),
                filter: "pro".into(),
                has_trailing_separator: false,
            }
        );
        assert_eq!(
            parse_browse_path("D:"),
            BrowsePath {
                directory: "D:\\".into(),
                filter: String::new(),
                has_trailing_separator: true,
            }
        );
        assert_eq!(
            parse_browse_path("proj"),
            BrowsePath {
                directory: String::new(),
                filter: "proj".into(),
                has_trailing_separator: false,
            }
        );
        assert_eq!(append_segment("", "project", true), "project/");
        assert_eq!(append_segment("", "project-", false), "project-");
        assert_eq!(
            parse_browse_path(".."),
            BrowsePath {
                directory: "../".into(),
                filter: String::new(),
                has_trailing_separator: true,
            }
        );
    }

    #[test]
    fn filter_entries_hides_dotfiles_until_typed_and_ranks_matches() {
        let entries = vec![
            PathBuf::from("/home/.git"),
            PathBuf::from("/home/my-app"),
            PathBuf::from("/home/app"),
            PathBuf::from("/home/alpha-project"),
        ];
        let (visible, exact) = filter_entries(&entries, "", None);
        assert_eq!(visible.len(), 3);
        assert!(exact.is_none());

        let (dot_visible, _) = filter_entries(&entries, ".g", None);
        assert_eq!(dot_visible, vec![&entries[0]]);

        let (ranked, exact) = filter_entries(&entries, "app", None);
        assert_eq!(exact, Some(&entries[2]));
        assert_eq!(ranked[0], &entries[2]);
        assert_eq!(ranked[1], &entries[1]);
    }

    #[test]
    fn tab_complete_enters_unique_match_or_extends_shared_prefix() {
        let entries = [
            PathBuf::from("/home/project-alpha"),
            PathBuf::from("/home/project-beta"),
            PathBuf::from("/home/docs"),
        ];
        let refs: Vec<&PathBuf> = entries.iter().collect();
        assert_eq!(
            tab_complete(&refs, "do"),
            Some(TabCompletion::Enter("docs".into()))
        );
        assert_eq!(
            tab_complete(&refs, "pro"),
            Some(TabCompletion::Extend("project-".into()))
        );
    }

    #[test]
    fn normalize_clone_url_handles_shorthand_web_pages_and_prevents_nested_clone_dir() {
        assert_eq!(
            normalize_clone_url("un4gt/ice-code", true),
            Ok("https://github.com/un4gt/ice-code.git".into())
        );
        assert_eq!(
            normalize_clone_url("https://github.com/un4gt/ice-code/tree/main", false),
            Ok("https://github.com/un4gt/ice-code.git".into())
        );
        assert_eq!(
            normalize_clone_url("un4gt/", true),
            Err(CloneUrlError::IncompleteGithubRepo)
        );
        assert_eq!(
            infer_repo_folder_name("git@github.com:un4gt/ice-code.git"),
            "ice-code"
        );
        assert_eq!(
            clone_destination_for_folder("~/work/ice-code", "ice-code"),
            "~/work/ice-code"
        );
        assert_eq!(
            clone_destination_for_folder("~/work/", "ice-code"),
            "~/work/ice-code"
        );
    }
}
