use ice_desktop_client::remote::Remote;
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    fmt,
    hash::{Hash, Hasher},
    io,
    path::Path,
    sync::Arc,
};

use ice_ui::Element;
use ice_workspace::visualization::{self, PREFIX};
use iced::{
    Fill, Task,
    widget::{column, markdown, text},
};
use uuid::Uuid;

use super::{Colors, Message, math, style};
use crate::{
    html_render::{self, dialog::Event},
    i18n,
};
use visualization::Reference;

mod cache;
mod chart;
use cache::{Cache, Load, Shared};
use chart::Chart;

static LOAD_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub(super) enum Block {
    Markdown(math::Document),
    Chart {
        reference: Reference,
        selected: usize,
    },
}

#[derive(Default)]
pub(super) struct Reply {
    fingerprint: (usize, u64),
    pub(super) streaming_source: Option<String>,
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
            document.append(source, delta);
        } else {
            let mut blocks = Vec::new();
            let mut start = 0;
            if source.contains(PREFIX) {
                for (span, reference) in visualization::documents(source) {
                    push_markdown(&mut blocks, &source[start..span.start]);
                    let selected = match self.blocks.get(blocks.len()) {
                        Some(Block::Chart {
                            reference: old,
                            selected,
                        }) if old.path == reference.path => *selected,
                        _ => 0,
                    };
                    blocks.push(Block::Chart {
                        reference,
                        selected,
                    });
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
            Block::Markdown(doc) => Some(&doc.content),
            _ => None,
        })
    }

    pub(super) fn published(&self) -> bool {
        self.paths().any(visualization::published_name)
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &str> {
        self.blocks.iter().filter_map(|b| match b {
            Block::Chart { reference, .. } => Some(reference.path.as_str()),
            _ => None,
        })
    }
}

fn push_markdown(blocks: &mut Vec<Block>, source: &str) {
    if !source.trim().is_empty() {
        blocks.push(Block::Markdown(math::Document::parse(source)));
    }
}

#[derive(Default)]
pub(super) struct Charts {
    pub(super) cache: Cache,
    selections: HashMap<Uuid, Vec<Selection>>,
    directory: Option<std::path::PathBuf>,
    published: Option<std::path::PathBuf>,
    thread: String,
    remote: Option<Remote>,
}

struct Selection {
    block: usize,
    path: String,
    metric: usize,
}

impl Charts {
    // Persist metric choices without pinning the entire parsed reply offscreen.
    pub(super) fn save_selection(&mut self, id: Uuid, reply: &Reply) {
        for (block, item) in reply.blocks.iter().enumerate() {
            if let Block::Chart {
                reference,
                selected,
            } = item
                && *selected != 0
            {
                self.selections.entry(id).or_default().push(Selection {
                    block,
                    path: reference.path.clone(),
                    metric: *selected,
                });
            }
        }
    }

    pub(super) fn restore_selection(&mut self, id: Uuid, reply: &mut Reply) {
        let Some(selections) = self.selections.remove(&id) else {
            return;
        };
        for selection in selections {
            if let Some(Block::Chart {
                reference,
                selected,
            }) = reply.blocks.get_mut(selection.block)
                && reference.path == selection.path
            {
                *selected = selection.metric;
            }
        }
    }

    pub(super) fn configure(
        &mut self,
        directory: Option<&Path>,
        published: Option<std::path::PathBuf>,
        remote: Option<&Remote>,
        thread: &str,
    ) {
        let same_remote = match (&self.remote, remote) {
            (None, None) => true,
            (Some(old), Some(next)) => old.same_workspace(next),
            _ => false,
        };
        if !same_remote
            || self.thread != thread
            || self.directory.as_deref() != directory
            || self.published != published
        {
            self.cache = Cache::default();
            self.selections.clear();
        }
        self.directory = directory.map(Path::to_owned);
        self.published = published;
        self.thread = thread.to_owned();
        self.remote = remote.cloned();
    }

    pub(super) fn load(&mut self, reply: Uuid, path: &str) -> Option<Task<Message>> {
        let request = Uuid::new_v4();
        let (shared, ticket) = self.cache.begin(reply, path, request)?;
        let published = visualization::published_name(path);
        let directory = if published {
            self.published.clone()
        } else {
            self.directory.clone()
        };
        let remote = self.remote.clone();
        let thread = self.thread.clone();
        let path = path.to_owned();
        let source = path.clone();
        Some(Task::perform(
            async move {
                let _slot = LOAD_SLOTS
                    .acquire()
                    .await
                    .map_err(|error| error.to_string())?;
                if ticket.strong_count() == 0 {
                    return Err("Visualization no longer mounted".into());
                }
                if let Some(remote) = remote {
                    let html = remote
                        .visualization(&thread, reply, &source)
                        .await
                        .map_err(|e| e.to_string())?;
                    if ticket.strong_count() == 0 {
                        return Err("Visualization no longer mounted".into());
                    }
                    ice_desktop_platform::blocking(move || Ok(shared.document(html, published)))
                        .await
                } else if let Some(root) = directory {
                    ice_desktop_platform::blocking(move || load(&root, Path::new(&source), &shared))
                        .await
                } else {
                    Err("Missing visualization directory".into())
                }
            },
            move |result| Message::ChartLoaded {
                reply,
                path: path.clone(),
                request,
                result,
            },
        ))
    }

    pub(super) fn view<'a>(
        &'a self,
        reference: &'a Reference,
        selected: usize,
        reply: Uuid,
        block: usize,
        size: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let tt = i18n::transcript();
        let path = &reference.path;
        let content: Element<'a, Message> = match self.cache.get(reply, path) {
            None | Some(Load::Loading(_)) => {
                return iced::widget::sensor(
                    iced::widget::responsive(move |size| {
                        let height = reference.frame_height(size.width as u32);
                        iced::widget::container(text(tt.loading_visualization).color(cs.muted))
                            .height(height as f32)
                            .width(Fill)
                            .into()
                    })
                    .height(iced::Length::Shrink),
                )
                .key((reply, path.clone()))
                .on_show(move |_| Message::LoadChart(reply, path.clone()))
                .into();
            }
            Some(Load::Finished(Ok(document))) => {
                let open = style::control(tt.open_interactive_preview, style::ButtonStyle::Quiet)
                    .text_size(size)
                    .on_press(Message::OpenVisualization(document.clone()));
                if let Some(card) = &document.card
                    && !card.failed()
                {
                    use iced::widget::{container, hover, row};
                    use shadcn_iced::icon::lucide;
                    let page = html_render::view(card, reference, cs, 1., false)
                        .map(|a| Message::Html(Event::Page(a)));
                    let controls = row![
                        iced::widget::button(lucide::MAXIMIZE_2.sized(15))
                            .style(iced::widget::button::secondary)
                            .on_press(Message::Html(Event::Open(card.clone(), reference.clone()))),
                        iced::widget::button(lucide::EXTERNAL_LINK.sized(15))
                            .style(iced::widget::button::secondary)
                            .on_press(Message::OpenVisualization(document.clone())),
                    ]
                    .spacing(4);
                    return hover(page, container(controls).align_right(Fill).padding(6));
                }
                let charts = &document.content.charts;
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
            Some(Load::Finished(Err(reason))) => column![
                text(reason).size(size),
                text(path).size(size).color(cs.muted)
            ]
            .spacing(4)
            .into(),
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

struct Content {
    source: Arc<str>,
    charts: Vec<Chart>,
}

pub struct Document {
    content: Arc<Content>,
    card: Option<Arc<html_render::Card>>,
    published: bool,
    preview: std::sync::OnceLock<tempfile::NamedTempFile>,
}

impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Document")
            .field("source_bytes", &self.content.source.len())
            .field("charts", &self.content.charts.len())
            .field("published", &self.published)
            .finish_non_exhaustive()
    }
}

impl Document {
    pub fn open(&self) -> io::Result<()> {
        use std::io::Write;
        if self.preview.get().is_none() {
            let mut file = tempfile::Builder::new()
                .prefix("ice-visualization-")
                .suffix(".html")
                .tempfile()?;
            file.write_all(
                visualization::browser_preview(&self.content.source, self.published).as_bytes(),
            )?;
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

fn load(root: &Path, path: &Path, shared: &Shared) -> io::Result<Arc<Document>> {
    let source = visualization::read(root, path)?;
    Ok(shared.document(
        source,
        path.to_str().is_some_and(visualization::published_name),
    ))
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
        let mut charts = Charts::default();
        let id = Uuid::new_v4();
        charts.save_selection(id, &reply);
        reply = Reply::default();
        reply.sync(&message, false);
        charts.restore_selection(id, &mut reply);
        assert!(matches!(&reply.blocks[1], Block::Chart { selected: 2, .. }));
        reply.sync("Replaced", false);
        assert_eq!(reply.paths().count(), 0);
        assert!(reply.streaming_source.is_none());
    }

    #[tokio::test]
    async fn loads_chart_in_message_and_switches_metrics() -> Result<(), Box<dyn std::error::Error>>
    {
        use ice_ui::test_interface::Interface;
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
        transcript
            .charts
            .configure(Some(root.path()), None, None, "thread");
        let task = transcript.charts.load(reply, path).ok_or("load")?;
        assert!(transcript.charts.load(reply, path).is_none());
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
            let Block::Chart { reference, .. } = &transcript.replies[&reply].blocks[0] else {
                unreachable!()
            };
            let view = transcript.charts.view(
                reference,
                selected,
                reply,
                0,
                14.,
                crate::style::Appearance::Light.colors(),
            );
            let labels = ui.prepare(view, None).0;
            assert!(labels.at(title).is_some() && labels.at(values).is_some());
        }
        // A published HTML document still exposes the parsed chart and
        // external browser action if the local Chromium startup fails.
        let published = format!("ice-render-{}.html", Uuid::new_v4());
        fs::copy(root.path().join(path), root.path().join(&published))?;
        let shared = Shared::default();
        let page = load(root.path(), Path::new(&published), &shared)?;
        page.card
            .as_ref()
            .ok_or("missing HTML card")?
            .fail(io::Error::from(io::ErrorKind::NotFound));
        let reference: Reference = serde_json::from_value(serde_json::json!({"path":published}))?;
        let request = Uuid::new_v4();
        transcript
            .charts
            .cache
            .begin(reply, &published, request)
            .ok_or("already loaded")?;
        assert!(
            transcript
                .charts
                .cache
                .finish(reply, &published, request, Ok(page))
        );
        let view = transcript.charts.view(
            &reference,
            0,
            reply,
            0,
            14.,
            crate::style::Appearance::Light.colors(),
        );
        let labels = ui.prepare(view, None).0;
        assert!(labels.at("Size").is_some());
        assert!(
            labels
                .at(i18n::transcript().open_interactive_preview)
                .is_some()
        );
        assert!(load(root.path(), Path::new("../report.html"), &shared).is_err());
        assert!(load(root.path(), Path::new("secrets.txt"), &shared).is_err());
        Ok(())
    }
}
