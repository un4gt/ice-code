use super::*;
use crate::provider::{ThreadRequest, Turn};
use futures_util::future::BoxFuture;

#[derive(Default)]
pub(super) struct TestProvider {
    pub(super) reject: bool,
    pub(super) received: Vec<String>,
    pub(super) events: std::collections::VecDeque<ProviderEvent>,
    pub(super) incoming: Option<mpsc::UnboundedReceiver<ProviderEvent>>,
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
        approved: bool,
    ) -> BoxFuture<'a, io::Result<()>> {
        self.received.push(format!("approved={approved}"));
        Box::pin(async { Ok(()) })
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
            if let Some(incoming) = &mut self.incoming {
                return incoming
                    .recv()
                    .await
                    .ok_or_else(|| io::Error::other("provider closed"));
            }
            self.events
                .pop_front()
                .ok_or_else(|| io::Error::other("unexpected provider read"))
        })
    }
}

impl Orchestration {
    pub(crate) async fn stream_test_fragments(&self, id: &str) -> io::Result<()> {
        let job = self.read(|ws| {
            let thread = ws
                .threads
                .try_get(id)?
                .ok_or_else(|| io::Error::other("missing test thread"))?;
            let run = thread
                .runs
                .last()
                .ok_or_else(|| io::Error::other("missing test run"))?;
            Ok::<_, io::Error>(Job::new(ws, thread, run))
        })??;
        let turn = Turn {
            thread_id: id.into(),
            turn_id: "native".into(),
        };
        let mut provider = TestProvider::default();
        for text in ["你", "好"] {
            provider.events.push_back(ProviderEvent::TextDelta {
                turn: turn.clone(),
                item_id: "text".into(),
                delta: text.into(),
            });
        }
        provider.events.push_back(ProviderEvent::ActivityDelta {
            turn: turn.clone(),
            item_id: "reason".into(),
            delta: "ing".into(),
        });
        provider.events.push_back(ProviderEvent::TurnFinished {
            turn: turn.clone(),
            status: TurnStatus::Completed,
        });
        let (_stop, mut stopped) = watch::channel(false);
        let (_sender, mut commands) = mpsc::unbounded_channel();
        self.observe_turn(&mut provider, turn, &job, &mut stopped, &mut commands)
            .await?;
        Ok(())
    }
}
