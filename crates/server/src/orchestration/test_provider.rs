use super::*;
use crate::provider::{ThreadRequest, Turn};
use futures_util::future::BoxFuture;

#[derive(Default)]
pub(super) struct TestProvider {
    pub(super) reject: bool,
    pub(super) received: Vec<String>,
    pub(super) events: std::collections::VecDeque<ProviderEvent>,
}

impl Provider for TestProvider {
    fn context_usage(&self, _: &str) -> Option<&ice::orchestration::ContextUsage> {
        None
    }

    fn steer_turn<'a>(
        &'a mut self,
        _: &'a Turn,
        _: &'a str,
        text: &'a str,
        _: &'a [FileInput],
    ) -> BoxFuture<'a, io::Result<()>> {
        self.received.push(text.into());
        Box::pin(async {
            if self.reject {
                Err(io::Error::other("turn ended"))
            } else {
                Ok(())
            }
        })
    }
    fn open_thread<'a>(&'a mut self, _: ThreadRequest<'a>) -> BoxFuture<'a, io::Result<String>> {
        unreachable!()
    }
    fn start_turn<'a>(&'a mut self, _: TurnRequest<'a>) -> BoxFuture<'a, io::Result<Turn>> {
        unreachable!()
    }
    fn interrupt_turn<'a>(&'a mut self, _: &'a Turn) -> BoxFuture<'a, io::Result<()>> {
        unreachable!()
    }
    fn respond_to_approval<'a>(
        &'a mut self,
        _: &'a RequestId,
        _: bool,
    ) -> BoxFuture<'a, io::Result<()>> {
        unreachable!()
    }
    fn answer_questions<'a>(
        &'a mut self,
        _: &'a RequestId,
        _: serde_json::Value,
    ) -> BoxFuture<'a, io::Result<()>> {
        unreachable!()
    }
    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>> {
        Box::pin(async {
            self.events
                .pop_front()
                .ok_or_else(|| io::Error::other("unexpected provider read"))
        })
    }
}
