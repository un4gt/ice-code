use std::{
    collections::{HashSet, VecDeque},
    time::Duration,
};

use iced::{Task, widget::image::Handle};
use merman::{
    MermaidEngine, OperationControl, Renderer, SourcePresentationConfig, SvgEnvironment,
    SvgRequest,
    svg::{RenderResourcePolicy, SvgPipeline},
};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::{Message, media, prose::CodeKey};

pub(super) const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_CACHE_BYTES: usize = 12 * 1024 * 1024;
const MAX_ENTRIES: usize = 32;
static RENDER_SLOT: Semaphore = Semaphore::const_new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub(super) code: u64,
    pub(super) dark: bool,
}

#[derive(Default)]
pub(super) struct Diagrams {
    entries: VecDeque<(Key, State)>,
    source_visible: HashSet<CodeKey>,
}

pub(super) enum State {
    Pending(Uuid, OperationControl),
    Ready(Handle),
    Failed,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Self::Pending(_, control) = self {
            control.cancel();
        }
    }
}

impl Diagrams {
    pub(super) fn toggle(&mut self, key: CodeKey) {
        if !self.source_visible.remove(&key) {
            self.source_visible.insert(key);
        }
    }

    pub(super) fn shows_source(&self, key: &CodeKey) -> bool {
        self.source_visible.contains(key)
    }

    pub(super) fn get(&self, key: Key) -> Option<&State> {
        self.entries
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, state)| state)
    }

    pub(super) fn bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|(_, state)| match state {
                State::Ready(handle) => media::rgba_bytes(handle),
                _ => 0,
            })
            .sum()
    }

    pub(super) fn load(&mut self, key: Key, source: String) -> Task<Message> {
        if self.get(key).is_some() {
            return Task::none();
        }
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.pop_front();
        }
        let request = Uuid::new_v4();
        let control = OperationControl::new();
        self.entries
            .push_back((key, State::Pending(request, control.clone())));
        Task::perform(
            async move {
                let permit = RENDER_SLOT.acquire().await.ok()?;
                if control.is_cancelled() {
                    return None;
                }
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    render(&source, key.dark, control)
                })
                .await
                .ok()
                .flatten()
            },
            move |image| Message::DiagramLoaded { request, image },
        )
    }

    pub(super) fn finish(&mut self, request: Uuid, image: Option<Handle>) -> bool {
        let Some((_, state)) = self
            .entries
            .iter_mut()
            .find(|(_, state)| matches!(state, State::Pending(id, _) if *id == request))
        else {
            return false;
        };
        *state = image.map_or(State::Failed, State::Ready);
        while self.bytes() > MAX_CACHE_BYTES {
            self.entries.pop_front();
        }
        true
    }
}

fn render(source: &str, dark: bool, control: OperationControl) -> Option<Handle> {
    let config = SourcePresentationConfig::from_value(serde_json::json!({
        "theme": if dark { "dark" } else { "default" },
        "securityLevel": "strict"
    }));
    let renderer =
        Renderer::new().with_presentation_engine(MermaidEngine::new().with_site_config(config));
    let mut policy = RenderResourcePolicy::interactive();
    policy.apply_override("max_model_items", 4096).ok()?;
    policy
        .apply_override("max_source_bytes", MAX_SOURCE_BYTES)
        .ok()?;
    policy
        .apply_override("max_svg_bytes", 4 * 1024 * 1024)
        .ok()?;
    let request = SvgRequest {
        environment: SvgEnvironment::deterministic().with_resource_policy(policy),
        // Use native SVG text instead of HTML foreignObject labels.
        pipeline: Some(SvgPipeline::resvg_safe()),
        ..SvgRequest::default()
    };
    let svg = renderer
        .render_svg_with(
            source,
            request,
            control.clone().with_deadline(Duration::from_secs(2)),
        )
        .ok()?;
    if control.is_cancelled() {
        return None;
    }
    ice_desktop_client::images::decode_diagram_svg(svg.svg(), dark).ok()
}

#[cfg(test)]
mod tests {
    use super::super::{Transcript, prose};
    use super::*;
    use crate::style::Appearance;
    use ice_ui::test_interface::Interface;
    use iced::{Event, Point, Size, futures::StreamExt, widget::markdown, window};

    #[tokio::test]
    async fn visible_fence_loads_once_after_closing_and_renders_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut transcript = Transcript::default();
        let mut ui = Interface::new(Size::new(640., 480.)).await?;
        let workspace = Default::default();
        let mut redraw = |transcript: &Transcript, source: &str| {
            let document = markdown::Content::parse(source);
            let view = prose::view(
                document.items(),
                Uuid::nil(),
                prose::Context {
                    colors: Appearance::Light.colors(),
                    typography: Default::default(),
                    wrap_overrides: &transcript.wrap_overrides,
                    images: &transcript.images,
                    selection: &Default::default(),
                    workspace: &workspace,
                    environment_id: None,
                    prompt_skills: None,
                    formulas: &[],
                    streaming_source: Some(source),
                    tables: Default::default(),
                },
            );
            let event = Event::Window(window::Event::RedrawRequested(iced::time::Instant::now()));
            ui.prepare(view, Some((event, Point::ORIGIN)))
        };
        let open = "~~~Mermaid\nflowchart LR\nA[Hello]\n";
        let closed = format!("{open}~~~\n");
        assert!(redraw(&transcript, open).1.is_empty());
        let (_, messages) = redraw(&transcript, &closed);
        let [Message::LoadDiagram(key, _)] = messages.as_slice() else {
            return Err("expected one diagram request".into());
        };
        let task = transcript.update(messages[0].clone(), None, None);
        let duplicate = transcript.update(messages[0].clone(), None, None);
        assert!(iced_runtime::task::into_stream(duplicate).is_none());
        let mut stream = iced_runtime::task::into_stream(task).ok_or("missing render task")?;
        let Some(iced_runtime::Action::Output(message)) = stream.next().await else {
            return Err("missing diagram response".into());
        };
        let _ = transcript.update(message, None, None);
        let Some(State::Ready(Handle::Rgba {
            width,
            height,
            pixels,
            ..
        })) = transcript.images.diagrams.get(*key)
        else {
            return Err("expected a rendered image".into());
        };
        // Only the text should paint dark pixels inside the single node's center.
        let mut center = pixels
            .chunks_exact(*width as usize * 4)
            .skip(*height as usize / 3)
            .take(*height as usize / 3);
        assert!(center.any(|row| row.as_chunks::<4>().0.iter().any(|pixel| pixel[0] < 80)));
        assert!(redraw(&transcript, &closed).1.is_empty());
        Ok(())
    }

    #[test]
    fn reset_cancels_work_and_ignores_late_results() -> Result<(), &'static str> {
        let mut diagrams = Diagrams::default();
        let key = Key {
            code: 1,
            dark: true,
        };
        let _task = diagrams.load(key, "flowchart LR\nA-->B".into());
        let Some(State::Pending(request, control)) = diagrams.get(key) else {
            return Err("missing pending diagram");
        };
        let request = *request;
        let control = control.clone();
        diagrams = Diagrams::default();
        assert!(control.is_cancelled());
        let _new_task = diagrams.load(key, "flowchart LR\nA-->B".into());
        assert!(!diagrams.finish(request, None));
        assert!(matches!(diagrams.get(key), Some(State::Pending(..))));
        Ok(())
    }
}
