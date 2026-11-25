//! Stable identities for environments that host threads.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use uuid::Uuid;

const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub trait EnvironmentSource: Send + Sync {
    fn identity(&self) -> &EnvironmentIdentity;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentIdentity {
    pub id: Uuid,
    pub name: String,
}

impl EnvironmentIdentity {
    pub fn thread_reference(&self, thread_id: &str) -> String {
        let encode_set = match thread_id {
            "." | ".." => NON_ALPHANUMERIC,
            _ => PATH_SEGMENT,
        };
        let thread_id = utf8_percent_encode(thread_id, encode_set);
        format!("ice-thread://v1/{}/{thread_id}", self.id)
    }
}
