//! Self-contained Markdown references survive the existing prompt, steer and queue
//! storage paths. The RPC boundary separates snapshots back into T3 context records.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, LinkType, Parser, Tag};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::HashMap, io, ops::Range};
use url::Url;
use uuid::Uuid;

const CONTEXT: &str = "t3-context://v1/";
const CITATION: &str = "t3-citation://v1/";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Citation {
    pub environment: String,
    pub thread: String,
    pub message: String,
    pub text: String,
    pub start: usize,
    pub prefix: String,
    pub suffix: String,
    pub comment: String,
}

impl Citation {
    pub fn url(&self) -> String {
        let Ok(mut url) = Url::parse(CITATION) else {
            return String::new();
        };
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty()
                .extend([&self.environment, &self.thread, &self.message]);
        }
        url.query_pairs_mut()
            .append_pair("text", &self.text)
            .append_pair("start", &self.start.to_string())
            .append_pair(
                "end",
                &self
                    .start
                    .saturating_add(self.text.encode_utf16().count())
                    .to_string(),
            )
            .append_pair("prefix", &self.prefix)
            .append_pair("suffix", &self.suffix);
        if !self.comment.is_empty() {
            url.query_pairs_mut().append_pair("comment", &self.comment);
        }
        url.as_str().replace('(', "%28").replace(')', "%29")
    }

    pub fn parse(uri: &str) -> Option<Self> {
        let (raw_path, _) = uri.strip_prefix(CITATION)?.split_once('?')?;
        let url = Url::parse(uri).ok()?;
        if url.fragment().is_some() {
            return None;
        }
        let mut path = raw_path.split('/');
        let mut segment = || {
            percent_decode_str(path.next()?)
                .decode_utf8()
                .ok()
                .filter(|s| !s.is_empty())
                .map(Cow::into_owned)
        };
        let (environment, thread, message) = (segment()?, segment()?, segment()?);
        if path.next().is_some() {
            return None;
        }
        let mut pairs = HashMap::new();
        for (key, value) in url.query_pairs() {
            if !matches!(
                key.as_ref(),
                "text" | "start" | "end" | "prefix" | "suffix" | "comment"
            ) || pairs.insert(key, value).is_some()
            {
                return None;
            }
        }
        if !pairs.contains_key("prefix") || !pairs.contains_key("suffix") {
            return None;
        }
        let field = |key: &str| pairs.get(key).map(ToString::to_string).unwrap_or_default();
        let text = field("text");
        let start = field("start").parse::<usize>().ok()?;
        let end = field("end").parse::<usize>().ok()?;
        if text.trim().is_empty() || end <= start {
            return None;
        }
        Some(Self {
            environment,
            thread,
            message,
            text,
            start,
            prefix: field("prefix"),
            suffix: field("suffix"),
            comment: field("comment"),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reference {
    Reply(Citation),
    Snapshot(Value),
}

impl Reference {
    // T3's Web schemas count UTF-16 units. Refuse oversize input before dispatch
    // so clients never silently lose the end of a selected block.
    pub fn fits_wire(&self) -> bool {
        let fits = |text: &str, limit| text.encode_utf16().count() <= limit;
        match self {
            Self::Reply(c) => fits(&c.text, 8000) && fits(&c.comment, 8000),
            Self::Snapshot(v) if v["kind"] == "terminal" => fits(self.excerpt(), 64000),
            Self::Snapshot(_) => {
                fits(self.excerpt(), 32000) && fits(self.comment().unwrap_or_default(), 16000)
            }
        }
    }
    pub fn terminal(id: &str, name: &str, first: usize, last: usize, text: String) -> Self {
        let name = bounded(name.trim(), 255);
        Self::Snapshot(json!({
            "version": 1,
            "kind": "terminal",
            "contextId": format!("terminal_{}", Uuid::new_v4()),
            "label": bounded(&format!("{name} · L{first}–{last}"), 200),
            "terminalId": id,
            "terminalLabel": name,
            "lineStart": first,
            "lineEnd": last,
            "text": text,
        }))
    }

    pub fn review(
        path: &str,
        section: &str,
        title: &str,
        lines: Range<usize>,
        range_label: &str,
        diff: String,
    ) -> Self {
        let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
        let syntax = if section.starts_with("file:") {
            file.rsplit_once('.').map_or("text", |(_, ext)| ext)
        } else {
            "diff"
        };
        Self::Snapshot(json!({
            "version": 1,
            "kind": "review-comment",
            "contextId": format!("review-comment_{}", Uuid::new_v4()),
            "label": bounded(&format!("{file} {range_label}"), 200),
            "sectionId": section,
            "sectionTitle": title,
            "filePath": path,
            "startIndex": lines.start,
            "endIndex": lines.end.saturating_sub(1),
            "rangeLabel": range_label,
            "text": "",
            "diff": diff,
            "fenceLanguage": bounded(syntax, 64),
        }))
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Reply(_) => "Assistant quote",
            Self::Snapshot(v) => v["label"].as_str().unwrap_or_default(),
        }
    }

    pub fn excerpt(&self) -> &str {
        match self {
            Self::Reply(c) => &c.text,
            Self::Snapshot(v) => v["diff"]
                .as_str()
                .or_else(|| v["text"].as_str())
                .unwrap_or_default(),
        }
    }

    pub fn comment(&self) -> Option<&str> {
        match self {
            Self::Reply(c) => Some(&c.comment),
            Self::Snapshot(v) if v["kind"] == "review-comment" => {
                Some(v["text"].as_str().unwrap_or_default())
            }
            _ => None,
        }
    }

    pub fn set_comment(&mut self, comment: String) {
        match self {
            Self::Reply(c) => c.comment = comment,
            Self::Snapshot(v) if v["kind"] == "review-comment" => v["text"] = comment.into(),
            _ => {}
        }
    }

    pub fn markdown(&self) -> String {
        let url = match self {
            Self::Reply(c) => c.url(),
            Self::Snapshot(v) => format!(
                "{}?snapshot={}",
                record_uri(v).unwrap_or_default(),
                URL_SAFE_NO_PAD.encode(v.to_string())
            ),
        };
        let label = self.label().replace(['[', ']', '\n', '\r', '\\'], " ");
        format!("[{label}]({url})")
    }

    pub fn parse(uri: &str) -> Option<Self> {
        if uri.starts_with(CITATION) {
            return Citation::parse(uri).map(Self::Reply);
        }
        uri.strip_prefix(CONTEXT)?;
        let (key, data) = uri.split_once("?snapshot=")?;
        let record: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(data).ok()?).ok()?;
        (record_uri(&record)? == key).then_some(Self::Snapshot(record))
    }

    fn readable(&self) -> String {
        let source = match self {
            Self::Reply(c) => format!(
                "Assistant quote (thread {}, message {})",
                c.thread, c.message
            ),
            Self::Snapshot(v) if v["kind"] == "review-comment" => format!(
                "{} · {} · {}",
                v["filePath"].as_str().unwrap_or_default(),
                v["sectionTitle"].as_str().unwrap_or_default(),
                v["rangeLabel"].as_str().unwrap_or_default()
            ),
            Self::Snapshot(v) => format!(
                "Terminal {} ({})",
                self.label(),
                v["terminalId"].as_str().unwrap_or_default()
            ),
        };
        let mut result = format!("{source}\n> {}", self.excerpt().replace('\n', "\n> "));
        if let Some(comment) = self.comment().filter(|s| !s.is_empty()) {
            result.push_str("\nComment: ");
            result.push_str(comment);
        }
        result
    }
}

pub fn bounded(value: &str, limit: usize) -> &str {
    let mut n = 0;
    for (index, c) in value.char_indices() {
        n += c.len_utf16();
        if n > limit {
            return &value[..index];
        }
    }
    value
}

fn record_uri(record: &Value) -> Option<String> {
    let kind = record["kind"].as_str()?;
    let id = record["contextId"].as_str()?;
    if !matches!(kind, "terminal" | "review-comment")
        || id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || record["text"].as_str().is_none()
        || (kind == "review-comment" && record["diff"].as_str().is_none())
    {
        return None;
    }
    Some(format!("{CONTEXT}{kind}/{id}"))
}

/// Inline conversation links with their original Markdown byte ranges.
/// Ignore examples inside code spans and fenced blocks.
pub fn thread_mentions(text: &str) -> impl Iterator<Item = (Range<usize>, String)> + '_ {
    Parser::new(text)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            let Event::Start(Tag::Link {
                link_type: LinkType::Inline,
                dest_url,
                ..
            }) = event
            else {
                return None;
            };
            let (_, id) = crate::environment::parse_thread_reference(&dest_url)?;
            Some((range, id))
        })
}

// Only real inline links count. A Markdown example, code span or pasted log is literal.
fn rewrite<'a>(
    text: &'a str,
    mut replace: impl FnMut(&str, &str) -> Option<String>,
) -> Cow<'a, str> {
    if !text.contains(CONTEXT) && !text.contains(CITATION) {
        return Cow::Borrowed(text);
    }
    let mut out = String::new();
    let mut last = 0;
    for (event, range) in Parser::new(text).into_offset_iter() {
        if let Event::Start(Tag::Link {
            link_type: LinkType::Inline,
            dest_url,
            ..
        }) = event
            && range.start >= last
            && let Some(value) = replace(&dest_url, &text[range.clone()])
        {
            out.push_str(&text[last..range.start]);
            out.push_str(&value);
            last = range.end;
        }
    }
    if last == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[last..]);
    Cow::Owned(out)
}

pub fn readable(text: &str) -> Cow<'_, str> {
    rewrite(text, |uri, _| Some(Reference::parse(uri)?.readable()))
}

pub fn compose(text: &str, references: &[Reference]) -> String {
    if references.is_empty() {
        return text.to_owned();
    }
    let links = references
        .iter()
        .map(Reference::markdown)
        .collect::<Vec<_>>()
        .join("\n\n");
    if text.is_empty() {
        return links;
    }
    // Attachments stay outside an unfinished Markdown fence in the user's draft.
    if text.contains("```") || text.contains("~~~") {
        return format!("{links}\n\n{text}");
    }
    format!("{text}\n\n{links}")
}

pub fn extract(text: &str) -> (String, Vec<Reference>) {
    let mut refs = Vec::new();
    let body = rewrite(text, |uri, _| {
        refs.push(Reference::parse(uri)?);
        Some(String::new())
    });
    let body = if refs.is_empty() {
        body.into_owned()
    } else {
        body.trim().to_owned()
    };
    (body, refs)
}

pub fn from_wire(text: String, context: Option<&Value>) -> io::Result<String> {
    let Some(context) = context.filter(|v| !v.is_null()) else {
        return Ok(text);
    };
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid or unreferenced prompt context. Reattach the selected lines.",
        )
    };
    let records = context["records"].as_array().ok_or_else(invalid)?;
    if records.is_empty() {
        return Ok(text);
    }
    let mut by_uri = HashMap::new();
    for v in records {
        // Images/files have their own attachment claims. Preserve the existing
        // handling of unrelated records instead of rejecting mixed messages.
        if !matches!(v["kind"].as_str(), Some("terminal" | "review-comment")) {
            continue;
        }
        if by_uri
            .insert(record_uri(v).ok_or_else(invalid)?, v)
            .is_some()
        {
            return Err(invalid());
        }
    }
    if by_uri.is_empty() {
        return Ok(text);
    }
    let result = rewrite(&text, |uri, link| {
        let record = by_uri.remove(uri)?;
        Some(link.replace(
            uri,
            &format!(
                "{uri}?snapshot={}",
                URL_SAFE_NO_PAD.encode(record.to_string())
            ),
        ))
    });
    if !by_uri.is_empty() {
        return Err(invalid());
    }
    Ok(result.into_owned())
}

pub fn to_wire(text: &str) -> (Cow<'_, str>, Option<Value>) {
    let mut records = Vec::new();
    if !text.contains("?snapshot=") {
        return (Cow::Borrowed(text), None);
    }
    let body = rewrite(text, |uri, link| {
        let Reference::Snapshot(record) = Reference::parse(uri)? else {
            return None;
        };
        let url = record_uri(&record)?;
        records.push(record);
        Some(link.replace(uri, &url))
    });
    let context = (!records.is_empty()).then(|| json!({"version":1,"records":records}));
    (body, context)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_round_trip_without_expanding_examples() -> io::Result<()> {
        let refs = vec![
            Reference::Reply(Citation {
                environment: "env".into(),
                thread: "a/雪".into(),
                message: "m1".into(),
                start: 2,
                text: "🦀 (a + b)".into(),
                prefix: "before".into(),
                suffix: "after".into(),
                comment: "why?".into(),
            }),
            Reference::review(
                "src/a.rs",
                "unstaged",
                "Changes",
                2..4,
                "+5 to +6",
                "+一\n+二".into(),
            ),
            Reference::terminal("t", "Shell", 1, 2, "hello\nworld".into()),
        ];
        let body = format!("test `{}`", refs[0].markdown());
        let prompt = compose(&body, &refs);
        let (wire, context) = to_wire(&prompt);
        assert!(!wire.contains("?snapshot="));
        let mut context = context.ok_or_else(|| io::Error::other("missing records"))?;
        context["records"]
            .as_array_mut()
            .ok_or_else(|| io::Error::other("expected an array of records"))?
            .push(json!({"kind":"image","attachmentId":"photo"}));
        let stored = from_wire(wire.into_owned(), Some(&context))?;
        assert_eq!(stored, prompt);
        let expanded = readable(&stored);
        assert!(expanded.starts_with(&body));
        assert!(expanded.contains("🦀 (a + b)\nComment: why?"));
        assert!(expanded.contains("+一\n> +二"));
        assert!(expanded.contains("hello\n> world"));
        assert_eq!(extract(&stored), (body, refs));
        Ok(())
    }
}
