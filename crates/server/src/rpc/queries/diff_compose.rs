//! Net unified-diff composition across multiple turns and whitespace filtering.

use std::collections::BTreeMap;

use git2::{DiffOptions, Patch};
use ice::orchestration::Run;

const CONTEXT_LINES: u32 = 3;

#[derive(Clone, Debug)]
struct FilePatch {
    old_path: Option<String>,
    new_path: Option<String>,
    old_mode: Option<String>,
    new_mode: Option<String>,
    raw_fallback: Option<String>,
    is_binary: bool,
    hunks: Vec<Hunk>,
}

#[derive(Clone, Debug)]
struct Hunk {
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    lines: Vec<HunkLine>,
}

#[derive(Clone, Debug)]
enum HunkLine {
    Context(String),
    Remove(String),
    Add(String),
    NoNewline,
}

impl FilePatch {
    fn key_path(&self) -> Option<&str> {
        self.new_path.as_deref().or(self.old_path.as_deref())
    }

    fn is_noop(&self) -> bool {
        if self.raw_fallback.is_some() || self.is_binary {
            return false;
        }
        if !self.hunks.is_empty() {
            return false;
        }
        self.old_path == self.new_path && self.old_mode == self.new_mode
    }
}

pub(super) fn compose_run_diffs(
    runs: &[Run],
    from_turn: usize,
    to_turn: usize,
    ignore_whitespace: bool,
    max_bytes: usize,
    truncated_marker: &str,
) -> String {
    if from_turn >= to_turn || from_turn >= runs.len() {
        return String::new();
    }
    let end = to_turn.min(runs.len());
    let mut files: Vec<FilePatch> = Vec::new();
    for run in &runs[from_turn..end] {
        let Some(patch) = run.diff.as_deref().filter(|p| !p.is_empty()) else {
            continue;
        };
        let parsed = parse_unified_diff(patch);
        for next_file in parsed {
            merge_file_patch(&mut files, next_file);
        }
    }

    let mut combined = String::new();
    let mut truncated = false;
    for mut file in files {
        if ignore_whitespace {
            filter_file_whitespace(&mut file);
        }
        if file.is_noop() {
            continue;
        }
        let rendered = render_file_patch(&file);
        if rendered.is_empty() {
            continue;
        }
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        if combined.len() + rendered.len() > max_bytes {
            let remaining = max_bytes.saturating_sub(combined.len());
            let cut = floor_char_boundary(&rendered, remaining);
            combined.push_str(&rendered[..cut]);
            truncated = true;
            break;
        }
        combined.push_str(&rendered);
    }
    if truncated && !combined.ends_with(truncated_marker) {
        combined.push_str(truncated_marker);
    }
    combined
}

fn parse_unified_diff(input: &str) -> Vec<FilePatch> {
    let lines: Vec<&str> = input.lines().collect();
    let mut sections: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].starts_with("diff --git ") {
            if let Some(last) = sections.last_mut()
                && last.1 == usize::MAX
            {
                last.1 = i;
            }
            sections.push((i, usize::MAX));
        } else if sections.is_empty()
            && lines[i].starts_with("--- ")
            && lines
                .get(i + 1)
                .is_some_and(|next| next.starts_with("+++ "))
        {
            sections.push((i, usize::MAX));
        }
        i += 1;
    }
    if let Some(last) = sections.last_mut()
        && last.1 == usize::MAX
    {
        last.1 = lines.len();
    }
    if sections.is_empty() {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        return vec![FilePatch {
            old_path: None,
            new_path: None,
            old_mode: None,
            new_mode: None,
            raw_fallback: Some(input.to_owned()),
            is_binary: false,
            hunks: Vec::new(),
        }];
    }

    sections
        .into_iter()
        .map(|(start, end)| parse_file_section(&lines[start..end]))
        .collect()
}

fn parse_file_section(section: &[&str]) -> FilePatch {
    let mut old_path: Option<String> = None;
    let mut new_path: Option<String> = None;
    let mut old_mode: Option<String> = None;
    let mut new_mode: Option<String> = None;
    let mut is_binary = false;
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut saw_git_header = false;
    let mut saw_file_markers = false;

    let mut idx = 0;
    while idx < section.len() {
        let line = section[idx];
        if let Some(rest) = line.strip_prefix("diff --git ") {
            saw_git_header = true;
            if let Some((a, b)) = parse_git_diff_paths(rest) {
                old_path = Some(a);
                new_path = Some(b);
            }
            idx += 1;
            continue;
        }
        if let Some(mode) = line.strip_prefix("new file mode ") {
            old_path = None;
            new_mode = Some(mode.trim().to_owned());
            idx += 1;
            continue;
        }
        if let Some(mode) = line.strip_prefix("deleted file mode ") {
            new_path = None;
            old_mode = Some(mode.trim().to_owned());
            idx += 1;
            continue;
        }
        if let Some(mode) = line.strip_prefix("old mode ") {
            old_mode = Some(mode.trim().to_owned());
            idx += 1;
            continue;
        }
        if let Some(mode) = line.strip_prefix("new mode ") {
            new_mode = Some(mode.trim().to_owned());
            idx += 1;
            continue;
        }
        if let Some(from) = line.strip_prefix("rename from ") {
            old_path = Some(unquote_git_path(from.trim()));
            idx += 1;
            continue;
        }
        if let Some(to) = line.strip_prefix("rename to ") {
            new_path = Some(unquote_git_path(to.trim()));
            idx += 1;
            continue;
        }
        if line.starts_with("Binary files ") || line == "GIT binary patch" {
            is_binary = true;
            break;
        }
        if let Some(raw) = line.strip_prefix("--- ") {
            saw_file_markers = true;
            old_path = parse_patch_header_path(raw);
            idx += 1;
            continue;
        }
        if let Some(raw) = line.strip_prefix("+++ ") {
            saw_file_markers = true;
            new_path = parse_patch_header_path(raw);
            idx += 1;
            continue;
        }
        if let Some((old_start, old_count, new_start, new_count)) = parse_hunk_header(line) {
            idx += 1;
            let mut hunk_lines = Vec::new();
            while idx < section.len() {
                let body = section[idx];
                if body.starts_with("@@ ") && parse_hunk_header(body).is_some() {
                    break;
                }
                if let Some(rest) = body.strip_prefix(' ') {
                    hunk_lines.push(HunkLine::Context(rest.to_owned()));
                } else if let Some(rest) = body.strip_prefix('-') {
                    hunk_lines.push(HunkLine::Remove(rest.to_owned()));
                } else if let Some(rest) = body.strip_prefix('+') {
                    hunk_lines.push(HunkLine::Add(rest.to_owned()));
                } else if body.starts_with("\\ No newline at end of file") {
                    hunk_lines.push(HunkLine::NoNewline);
                } else if body.is_empty() {
                    hunk_lines.push(HunkLine::Context(String::new()));
                } else {
                    break;
                }
                idx += 1;
            }
            hunks.push(Hunk {
                old_start,
                old_count,
                new_start,
                new_count,
                lines: hunk_lines,
            });
            continue;
        }
        idx += 1;
    }

    let raw_text = || {
        let mut s = section.join("\n");
        s.push('\n');
        s
    };

    if is_binary {
        return FilePatch {
            old_path,
            new_path,
            old_mode,
            new_mode,
            raw_fallback: Some(raw_text()),
            is_binary: true,
            hunks: Vec::new(),
        };
    }

    // Preserve minimal synthetic diffs (e.g. `diff --git a/a.rs b/a.rs\n+hello\n` with no `@@` header).
    if hunks.is_empty() && saw_git_header && !saw_file_markers {
        let has_inline_changes = section
            .iter()
            .skip(1)
            .any(|line| line.starts_with('+') || line.starts_with('-'));
        if has_inline_changes {
            return FilePatch {
                old_path,
                new_path,
                old_mode,
                new_mode,
                raw_fallback: Some(raw_text()),
                is_binary: false,
                hunks: Vec::new(),
            };
        }
    }

    FilePatch {
        old_path,
        new_path,
        old_mode,
        new_mode,
        raw_fallback: None,
        is_binary: false,
        hunks,
    }
}

fn parse_git_diff_paths(rest: &str) -> Option<(String, String)> {
    let trimmed = rest.trim();
    if trimmed.starts_with('"') {
        let end_a = find_quoted_end(trimmed)?;
        let a_raw = &trimmed[..=end_a];
        let b_raw = trimmed[end_a + 1..].trim();
        return Some((
            strip_ab_prefix(&unquote_git_path(a_raw)),
            strip_ab_prefix(&unquote_git_path(b_raw)),
        ));
    }
    let marker = " b/";
    if let Some(pos) = trimmed.find(marker) {
        let a = strip_ab_prefix(&trimmed[..pos]);
        let b = strip_ab_prefix(&trimmed[pos + 1..]);
        return Some((a, b));
    }
    let (a, b) = trimmed.split_once(' ')?;
    Some((strip_ab_prefix(a), strip_ab_prefix(b)))
}

fn find_quoted_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn parse_patch_header_path(raw: &str) -> Option<String> {
    let trimmed = raw.split('\t').next().unwrap_or(raw).trim();
    if trimmed == "/dev/null" {
        return None;
    }
    Some(strip_ab_prefix(&unquote_git_path(trimmed)))
}

fn unquote_git_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed[1..trimmed.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        trimmed.to_owned()
    }
}

fn strip_ab_prefix(path: &str) -> String {
    path.strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .unwrap_or(path)
        .to_owned()
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old_part, new_part) = ranges.split_once(" +")?;
    let (old_start, old_count) = parse_range(old_part)?;
    let (new_start, new_count) = parse_range(new_part)?;
    Some((old_start, old_count, new_start, new_count))
}

fn parse_range(part: &str) -> Option<(usize, usize)> {
    match part.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((part.parse().ok()?, 1)),
    }
}

fn merge_file_patch(files: &mut Vec<FilePatch>, next: FilePatch) {
    let match_key = next.old_path.as_deref().or(next.new_path.as_deref());
    let existing_pos = match_key.and_then(|key| {
        files
            .iter()
            .position(|existing| existing.key_path() == Some(key))
    });
    let Some(pos) = existing_pos else {
        files.push(next);
        return;
    };

    let prev = &mut files[pos];
    if prev.raw_fallback.is_some() || next.raw_fallback.is_some() {
        // Cannot structurally compose raw/binary sections; preserve net state where clear.
        if prev.old_path.is_none() && next.new_path.is_none() {
            files.remove(pos);
            return;
        }
        if next.is_binary {
            prev.new_path = next.new_path;
            prev.new_mode = next.new_mode.or(prev.new_mode.take());
            prev.is_binary = true;
            prev.hunks.clear();
            prev.raw_fallback = next.raw_fallback;
            return;
        }
        files.push(next);
        return;
    }

    // File created in an earlier turn and deleted in a later turn cancels out completely.
    if prev.old_path.is_none() && next.new_path.is_none() {
        files.remove(pos);
        return;
    }

    let composed_hunks = compose_hunks(&prev.hunks, &next.hunks);
    prev.new_path = next.new_path;
    if next.new_mode.is_some() {
        prev.new_mode = next.new_mode;
    }
    prev.hunks = composed_hunks;
    if prev.is_noop() {
        files.remove(pos);
    }
}

#[derive(Clone, Debug)]
enum FirstMidState {
    Kept(String),
    Added(String),
}

#[derive(Clone, Debug)]
enum SecondMidState {
    Kept(String),
    Removed(String),
}

/// Composes sequential hunks `A -> B` (`first`) and `B -> C` (`second`) into net `A -> C` hunks.
fn compose_hunks(first: &[Hunk], second: &[Hunk]) -> Vec<Hunk> {
    if first.is_empty() {
        return second.to_vec();
    }
    if second.is_empty() {
        return first.to_vec();
    }

    // Map every line and insertion point of intermediate version B (1-based line numbers).
    let mut first_removed_before: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut first_mid: BTreeMap<usize, FirstMidState> = BTreeMap::new();
    let mut second_added_before: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut second_mid: BTreeMap<usize, SecondMidState> = BTreeMap::new();
    let mut intervals: Vec<(usize, usize)> = Vec::new();
    let mut first_deltas: Vec<(usize, isize)> = Vec::new();
    let mut second_deltas: Vec<(usize, isize)> = Vec::new();

    for hunk in first {
        let mid_start = if hunk.new_count == 0 {
            hunk.new_start + 1
        } else {
            hunk.new_start.max(1)
        };
        let mut cursor = mid_start;
        for line in &hunk.lines {
            match line {
                HunkLine::Context(text) => {
                    first_mid.insert(cursor, FirstMidState::Kept(text.clone()));
                    cursor += 1;
                }
                HunkLine::Add(text) => {
                    first_mid.insert(cursor, FirstMidState::Added(text.clone()));
                    cursor += 1;
                }
                HunkLine::Remove(text) => {
                    first_removed_before
                        .entry(cursor)
                        .or_default()
                        .push(text.clone());
                }
                HunkLine::NoNewline => {}
            }
        }
        let mid_end = cursor;
        intervals.push((mid_start, mid_end));
        let delta = hunk.new_count as isize - hunk.old_count as isize;
        first_deltas.push((mid_end, delta));
    }

    for hunk in second {
        let mid_start = if hunk.old_count == 0 {
            hunk.old_start + 1
        } else {
            hunk.old_start.max(1)
        };
        let mut cursor = mid_start;
        for line in &hunk.lines {
            match line {
                HunkLine::Context(text) => {
                    second_mid.insert(cursor, SecondMidState::Kept(text.clone()));
                    cursor += 1;
                }
                HunkLine::Remove(text) => {
                    second_mid.insert(cursor, SecondMidState::Removed(text.clone()));
                    cursor += 1;
                }
                HunkLine::Add(text) => {
                    second_added_before
                        .entry(cursor)
                        .or_default()
                        .push(text.clone());
                }
                HunkLine::NoNewline => {}
            }
        }
        let mid_end = cursor;
        intervals.push((mid_start, mid_end));
        let delta = hunk.new_count as isize - hunk.old_count as isize;
        second_deltas.push((mid_end, delta));
    }

    // Merge overlapping or touching intervals on intermediate version B.
    intervals.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in intervals {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }

    let mut out_hunks = Vec::new();
    for (start, end) in merged {
        let delta_first_before: isize = first_deltas
            .iter()
            .filter(|(hunk_end, _)| *hunk_end < start)
            .map(|(_, delta)| *delta)
            .sum();
        let delta_second_before: isize = second_deltas
            .iter()
            .filter(|(hunk_end, _)| *hunk_end < start)
            .map(|(_, delta)| *delta)
            .sum();

        let region_old_start = (start as isize - delta_first_before).max(1) as usize;
        let region_new_start = (start as isize + delta_second_before).max(1) as usize;

        let mut old_lines: Vec<String> = Vec::new();
        let mut new_lines: Vec<String> = Vec::new();

        for mid in start..end {
            if let Some(removed) = first_removed_before.get(&mid) {
                old_lines.extend(removed.iter().cloned());
            }
            if let Some(added) = second_added_before.get(&mid) {
                new_lines.extend(added.iter().cloned());
            }
            match (first_mid.get(&mid), second_mid.get(&mid)) {
                (Some(FirstMidState::Kept(a)), Some(SecondMidState::Kept(c))) => {
                    old_lines.push(a.clone());
                    new_lines.push(c.clone());
                }
                (Some(FirstMidState::Kept(a)), Some(SecondMidState::Removed(_))) => {
                    old_lines.push(a.clone());
                }
                (Some(FirstMidState::Kept(a)), None) => {
                    old_lines.push(a.clone());
                    new_lines.push(a.clone());
                }
                (Some(FirstMidState::Added(_)), Some(SecondMidState::Kept(c))) => {
                    new_lines.push(c.clone());
                }
                (Some(FirstMidState::Added(_)), Some(SecondMidState::Removed(_))) => {
                    // Added in turn 1 and removed in turn 2 -> net no-op.
                }
                (Some(FirstMidState::Added(b)), None) => {
                    new_lines.push(b.clone());
                }
                (None, Some(SecondMidState::Kept(c))) => {
                    old_lines.push(c.clone());
                    new_lines.push(c.clone());
                }
                (None, Some(SecondMidState::Removed(b))) => {
                    old_lines.push(b.clone());
                }
                (None, None) => {}
            }
        }
        // Trailing deletions/insertions anchored at `end`.
        if let Some(removed) = first_removed_before.get(&end) {
            old_lines.extend(removed.iter().cloned());
        }
        if let Some(added) = second_added_before.get(&end) {
            new_lines.extend(added.iter().cloned());
        }

        if old_lines == new_lines {
            continue;
        }
        out_hunks.extend(diff_line_buffers(
            &old_lines,
            &new_lines,
            region_old_start,
            region_new_start,
            false,
        ));
    }

    out_hunks
}

fn filter_file_whitespace(file: &mut FilePatch) {
    if file.is_binary {
        return;
    }
    if let Some(raw) = &file.raw_fallback {
        // Synthetic patch without `@@` headers: check if any non-whitespace +/- change exists.
        let mut removed = Vec::new();
        let mut added = Vec::new();
        for line in raw.lines().skip(1) {
            if let Some(rest) = line.strip_prefix('-') {
                removed.push(rest.to_owned());
            } else if let Some(rest) = line.strip_prefix('+') {
                added.push(rest.to_owned());
            }
        }
        if !removed.is_empty() || !added.is_empty() {
            let filtered = diff_line_buffers(&removed, &added, 1, 1, true);
            if filtered.is_empty() {
                file.raw_fallback = None;
                file.hunks.clear();
            }
        }
        return;
    }

    let mut kept = Vec::new();
    for hunk in &file.hunks {
        let mut old_lines = Vec::new();
        let mut new_lines = Vec::new();
        for line in &hunk.lines {
            match line {
                HunkLine::Context(text) => {
                    old_lines.push(text.clone());
                    new_lines.push(text.clone());
                }
                HunkLine::Remove(text) => old_lines.push(text.clone()),
                HunkLine::Add(text) => new_lines.push(text.clone()),
                HunkLine::NoNewline => {}
            }
        }
        let region_old_start = if hunk.old_count == 0 {
            hunk.old_start + 1
        } else {
            hunk.old_start.max(1)
        };
        let region_new_start = if hunk.new_count == 0 {
            hunk.new_start + 1
        } else {
            hunk.new_start.max(1)
        };
        kept.extend(diff_line_buffers(
            &old_lines,
            &new_lines,
            region_old_start,
            region_new_start,
            true,
        ));
    }
    file.hunks = kept;
}

fn diff_line_buffers(
    old_lines: &[String],
    new_lines: &[String],
    region_old_start: usize,
    region_new_start: usize,
    ignore_whitespace: bool,
) -> Vec<Hunk> {
    let old_buf = join_lines(old_lines);
    let new_buf = join_lines(new_lines);
    let mut opts = DiffOptions::new();
    opts.context_lines(CONTEXT_LINES);
    if ignore_whitespace {
        opts.ignore_whitespace(true);
    }
    let Ok(mut patch) = Patch::from_buffers(
        old_buf.as_bytes(),
        None,
        new_buf.as_bytes(),
        None,
        Some(&mut opts),
    ) else {
        return Vec::new();
    };
    let Ok(buf) = patch.to_buf() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&buf);
    let mut parsed_hunks = Vec::new();
    for file in parse_unified_diff(&text) {
        for mut hunk in file.hunks {
            hunk.old_start = shift_hunk_start(hunk.old_start, hunk.old_count, region_old_start);
            hunk.new_start = shift_hunk_start(hunk.new_start, hunk.new_count, region_new_start);
            parsed_hunks.push(hunk);
        }
    }
    parsed_hunks
}

fn shift_hunk_start(local_start: usize, count: usize, region_start: usize) -> usize {
    let offset = region_start.saturating_sub(1);
    if count == 0 {
        local_start + offset
    } else {
        local_start.saturating_add(offset)
    }
}

fn join_lines(lines: &[String]) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn render_file_patch(file: &FilePatch) -> String {
    if let Some(raw) = &file.raw_fallback {
        return raw.clone();
    }
    let a_header = file
        .old_path
        .as_deref()
        .or(file.new_path.as_deref())
        .unwrap_or("file");
    let b_header = file
        .new_path
        .as_deref()
        .or(file.old_path.as_deref())
        .unwrap_or("file");
    let mut out = String::new();
    out.push_str(&format!("diff --git a/{a_header} b/{b_header}\n"));
    if file.old_path.is_none() {
        let mode = file.new_mode.as_deref().unwrap_or("100644");
        out.push_str(&format!("new file mode {mode}\n"));
    } else if file.new_path.is_none() {
        let mode = file.old_mode.as_deref().unwrap_or("100644");
        out.push_str(&format!("deleted file mode {mode}\n"));
    } else {
        if let (Some(old_mode), Some(new_mode)) = (&file.old_mode, &file.new_mode)
            && old_mode != new_mode
        {
            out.push_str(&format!("old mode {old_mode}\nnew mode {new_mode}\n"));
        }
        if let (Some(from), Some(to)) = (&file.old_path, &file.new_path)
            && from != to
        {
            out.push_str(&format!("rename from {from}\nrename to {to}\n"));
        }
    }
    if !file.hunks.is_empty() {
        match &file.old_path {
            Some(old) => out.push_str(&format!("--- a/{old}\n")),
            None => out.push_str("--- /dev/null\n"),
        }
        match &file.new_path {
            Some(new) => out.push_str(&format!("+++ b/{new}\n")),
            None => out.push_str("+++ /dev/null\n"),
        }
        for hunk in &file.hunks {
            out.push_str(&format!(
                "@@ -{},{} +{},{} @@\n",
                hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
            ));
            for line in &hunk.lines {
                match line {
                    HunkLine::Context(text) => {
                        out.push(' ');
                        out.push_str(text);
                        out.push('\n');
                    }
                    HunkLine::Remove(text) => {
                        out.push('-');
                        out.push_str(text);
                        out.push('\n');
                    }
                    HunkLine::Add(text) => {
                        out.push('+');
                        out.push_str(text);
                        out.push('\n');
                    }
                    HunkLine::NoNewline => {
                        out.push_str("\\ No newline at end of file\n");
                    }
                }
            }
        }
    }
    out
}

fn floor_char_boundary(text: &str, max_bytes: usize) -> usize {
    if max_bytes >= text.len() {
        return text.len();
    }
    let mut boundary = max_bytes;
    while boundary > 0 && !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    boundary
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::orchestration::ModelSelection;

    fn run_with_diff(diff: &str) -> Run {
        let mut run = Run::new(
            ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
            },
            Default::default(),
            "m".into(),
            "p".into(),
            vec![],
        );
        run.diff = Some(diff.to_owned());
        run
    }

    #[test]
    fn cancels_out_addition_followed_by_deletion() {
        let r1 = run_with_diff(
            "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1,3 @@\n line1\n+added\n line2\n",
        );
        let r2 = run_with_diff(
            "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,2 @@\n line1\n-added\n line2\n",
        );
        let net = compose_run_diffs(&[r1, r2], 0, 2, false, 1024 * 1024, "\n\n[truncated]");
        assert_eq!(net, "");
    }

    #[test]
    fn merges_consecutive_edits_to_same_line_into_single_net_hunk() {
        let r1 = run_with_diff(
            "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,3 @@\n top\n-old\n+mid\n bot\n",
        );
        let r2 = run_with_diff(
            "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,3 @@\n top\n-mid\n+final\n bot\n",
        );
        let net = compose_run_diffs(&[r1, r2], 0, 2, false, 1024 * 1024, "\n\n[truncated]");
        assert_eq!(net.matches("diff --git a/a.rs b/a.rs").count(), 1);
        assert!(net.contains("-old\n"));
        assert!(net.contains("+final\n"));
        assert!(!net.contains("mid"));
    }

    #[test]
    fn filters_whitespace_only_changes_when_ignore_whitespace_enabled() {
        let r1 = run_with_diff(
            "diff --git a/ws.rs b/ws.rs\n--- a/ws.rs\n+++ b/ws.rs\n@@ -1,3 +1,3 @@\n fn main() {\n-    let x = 1;\n+        let x = 1;\n }\n",
        );
        let with_ws = compose_run_diffs(
            std::slice::from_ref(&r1),
            0,
            1,
            false,
            1024 * 1024,
            "\n\n[truncated]",
        );
        assert!(!with_ws.is_empty());

        let ignored = compose_run_diffs(&[r1], 0, 1, true, 1024 * 1024, "\n\n[truncated]");
        assert_eq!(ignored, "");
    }
}
