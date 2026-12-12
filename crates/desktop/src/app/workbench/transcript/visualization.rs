use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    fmt,
    hash::{Hash, Hasher},
    io,
    path::Path,
    sync::Arc,
};

use ice_code_server::local::visualization::{self, PREFIX};
use iced::{
    Element, Fill, Task,
    widget::{column, markdown, text},
};
use uuid::Uuid;

use super::{Colors, Message, style};
use crate::app::i18n;

mod chart;
use chart::Chart;

pub(super) enum Block {
    Markdown(markdown::Content),
    Chart { path: String, selected: usize },
}

#[derive(Default)]
pub(super) struct Reply {
    fingerprint: (usize, u64),
    streaming_source: Option<String>,
    pub(super) blocks: Vec<Block>,
}

fn text_fingerprint(source: &str) -> (usize, u64) {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    (source.len(), hasher.finish())
}

impl Reply {
    pub(super) fn sync(&mut self, source: &str, streaming: bool) {
        let fingerprint = text_fingerprint(source);
        if fingerprint == self.fingerprint
            && self
                .streaming_source
                .as_deref()
                .is_none_or(|cached| cached == source)
        {
            if !streaming {
                self.streaming_source = None;
            }
            return;
        }
        if streaming
            && !source.contains(PREFIX)
            && let [Block::Markdown(document)] = self.blocks.as_mut_slice()
            && let Some(previous) = self.streaming_source.as_deref()
            && let Some(delta) = source.strip_prefix(previous)
        {
            document.push_str(delta);
        } else {
            let mut blocks = Vec::new();
            let mut start = 0;
            if source.contains(PREFIX) {
                for (span, path) in visualization::references(source) {
                    push_markdown(&mut blocks, &source[start..span.start]);
                    let selected = match self.blocks.get(blocks.len()) {
                        Some(Block::Chart {
                            path: old,
                            selected,
                        }) if old == &path => *selected,
                        _ => 0,
                    };
                    blocks.push(Block::Chart { path, selected });
                    start = span.end;
                }
            }
            push_markdown(&mut blocks, &source[start..]);
            self.blocks = blocks;
        }
        self.fingerprint = fingerprint;
        if streaming {
            match &mut self.streaming_source {
                Some(cached) => {
                    cached.clear();
                    cached.push_str(source);
                }
                None => self.streaming_source = Some(source.to_owned()),
            }
        } else {
            self.streaming_source = None;
        }
    }

    pub(super) fn documents(&self) -> impl Iterator<Item = &markdown::Content> {
        self.blocks.iter().filter_map(|b| match b {
            Block::Markdown(doc) => Some(doc),
            _ => None,
        })
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &str> {
        self.blocks.iter().filter_map(|b| match b {
            Block::Chart { path, .. } => Some(path.as_str()),
            _ => None,
        })
    }
}

fn push_markdown(blocks: &mut Vec<Block>, source: &str) {
    if !source.trim().is_empty() {
        blocks.push(Block::Markdown(markdown::Content::parse(source)));
    }
}

#[derive(Default)]
pub(super) struct Charts(HashMap<String, Load>);
enum Load {
    Loading(Uuid),
    Finished(Result<Arc<Document>, String>),
}

impl Charts {
    pub(super) fn load(&mut self, directory: &Path, path: &str) -> Option<Task<Message>> {
        if self.0.contains_key(path) {
            return None;
        }
        let request = Uuid::new_v4();
        self.0.insert(path.to_owned(), Load::Loading(request));
        let directory = directory.to_owned();
        let path = path.to_owned();
        let source = path.clone();
        Some(Task::perform(
            crate::app::backend::blocking(move || load(&directory, Path::new(&source))),
            move |result| Message::ChartLoaded {
                path: path.clone(),
                request,
                result,
            },
        ))
    }

    pub(super) fn finish(
        &mut self,
        path: String,
        request: Uuid,
        result: Result<Arc<Document>, String>,
    ) -> bool {
        if !matches!(self.0.get(&path), Some(Load::Loading(id)) if *id == request) {
            return false;
        }
        self.0.insert(path, Load::Finished(result));
        true
    }

    pub(super) fn view<'a>(
        &'a self,
        path: &'a str,
        selected: usize,
        reply: Uuid,
        block: usize,
        size: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let tt = i18n::transcript();
        let content: Element<'a, Message> = match self.0.get(path) {
            Some(Load::Finished(Ok(document))) => {
                let open = style::control(tt.open_interactive_preview, style::ButtonStyle::Quiet)
                    .text_size(size)
                    .on_press(Message::OpenVisualization(document.clone()));
                let charts = &document.charts;
                if charts.is_empty() {
                    return style::surface(
                        column![text(path).size(size), open].spacing(size * 0.5),
                        cs.surface,
                        7.,
                    )
                    .width(Fill)
                    .padding(size)
                    .into();
                };
                let index = selected.min(charts.len() - 1);
                let options: Vec<_> = charts
                    .iter()
                    .enumerate()
                    .map(|(i, c)| Choice(i, c.label.as_str()))
                    .collect();
                let choice = options[index].clone();
                let selector = (charts.len() > 1).then(|| {
                    ice_ui::select::select(Some(choice), move |c: Choice| {
                        Message::SelectChart(reply, block, c.0)
                    })
                    .options(options)
                    .wide()
                    .text_size(size)
                });
                column![selector, charts[index].view(size, cs), open]
                    .spacing(size)
                    .into()
            }
            state => {
                let reason = match state {
                    Some(Load::Loading(_)) => tt.loading_visualization,
                    Some(Load::Finished(Err(error))) => error,
                    _ => tt.visualization_requires_local,
                };
                column![
                    text(reason).size(size),
                    text(path).size(size).color(cs.muted)
                ]
                .spacing(4)
                .into()
            }
        };
        style::surface(content, cs.surface, 7.0)
            .width(Fill)
            .padding(size)
            .into()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Choice<'a>(usize, &'a str);
impl fmt::Display for Choice<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.1)
    }
}

#[derive(Debug)]
pub(in crate::app) struct Document {
    source: String,
    charts: Vec<Chart>,
    preview: std::sync::OnceLock<tempfile::NamedTempFile>,
}

impl Document {
    pub(in crate::app) fn open(&self) -> io::Result<()> {
        use std::io::Write;
        if self.preview.get().is_none() {
            let mut file = tempfile::Builder::new()
                .prefix("ice-visualization-")
                .suffix(".html")
                .tempfile()?;
            file.write_all(visualization::browser_preview(&self.source).as_bytes())?;
            file.flush()?;
            let _ = self.preview.set(file);
        }
        let preview = self
            .preview
            .get()
            .ok_or_else(|| io::Error::other("Missing visualization preview"))?;
        open::that_detached(preview.path())
    }
}

fn load(root: &Path, path: &Path) -> io::Result<Arc<Document>> {
    let source = visualization::read(root, path)?;
    Ok(Arc::new(Document {
        charts: chart::parse(&source).unwrap_or_default(),
        source,
        preview: Default::default(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use visualization::END;

    #[test]
    fn streamed_chart_markers_keep_prose_examples_and_metric_selection() {
        let marker = format!("{PREFIX}{}{END}", r#"{"path":"chart.html"}"#);
        let mut reply = Reply::default();
        let mut message = format!("Before\n\n~~~\n{marker}\n~~~\n\n");
        message.push_str(&marker[..marker.len() - END.len_utf8()]);
        reply.sync(&message, true);
        assert_eq!(reply.paths().count(), 0);
        message.push(END);
        reply.sync(&message, true);
        assert_eq!(reply.paths().collect::<Vec<_>>(), ["chart.html"]);
        if let Block::Chart { selected, .. } = &mut reply.blocks[1] {
            *selected = 2;
        }
        message.push_str(&format!("\n\nBetween\n\n{marker}\n\nAfter"));
        reply.sync(&message, true);
        assert!(matches!(
            reply.blocks.as_slice(),
            [
                Block::Markdown(_),
                Block::Chart { selected: 2, .. },
                Block::Markdown(_),
                Block::Chart { selected: 0, .. },
                Block::Markdown(_)
            ]
        ));
        reply.sync(&message, false);
        assert!(reply.streaming_source.is_none());
        reply.sync("Replaced", false);
        assert_eq!(reply.paths().count(), 0);
        assert!(reply.streaming_source.is_none());
    }

    #[tokio::test]
    async fn loads_chart_in_message_and_switches_metrics() -> Result<(), Box<dyn std::error::Error>>
    {
        use crate::app::workbench::interaction_tests::Interface;
        use iced::futures::StreamExt;
        let root = tempfile::tempdir()?;
        let mut source = String::from("<option value='b'>Time metric</option>");
        for (key, title, fields) in [
            ("a", "Size", serde_json::json!(["a", "b"])),
            ("b", "Time", serde_json::json!("b")),
        ] {
            let kind = if fields.is_array() {
                "horizontalStackedBar"
            } else {
                "horizontalBar"
            };
            let data = serde_json::json!({"title":title,"spec":{"type":kind,"y":"label","x":fields},"columns":["b","label","a"],"rows":[[5,"Desktop",10]]});
            source.push_str(&format!(
                "<script data-key='{key}' data-viz-chart type='application/json'>{data}</script>"
            ));
        }
        fs::write(root.path().join("report.html"), source)?;
        let mut transcript = super::super::Transcript::default();
        let path = "report.html";
        let reply = Uuid::new_v4();
        transcript.replies.entry(reply).or_default().sync(
            &format!("{PREFIX}{}{END}", serde_json::json!({"path":path})),
            false,
        );
        let task = transcript.charts.load(root.path(), path).ok_or("load")?;
        assert!(transcript.charts.load(root.path(), path).is_none());
        let mut stream = iced_runtime::task::into_stream(task).ok_or("task")?;
        let Some(iced_runtime::Action::Output(message)) = stream.next().await else {
            return Err("no chart response".into());
        };
        let _ = transcript.update(message, None, None);
        let mut ui = Interface::new(iced::Size::new(640., 540.)).await?;
        for (index, title, values) in [(0, "Size", "a 10.00  ·  b 5.00"), (1, "Time", "b 5.00")] {
            let _ = transcript.update(Message::SelectChart(reply, 0, index), None, None);
            let Block::Chart { selected, .. } = transcript.replies[&reply].blocks[0] else {
                return Err("missing chart block".into());
            };
            let view = transcript.charts.view(
                path,
                selected,
                reply,
                0,
                14.,
                crate::app::style::Appearance::Light.colors(),
            );
            let labels = ui.prepare(view, None).0;
            assert!(labels.at(title).is_some() && labels.at(values).is_some());
        }
        assert!(load(root.path(), Path::new("../report.html")).is_err());
        assert!(load(root.path(), Path::new("secrets.txt")).is_err());
        Ok(())
    }
}
