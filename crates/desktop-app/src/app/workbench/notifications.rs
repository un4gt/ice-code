use std::time::Duration;

use ice::orchestration::{RunStatus, Thread};
use ice::provider::ProviderCatalogs;
use ice_ui::{ui_font_medium, ui_text, ui_text_size};
use iced::{
    Center, Element, Fill, Padding,
    alignment::{Horizontal, Vertical},
    keyboard::{Key, Modifiers},
    widget::{Space, container, row, stack, text},
};
use shadcn_iced::{
    button::{Size, Variant, icon_button},
    icon::lucide,
    primitive::{Layer, layer::Animation, toaster as toast_stack},
    sonner::{Kind, Toast, toaster},
};
use uuid::Uuid;

use super::{Message, composer::Notice, i18n, titlebar, transcript};

#[derive(Default)]
pub(super) struct Notifications {
    next_id: u64,
    toasts: Vec<Toast<Message>>,
    observed_thread: Option<String>,
    observed_run: Option<(Uuid, RunStatus)>,
    provider_toast: Option<u64>,
}

impl Notifications {
    pub(super) fn observe_provider(
        &mut self,
        thread: Option<&Thread>,
        catalogs: Option<&ProviderCatalogs>,
        pending: Option<&str>,
    ) {
        let thread = thread.filter(|t| !t.is_subagent() && !t.is_side_chat());
        let last = thread.and_then(|t| t.local_runs().last());
        let current = last.map(|run| (run.id, run.status));
        let thread_id = thread.map(|t| t.id.as_str());
        let same_thread = self.observed_thread.as_deref() == thread_id;
        if same_thread && self.observed_run == current {
            // A queued message or a changed selection can invalidate a visible retry.
            if let Some(id) = self.provider_toast
                && thread.and_then(Thread::retryable_unsent).is_none()
                && let Some(toast) = self.toasts.iter_mut().find(|toast| toast.id == id)
            {
                toast.action = None;
            }
            return;
        }
        if let Some(id) = self.provider_toast.take() {
            self.dismiss(id);
        }
        self.observed_thread = thread_id.map(str::to_owned);
        self.observed_run = current;
        let (Some(thread), Some(run)) = (thread, last) else {
            return;
        };
        // Loading a transcript must not replay historical errors.
        if (!same_thread && pending != Some(run.message_id.as_str()))
            || run.status != RunStatus::Failed
            || run.is_system_delivery()
            || run.scheduled_task.is_some()
        {
            return;
        }
        let Some(failure) = run.provider_failure else {
            return;
        };
        let (title, hint) = i18n::current().provider_failure(failure);
        let name = catalogs
            .and_then(|c| c.get(&run.model.instance_id))
            .map(|entry| entry.display_name.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(&run.model.instance_id);
        self.provider_toast = Some(self.next_id);
        self.show_error_message(&format!("{name} · {title}"), hint);
        if thread.retryable_unsent().is_some()
            && let Some(toast) = self.toasts.last_mut()
        {
            toast.action = Some((
                i18n::common().retry.into(),
                Message::Transcript(transcript::Message::RetryUnsent {
                    thread_id: thread.id.clone(),
                    run_id: run.id,
                }),
            ));
        }
    }

    pub(super) fn show_composer_notice(&mut self, notice: Notice) {
        match notice {
            Notice::Warning(message) => self.show_warning_message(&message),
            Notice::Error { title, detail } => self.show_error_message(title, detail),
        }
    }

    #[cfg(test)]
    pub(super) fn last_toast(&self) -> Option<&Toast<Message>> {
        self.toasts.last()
    }

    pub(super) fn show_error_message(&mut self, title: &str, detail: String) {
        self.show(Kind::Error, title, Some(detail), Duration::from_secs(12));
    }

    pub(super) fn show_warning_message(&mut self, title: &str) {
        self.show(Kind::Warning, title, None, Duration::from_secs(8));
    }

    pub(super) fn show_information_message(&mut self, title: &str) {
        self.show(Kind::Info, title, None, Duration::from_secs(5));
    }

    fn show(&mut self, kind: Kind, title: &str, detail: Option<String>, duration: Duration) {
        let mut toast = Toast::new(self.next_id, title)
            .kind(kind)
            .duration(duration);
        toast.description = detail;
        self.next_id = self.next_id.wrapping_add(1);
        self.toasts.push(toast);
        if self.toasts.len() > 8 {
            self.toasts.remove(0);
        }
    }

    pub(super) fn dismiss(&mut self, id: u64) {
        self.toasts.retain(|toast| toast.id != id);
        if self.provider_toast == Some(id) {
            self.provider_toast = None;
        }
    }

    pub(super) fn overlay<'a>(&'a self, base: Element<'a, Message>) -> Element<'a, Message> {
        // Keep the outer layer stable so showing a notice leaves the workbench
        // widget tree intact. Nest the toasters above open dialogs.
        let open = !self.toasts.is_empty();
        let notices = if open {
            self.notices()
        } else {
            Space::new().into()
        };
        Layer::new(base, notices, open)
            .modal(false)
            .backdrop(None)
            .animation(Animation::None)
            .into()
    }

    fn notices(&self) -> Element<'_, Message> {
        let mut info = Vec::new();
        let mut alerts = Vec::new();
        for toast in &self.toasts {
            if toast.kind == Kind::Info {
                info.push(information(toast));
            } else {
                alerts.push(toast.clone());
            }
        }
        let show_info = !info.is_empty();
        let info = toast_stack::Toaster::new(info, Message::DismissNotification)
            .edge(toast_stack::Edge::Top)
            .swipe_directions([toast_stack::Direction::Up])
            .hotkey(
                alerts
                    .is_empty()
                    .then(|| toast_stack::Hotkey::new(Key::Character("t".into()), Modifiers::ALT)),
            )
            .surface(ice_ui::floating_panel);
        let alerts =
            toaster(Space::new(), &alerts, Message::DismissNotification).close_button(true);
        Layer::new(alerts, info, show_info)
            .modal(false)
            .backdrop(None)
            .animation(Animation::None)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Top)
            .padding(Padding::new(12.0).top(titlebar::HEIGHT + 10.0))
            .into()
    }
}

fn information(toast: &Toast<Message>) -> toast_stack::Toast<'_, Message> {
    // Let the title size the surface, reserving equal space for both controls.
    let title = container(
        ui_text(toast.title.as_str())
            .font(ui_font_medium())
            .size(ui_text_size())
            .align_x(Center)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .padding([10, 38])
    .max_width(420);
    let controls = row![
        container(lucide::INFO.sized(15)).center_x(24),
        Space::new().width(Fill),
        icon_button(lucide::X)
            .variant(Variant::Ghost)
            .size(Size::IconXs)
            .on_press(toast_stack::Action::Dismiss)
    ]
    .padding([0, 7])
    .height(Fill)
    .align_y(Center);
    toast_stack::Toast::new(toast.id, stack![title, controls]).duration(Some(toast.duration))
}
