use iced::{
    Element, Event, Font, Pixels, Point, Rectangle, Renderer, Size, Vector,
    advanced::{
        Shell, clipboard,
        layout::{Layout, Limits},
        mouse, overlay,
        renderer::{self, Headless},
        widget::{
            Id, Operation, Tree,
            operation::{Focusable, Scrollable},
        },
    },
};

use super::*;

#[derive(Default)]
struct Labels {
    text: Vec<(String, Point)>,
    focusable: Vec<Point>,
    horizontal_scroll: Vec<HorizontalScroll>,
    vertical_scroll: Vec<(Rectangle, f32)>,
}

struct HorizontalScroll {
    bounds: Rectangle,
    offset: f32,
    max_offset: f32,
}

impl Operation for Labels {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
        self.text.push((text.to_owned(), bounds.center()));
    }

    fn focusable(&mut self, _: Option<&Id>, bounds: Rectangle, _: &mut dyn Focusable) {
        self.focusable.push(bounds.center());
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        if content.width > bounds.width {
            self.horizontal_scroll.push(HorizontalScroll {
                bounds,
                offset: translation.x,
                max_offset: content.width - bounds.width,
            });
        }
        if content.height > bounds.height {
            self.vertical_scroll.push((bounds, translation.y));
        }
    }
}

impl Labels {
    fn at(&self, text: &str) -> Option<Point> {
        self.text
            .iter()
            .find_map(|(label, point)| (label == text).then_some(*point))
    }
}

struct Interface {
    tree: Tree,
    renderer: Renderer,
    viewport: Size,
}

impl Interface {
    fn prepare<M>(
        &mut self,
        mut element: Element<'_, M>,
        input: Option<(Event, Point)>,
    ) -> (Labels, Vec<M>) {
        self.tree.diff(element.as_widget());
        let widget = element.as_widget_mut();
        let viewport = Rectangle::with_size(self.viewport);
        let node = widget.layout(
            &mut self.tree,
            &self.renderer,
            &Limits::new(Size::ZERO, self.viewport),
        );
        let layout = Layout::new(&node);
        let mut labels = Labels::default();
        widget.operate(&mut self.tree, layout, &self.renderer, &mut labels);
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        let cursor = input
            .as_ref()
            .map_or(mouse::Cursor::Unavailable, |(_, point)| {
                mouse::Cursor::Available(*point)
            });
        if let Some(layer) = widget.overlay(
            &mut self.tree,
            layout,
            &self.renderer,
            &viewport,
            Vector::ZERO,
        ) {
            let mut layer = overlay::Nested::new(layer);
            let layout = layer.layout(&self.renderer, self.viewport);
            let layout = Layout::new(&layout);
            layer.operate(layout, &self.renderer, &mut labels);
            layer.draw(
                &mut self.renderer,
                &iced::Theme::Light,
                &renderer::Style::default(),
                layout,
                cursor,
            );
            if let Some((event, _)) = &input {
                layer.update(
                    event,
                    layout,
                    cursor,
                    &self.renderer,
                    &mut clipboard::Null,
                    &mut shell,
                );
            }
        }
        if let Some((event, _)) = &input
            && shell.event_status() == iced::event::Status::Ignored
        {
            widget.update(
                &mut self.tree,
                event,
                layout,
                cursor,
                &self.renderer,
                &mut clipboard::Null,
                &mut shell,
                &viewport,
            );
        }
        (labels, messages)
    }
}

#[tokio::test]
async fn settings_editors_keep_their_confirm_buttons_visible()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::app::settings::{Message as SettingsMessage, Page, appearance, scheduled};

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.show(None);
    let backend = Backend::default();
    let mut workbench = Workbench::default();
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(850.0, 545.0),
    };
    for (page, open, title, confirm) in [
        (
            Page::Appearance,
            SettingsMessage::Theme(appearance::Message::New),
            "Theme editor",
            "Save changes",
        ),
        (
            Page::ScheduledTasks,
            SettingsMessage::Scheduled(scheduled::Message::New),
            "New task",
            "Create task",
        ),
    ] {
        let _ = settings.update(SettingsMessage::Page(page));
        let _ = settings.update(open);
        let (layout, _) = ui.prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        );
        let title = layout.at(title).ok_or("Missing editor title")?;
        let button = layout.at(confirm).ok_or("Missing editor button")?;
        assert!(title.y > 0.0 && title.y < button.y);
        assert!(button.y < ui.viewport.height);
        assert!(button.x > 0.0 && button.x < ui.viewport.width);
        let cancel = layout.at("Cancel").ok_or("Missing cancel button")?;
        let mut actions = Vec::new();
        for event in [
            mouse::Event::CursorMoved { position: cancel },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = ui.prepare(
                workbench.view(&backend, &settings, ui.viewport, false),
                Some((Event::Mouse(event), cancel)),
            );
            for message in messages {
                actions.push(format!("{message:?}"));
                let _ = workbench.update(message, &backend, &mut settings);
            }
        }
        let (layout, _) = ui.prepare(
            workbench.view(&backend, &settings, ui.viewport, false),
            None,
        );
        assert!(
            layout.at(confirm).is_none(),
            "{page:?} at {cancel:?}: {actions:?}"
        );
        assert!(settings.is_open());
    }
    Ok(())
}

#[tokio::test]
async fn each_completed_turn_has_one_footer_below_its_replies()
-> Result<(), Box<dyn std::error::Error>> {
    use t3coder_core::orchestration::RunStatus;

    let mut workspace = Workspace::default();
    workspace.add_project("project".into(), PathBuf::new(), "Project".into(), None)?;
    workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = workspace.thread_mut("thread")?;
    thread.begin("prompt".into(), "Prompt".into(), None)?;
    let run = thread.runs.last_mut().ok_or("missing run")?;
    let run_id = run.id;
    let progress = "Agent progress";
    let response = "Agent response";
    run.update_reply("progress".into(), progress, true);
    run.update_reply("response".into(), response, true);
    run.finish(RunStatus::Completed, None);

    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(480.0, 400.0),
    };
    let transcript = transcript::Transcript::default();
    let view = || {
        transcript.view(
            Some(thread),
            None,
            Appearance::Light.colors(),
            Default::default(),
            transcript::MessageColumn {
                left: 0.0,
                width: 480.0,
            },
            transcript::ForkButton::Ready,
        )
    };
    let (layout, _) = ui.prepare(view(), None);
    let progress_point = layout.at(progress).ok_or("missing progress")?;
    let response_point = layout.at(response).ok_or("missing response")?;
    let actions: Vec<_> = layout
        .focusable
        .iter()
        .copied()
        .filter(|point| point.y > progress_point.y)
        .collect();
    let [copy, fork] = actions.as_slice() else {
        return Err("expected one pair of actions for the turn".into());
    };
    assert!(copy.x < fork.x && fork.x < 120.0);
    assert!(copy.y > response_point.y);
    assert_eq!(copy.y, fork.y);
    assert!(layout.text.iter().any(|(time, point)| {
        time.len() == 5 && time.as_bytes()[2] == b':' && point.x > fork.x && point.y == fork.y
    }));

    let mut click = |point| {
        [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ]
        .into_iter()
        .flat_map(|event| ui.prepare(view(), Some((Event::Mouse(event), point))).1)
        .collect::<Vec<_>>()
    };
    assert!(
        matches!(click(*copy).as_slice(), [transcript::Message::CopyTurn(id)] if *id == run_id)
    );
    assert!(matches!(
        click(*fork).as_slice(),
        [transcript::Message::Fork { thread_id, run_id: selected }]
            if thread_id == "thread" && *selected == run_id
    ));
    Ok(())
}

#[tokio::test]
async fn previous_agents_excludes_the_main_agent_and_leaves_its_breadcrumb_alone()
-> Result<(), Box<dyn std::error::Error>> {
    use t3coder_core::orchestration::{Subagent, SubagentStatus};

    let directory = tempfile::tempdir()?;
    let settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Project".into(),
        None,
    )?;
    state.workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Main conversation".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = state.workspace.thread_mut("thread")?;
    thread.native_id = Some("native-root".into());
    thread.subagents = ["native-root", "reviewer", "tester"]
        .into_iter()
        .map(|id| Subagent {
            id: id.into(),
            title: Some(id.into()),
            path: None,
            parent: (id != "native-root").then(|| "native-root".into()),
            model: None,
            status: SubagentStatus::Completed,
        })
        .collect();

    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1440.0, 860.0),
    };
    let labels = ui
        .prepare(workbench.view(&state, &settings, ui.viewport, false), None)
        .0;
    assert!(labels.at("Previous agents").is_some());
    assert!(labels.at("2").is_some());
    assert!(labels.at("3").is_none());
    assert!(labels.at("Subagents").is_none());
    assert_eq!(
        workbench
            .details
            .known_agents(state.workspace.threads.get("thread"))
            .len(),
        2
    );
    Ok(())
}

#[tokio::test]
async fn markdown_tables_wrap_long_cells_and_scroll_in_narrow_lanes()
-> Result<(), Box<dyn std::error::Error>> {
    let mut workspace = Workspace::default();
    workspace.add_project("project".into(), PathBuf::new(), "Project".into(), None)?;
    workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = workspace.thread_mut("thread")?;
    thread.begin("prompt".into(), "Prompt".into(), None)?;
    let run = thread.runs.last_mut().ok_or("missing run")?;
    let identifier = "long_tool_identifier".repeat(10);
    let response = format!(
        "| Tool | Status | Output |\n| --- | --- | --- |\n| `{identifier}` | Ready | Result |",
    );
    run.update_reply("response".into(), &response, true);

    let mut transcript = transcript::Transcript::default();
    let _ = transcript.sync(Some(thread), None);
    let view = |width| {
        transcript.view(
            Some(thread),
            None,
            Appearance::Light.colors(),
            Default::default(),
            transcript::MessageColumn { left: 0.0, width },
            transcript::ForkButton::Hidden,
        )
    };
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(640.0, 480.0),
    };
    assert!(ui.prepare(view(640.0), None).0.horizontal_scroll.is_empty());

    ui.viewport.width = 260.0;
    let (layout, _) = ui.prepare(view(260.0), None);
    let [table] = layout.horizontal_scroll.as_slice() else {
        return Err("expected one horizontally scrollable table".into());
    };
    assert_eq!(table.offset, 0.0);
    assert!(table.bounds.x + table.bounds.width <= ui.viewport.width);
    let scroll = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels {
            x: -table.max_offset,
            y: 0.0,
        },
    });
    ui.prepare(view(260.0), Some((scroll, table.bounds.center())));
    let (layout, _) = ui.prepare(view(260.0), None);
    let [table] = layout.horizontal_scroll.as_slice() else {
        return Err("expected the table after scrolling".into());
    };
    // Iced rounds the painted scroll offset to a whole pixel.
    assert_eq!(table.offset, table.max_offset.round());
    Ok(())
}

#[tokio::test]
async fn transcript_scrollbar_reaches_the_right_edge_with_details_open()
-> Result<(), Box<dyn std::error::Error>> {
    use t3coder_core::orchestration::RunStatus;

    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    settings.preferences.show_details = true;
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Project".into(),
        None,
    )?;
    state.workspace.open_thread(
        "thread".into(),
        "project".into(),
        "Thread".into(),
        ModelSelection {
            instance_id: "codex".into(),
            model: "test".into(),
        },
    )?;
    let thread = state.workspace.thread_mut("thread")?;
    for index in 0..12 {
        thread.begin(format!("prompt-{index}"), format!("Prompt {index}"), None)?;
        let run = thread.runs.last_mut().ok_or("missing run")?;
        run.update_reply("response".into(), "Agent response", true);
        run.finish(RunStatus::Completed, None);
    }

    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1440.0, 860.0),
    };
    let frame = |ui: &mut Interface, settings: &Settings, input| {
        ui.prepare(workbench.view(&state, settings, ui.viewport, false), input)
    };
    let (labels, _) = frame(&mut ui, &settings, None);
    let details = labels
        .at("Local environment")
        .ok_or("missing details card")?;
    let [(timeline, initial_offset)] = labels.vertical_scroll.as_slice() else {
        return Err("expected one scrollable transcript".into());
    };
    let right = ui.viewport.width - titlebar::RESIZE_BORDER;
    assert_eq!(timeline.x + timeline.width, right);

    let thumb = Point::new(right - 5.0, timeline.y + 6.0);
    assert!(thumb.x > details.x);
    let drag_to = Point::new(thumb.x, thumb.y + 100.0);
    for (event, point) in [
        (mouse::Event::ButtonPressed(mouse::Button::Left), thumb),
        (mouse::Event::CursorMoved { position: drag_to }, drag_to),
        (mouse::Event::ButtonReleased(mouse::Button::Left), drag_to),
    ] {
        frame(&mut ui, &settings, Some((Event::Mouse(event), point)));
    }
    let (labels, _) = frame(&mut ui, &settings, None);
    let [(_, dragged_offset)] = labels.vertical_scroll.as_slice() else {
        return Err("missing transcript after dragging".into());
    };
    assert!(dragged_offset > initial_offset);

    let wheel = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
    });
    let (_, messages) = frame(&mut ui, &settings, Some((wheel, drag_to)));
    assert!(messages.iter().any(|message| matches!(
        message,
        Message::Transcript(transcript::Message::Scrolled { position, .. }) if position < dragged_offset
    )));

    let (labels, _) = frame(&mut ui, &settings, None);
    settings.preferences.show_details = false;
    let (without_details, _) = frame(&mut ui, &settings, None);
    assert_eq!(without_details.vertical_scroll, labels.vertical_scroll);
    assert!(without_details.at("Local environment").is_none());
    Ok(())
}

#[tokio::test]
async fn a_title_generation_error_appears_as_a_dismissible_bottom_right_notification()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let state = Backend::default();
    let mut workbench = Workbench::default();
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1100.0, 720.0),
    };
    let initial = ui
        .prepare(workbench.view(&state, &settings, ui.viewport, false), None)
        .0;
    let heading = initial
        .at("Open a workspace")
        .ok_or("missing workspace heading")?;
    let _ = workbench.update(
        Message::ThreadActions(thread_actions::Message::TitleFinished {
            thread_id: "thread".into(),
            result: Err("Fixture error".into()),
        }),
        &state,
        &mut settings,
    );
    let (labels, _) = ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);
    let toast = labels
        .at("Could not regenerate title")
        .ok_or("missing title error notification")?;
    assert!(toast.x > ui.viewport.width - 400.0 && toast.y > ui.viewport.height - 150.0);
    assert_eq!(labels.at("Open a workspace"), Some(heading));
    let close = labels
        .focusable
        .into_iter()
        .find(|point| point.x > ui.viewport.width - 85.0 && point.y > ui.viewport.height - 150.0)
        .ok_or("missing notification close button")?;
    // Focus bounds are measured before the toasts finish sliding into place.
    tokio::time::sleep(std::time::Duration::from_millis(450)).await;
    for event in [
        mouse::Event::CursorMoved { position: close },
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        let (_, messages) = ui.prepare(
            workbench.view(&state, &settings, ui.viewport, false),
            Some((Event::Mouse(event), close)),
        );
        for message in messages {
            let _ = workbench.update(message, &state, &mut settings);
        }
    }
    let redraw = Event::Window(iced::window::Event::RedrawRequested(
        iced::time::Instant::now() + std::time::Duration::from_millis(250),
    ));
    let (_, messages) = ui.prepare(
        workbench.view(&state, &settings, ui.viewport, false),
        Some((redraw, close)),
    );
    for message in messages {
        let _ = workbench.update(message, &state, &mut settings);
    }
    let (labels, _) = ui.prepare(workbench.view(&state, &settings, ui.viewport, false), None);
    assert!(labels.at("Could not regenerate title").is_none());
    Ok(())
}

#[tokio::test]
async fn draft_menu_and_settings_keep_their_layout_when_resized()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(directory.path());
    let mut state = Backend::default();
    state.workspace.add_project(
        "project".into(),
        directory.path().into(),
        "Work".into(),
        None,
    )?;
    let mut workbench = Workbench::default();
    let _ = workbench.sync(&state);
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
        .await
        .ok_or("tiny-skia renderer")?;
    let mut ui = Interface {
        tree: Tree::empty(),
        renderer,
        viewport: Size::new(1440.0, 860.0),
    };
    let frame = |ui: &mut Interface, workbench: &Workbench, settings: &Settings, input| {
        ui.prepare(workbench.view(&state, settings, ui.viewport, false), input)
    };
    let click = |ui: &mut Interface, workbench: &mut Workbench, settings: &mut Settings, point| {
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let (_, messages) = frame(ui, workbench, settings, Some((Event::Mouse(event), point)));
            for message in messages {
                let _ = workbench.update(message, &state, settings);
            }
        }
    };
    let (labels, _) = frame(&mut ui, &workbench, &settings, None);
    let draft = labels.at("Unsent draft").ok_or("draft invisible")?;
    let access = labels
        .at("Workspace access")
        .ok_or("workspace access invisible")?;
    click(&mut ui, &mut workbench, &mut settings, access);
    assert!(
        frame(&mut ui, &workbench, &settings, None)
            .0
            .at("Permissions")
            .is_some()
    );
    let _ = workbench.update(Message::Dismiss, &state, &mut settings);
    let right_click = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right));
    let (_, messages) = frame(&mut ui, &workbench, &settings, Some((right_click, draft)));
    assert!(!messages.is_empty(), "right click needs an open event");
    for message in messages {
        let _ = workbench.update(message, &state, &mut settings);
    }
    ui.viewport = Size::new(850.0, 545.0);
    let (labels, _) = frame(&mut ui, &workbench, &settings, None);
    assert!(labels.at("Discard draft").is_some());
    let project_settings = labels
        .at("Project settings")
        .ok_or("missing project settings")?;
    click(&mut ui, &mut workbench, &mut settings, project_settings);
    assert!(settings.is_open());
    let (labels, _) = frame(&mut ui, &workbench, &settings, None);
    assert!(labels.at("Project details").is_some());
    let appearance = labels
        .at("Appearance")
        .ok_or("missing settings navigation")?;
    click(&mut ui, &mut workbench, &mut settings, appearance);
    let (labels, _) = frame(&mut ui, &workbench, &settings, None);
    assert!(labels.at("Color mode").is_some());
    assert!(labels.at("Light").is_some());
    assert!(labels.at("Dark").is_some());
    assert!(labels.at("System").is_some());
    assert!(labels.at("Grove").is_some());
    let heading = labels.at("Settings").ok_or("missing settings heading")?;
    click(&mut ui, &mut workbench, &mut settings, heading);
    assert!(settings.is_open());
    click(
        &mut ui,
        &mut workbench,
        &mut settings,
        Point::new(12.0, 12.0),
    );
    assert!(!settings.is_open());
    Ok(())
}
