use std::time::Duration;

use iced::Element;
use shadcn_iced::sonner::{Kind, Position, Toast, toaster};

use super::{Message, composer::Notice};

#[derive(Default)]
pub(super) struct Notifications {
    next_id: u64,
    toasts: Vec<Toast<Message>>,
}

impl Notifications {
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
    }

    pub(super) fn overlay<'a>(&self, base: Element<'a, Message>) -> Element<'a, Message> {
        toaster(base, &self.toasts, Message::DismissNotification)
            .position(Position::BottomRight)
            .close_button(true)
            .into()
    }
}
