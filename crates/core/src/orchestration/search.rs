use super::{RunItem, Thread};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MessageMatch {
    pub message: String,
    pub snippet: String,
}

/// Search prompts, follow-up messages and replies in transcript order.
pub fn message_matches<'a>(
    thread: &'a Thread,
    folded_query: &'a str,
) -> impl DoubleEndedIterator<Item = MessageMatch> + 'a {
    thread
        .runs
        .iter()
        .filter(move |_| !folded_query.is_empty())
        .flat_map(move |run| {
            let mut messages = vec![(run.message_id.clone(), "You", run.prompt.as_str())];
            if run.items.is_empty() {
                messages.extend(
                    run.replies
                        .iter()
                        .map(|r| (r.id.to_string(), "Assistant", r.text.as_str())),
                );
            } else {
                messages.extend(run.items.iter().filter_map(|item| {
                    match item {
                        RunItem::Reply(id) => run
                            .replies
                            .iter()
                            .find(|r| r.id == *id)
                            .map(|r| (id.to_string(), "Assistant", r.text.as_str())),
                        RunItem::Steer(id) => run
                            .steering
                            .iter()
                            .find(|s| s.id == *id)
                            .map(|s| (id.clone(), "You", s.text.as_str())),
                        RunItem::Activity(_) | RunItem::Subagent(_) => None,
                    }
                }));
            }
            messages.into_iter().flat_map(move |(message, role, body)| {
                let mut hits = Vec::new();
                let folded = body.to_lowercase();
                let mut source = body.char_indices().peekable();
                let mut folded_offset = 0;
                for (start, _) in folded.match_indices(folded_query) {
                    while let Some(&(_, ch)) = source.peek() {
                        let width = ch.to_lowercase().map(char::len_utf8).sum::<usize>();
                        if folded_offset + width > start {
                            break;
                        }
                        folded_offset += width;
                        source.next();
                    }
                    let Some(&(byte, _)) = source.peek() else {
                        break;
                    };
                    let context = body[..byte]
                        .char_indices()
                        .rev()
                        .nth(11)
                        .map_or(0, |(i, _)| i);
                    let sample: String = body[context..]
                        .chars()
                        .take(64.max(folded_query.chars().count() + 12))
                        .collect();
                    hits.push(MessageMatch {
                        message: message.clone(),
                        snippet: format!(
                            "{role}: {}{}",
                            if context > 0 { "…" } else { "" },
                            sample.split_whitespace().collect::<Vec<_>>().join(" ")
                        ),
                    });
                }
                hits
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::{ModelSelection, Workspace};

    #[test]
    fn finds_each_chinese_occurrence_in_prompts_and_replies()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut workspace = Workspace::default();
        workspace.add_project("p".into(), Default::default(), "Project".into(), None)?;
        workspace.open_thread(
            "t".into(),
            "p".into(),
            "Title".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
        let thread = workspace.thread_mut("t")?;
        thread.begin(
            "prompt".into(),
            "在本目录看一下呢，在本目录看一下呢".into(),
            None,
        )?;
        let run = thread.runs.last_mut().ok_or("missing run")?;
        run.update_reply("reply".into(), "回复：在本目录看一下呢", true);
        let hits: Vec<_> = message_matches(thread, "在本目录看一下呢").collect();
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].message, "prompt");
        assert!(hits[0].snippet.starts_with("You:"));
        assert!(hits[2].snippet.starts_with("Assistant:"));
        assert_ne!(hits[0].message, hits[2].message);
        assert!(message_matches(thread, "missing").next().is_none());
        Ok(())
    }
}
