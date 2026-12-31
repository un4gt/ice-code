use std::time::Duration;

use ice::orchestration::{RunStatus, Thread};
use ice::provider::ProviderCatalogs;
use iced::{Element, widget::Space};
use shadcn_iced::{
    primitive::{Layer, layer::Animation},
    sonner::{Kind, Position, Toast, toaster},
};
use uuid::Uuid;

use super::{Message, composer::Notice, i18n, transcript};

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

    pub(super) fn overlay<'a>(&self, base: Element<'a, Message>) -> Element<'a, Message> {
        // Sonner's non-modal layer sorts below modal siblings. Nest it so iced
        // paints it last and routes clicks to it before the dialog backdrop.
        let notices = toaster(Space::new(), &self.toasts, Message::DismissNotification)
            .position(Position::BottomRight)
            .close_button(true);
        Layer::new(base, notices, !self.toasts.is_empty())
            .modal(false)
            .backdrop(None)
            .animation(Animation::None)
            .into()
    }
}
