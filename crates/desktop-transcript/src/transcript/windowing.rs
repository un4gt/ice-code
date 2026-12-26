//! Keep the list index independent of internal deliveries hidden from chat.
use std::sync::Arc;

use ice::orchestration::Run;
use ice_desktop_client::typography::Typography;
use iced_virtual_list::{Plan, Row, Window};
use uuid::Uuid;

use super::INITIAL_VISIBLE_TURNS;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum BlockId {
    Code(Uuid, usize),
    Table(Uuid, usize),
}

#[derive(Default)]
pub(super) struct Turns {
    pub indices: Vec<usize>,
    pub window: Window,
    pub jump: Option<usize>,
    rows: Arc<[Row]>,
    active: Option<usize>,
    last: Option<Uuid>,
    count: usize,
}

impl Turns {
    pub fn from_runs(runs: &[Run]) -> Self {
        let mut turns = Self::default();
        turns.sync(runs);
        turns
    }

    pub fn matches(&self, runs: &[Run]) -> bool {
        self.count == runs.len() && self.last == runs.last().map(|r| r.id)
    }

    pub fn sync(&mut self, runs: &[Run]) {
        self.count = runs.len();
        self.last = runs.last().map(|r| r.id);
        self.indices.clear();
        self.active = None;
        let mut rows = Vec::new();
        for (index, run) in runs.iter().enumerate() {
            if run.chat_message_id().is_none() {
                continue;
            }
            if run.status.is_active() {
                self.active = Some(rows.len());
            }
            self.indices.push(index);
            let bytes: usize = run.replies.iter().map(|r| r.text.len()).sum();
            let estimate = 160.0 + (bytes as f32 / 90.0).ceil() * 20.0;
            rows.push(Row {
                key: run.id.as_u128(),
                estimate,
            });
        }
        if self.rows.as_ref() != rows {
            self.rows = rows.into();
        }
    }

    pub fn mounted<'a>(&self, runs: &'a [Run]) -> Vec<&'a Run> {
        let range = if self.window.measured() {
            self.window.visible()
        } else {
            self.indices.len().saturating_sub(INITIAL_VISIBLE_TURNS)..self.indices.len()
        };
        let pinned = self
            .active
            .into_iter()
            .chain(self.jump.filter(|i| Some(*i) != self.active));
        range
            .clone()
            .chain(pinned.filter(|i| !range.contains(i)))
            .filter_map(|i| self.indices.get(i).and_then(|index| runs.get(*index)))
            .collect()
    }

    pub fn pin(&mut self, runs: &[Run], id: Uuid) {
        self.jump = self
            .indices
            .iter()
            .position(|&i| runs.get(i).is_some_and(|r| r.id == id));
    }

    pub fn plan(&self, width: f32, typography: Typography, synced: bool) -> Plan {
        let end = self.rows.len();
        let start = if synced {
            end.saturating_sub(INITIAL_VISIBLE_TURNS)
        } else {
            0
        };
        let revision =
            (u64::from(width.to_bits()) << 32) | u64::from(typography.chat_size().to_bits());
        let mut plan = self.window.plan(
            self.rows.clone(),
            typography.chat_size() * 2.4,
            revision,
            start..end,
        );
        for i in self.active.into_iter().chain(self.jump) {
            plan.pin(i);
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::BlockId;
    use crate::transcript::{
        Conversation, ForkButton, Message, MessageColumn, Transcript, navigation,
    };
    use ice::orchestration::{ModelSelection, RunStatus, Workspace};
    use ice_ui::{style::Appearance, test_interface::Interface};
    use iced::{Event, Point, Size, advanced::mouse, time::Instant, window};

    #[tokio::test]
    async fn nested_code_and_table_windows_only_build_the_visible_part()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::transcript::{prose, table};
        use iced::widget::{markdown, scrollable};
        let workspace = Workspace::default();
        let wraps = Default::default();
        let mut transcript = Transcript::default();
        let mut ui = Interface::new(Size::new(720., 400.)).await?;
        let mut data = String::from("| ID | Value |\n|---|---|\n");
        for n in 0..500 {
            data.push_str(&format!("| {n} | item {n} |\n"));
        }
        let code = format!("```text\n{}```", "let n = 5;\n".repeat(1000));
        for source in [&data, &code] {
            let content = markdown::Content::parse(source);
            let view = prose::view(
                content.items(),
                uuid::Uuid::nil(),
                prose::Context {
                    colors: Appearance::Light.colors(),
                    typography: Default::default(),
                    wrap_overrides: &wraps,
                    images: &transcript.images,
                    selection: &Default::default(),
                    workspace: &workspace,
                    environment_id: None,
                    prompt_skills: None,
                    formulas: &[],
                    streaming_source: None,
                    tables: table::Controls::new(source, None),
                },
            );
            let (_, events) = ui.prepare(
                scrollable(view).height(iced::Fill).into(),
                Some((
                    Event::Window(window::Event::RedrawRequested(Instant::now())),
                    Point::ORIGIN,
                )),
            );
            let mut seen = false;
            for event in events {
                if let Message::BlockWindow(id, window) = &event {
                    assert!(!window.visible().is_empty());
                    assert!(
                        window.visible().len()
                            < match id {
                                BlockId::Table(..) => 80,
                                BlockId::Code(..) => 10,
                            }
                    );
                    seen = true;
                }
                let _ = transcript.update(event, None, None);
            }
            assert!(seen, "large block did not report a viewport");
        }
        Ok(())
    }

    #[tokio::test]
    async fn scrolling_recycles_turns_and_jumps_can_locate_an_unmounted_reply()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut workspace = Workspace::default();
        workspace.add_project("p".into(), Default::default(), "Project".into(), None)?;
        workspace.open_thread(
            "t".into(),
            "p".into(),
            "History".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
        let thread = workspace.thread_mut("t")?;
        for index in 0..35 {
            thread.begin(format!("m-{index}"), format!("Question {index}"), None)?;
            let run = thread.runs.last_mut().ok_or("missing run")?;
            let text = if index == 0 {
                "A long reply.\n\n".repeat(150)
            } else {
                format!("Answer {index}")
            };
            run.update_reply(format!("r-{index}"), &text, true);
            run.finish(RunStatus::Completed, None);
        }
        let thread = &workspace.threads["t"];
        let mut transcript = Transcript::default();
        let _ = transcript.sync(Some(thread), None, None);
        assert!(
            !transcript
                .replies
                .contains_key(&thread.runs[0].replies[0].id)
        );
        assert!(transcript.replies.len() < thread.runs.len());
        let mut ui = Interface::new(Size::new(720., 400.)).await?;
        let frame = |ui: &mut Interface, transcript: &mut Transcript, event| {
            let content = transcript.view(
                Conversation {
                    workspace: &workspace,
                    thread: Some(thread),
                    providers: None,
                    pending: None,
                    cached_skills: Vec::new(),
                    side_chat_embedded: false,
                },
                None,
                Appearance::Light.colors(),
                Default::default(),
                MessageColumn {
                    left: 0.,
                    width: ui.viewport.width - 24.,
                },
                ForkButton::Ready,
            );
            let (labels, messages) = ui.prepare(content, Some((event, Point::new(300., 100.))));
            for message in messages {
                let _ = transcript.update(message, Some(thread), None);
            }
            labels
        };
        let redraw = || Event::Window(window::Event::RedrawRequested(Instant::now()));
        let wheel = |y| {
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y },
            })
        };
        let first = navigation::message_id("t", "m-0");
        let last = navigation::message_id("t", "m-34");
        frame(&mut ui, &mut transcript, redraw());
        let top = frame(&mut ui, &mut transcript, redraw());
        assert!(top.containers.contains_key(&first));
        assert!(!top.containers.contains_key(&last));
        frame(&mut ui, &mut transcript, wheel(-1800.));
        frame(&mut ui, &mut transcript, redraw());
        let middle = frame(&mut ui, &mut transcript, redraw());
        assert!(
            middle.containers.contains_key(&first),
            "the viewport is inside a tall turn"
        );
        frame(&mut ui, &mut transcript, wheel(-100_000.));
        frame(&mut ui, &mut transcript, redraw());
        let bottom = frame(&mut ui, &mut transcript, redraw());
        assert!(!bottom.containers.contains_key(&first));
        assert!(bottom.containers.contains_key(&last));
        assert!(
            !transcript
                .replies
                .contains_key(&thread.runs[0].replies[0].id)
        );
        let reply = thread.runs[0].replies[0].id.to_string();
        let _ = transcript.update(Message::Jump(reply.clone()), Some(thread), None);
        assert!(
            transcript
                .replies
                .contains_key(&thread.runs[0].replies[0].id)
        );
        let jumping = frame(&mut ui, &mut transcript, redraw());
        assert!(
            jumping
                .containers
                .contains_key(&navigation::message_id("t", &reply))
        );
        Ok(())
    }
}
