use super::Message;
use iced::futures::{Stream, StreamExt};
use std::path::Path;

pub(super) fn changes(path: &Path) -> impl Stream<Item = Message> + use<> {
    let mut initial = true;
    let root = path.to_owned();
    ice_code_server::local::checkout_changes(path).map(move |()| {
        if initial {
            initial = false;
            Message::CheckoutWatchReady
        } else {
            Message::CheckoutChanged(root.clone())
        }
    })
}
