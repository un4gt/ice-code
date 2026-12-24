use ice::orchestration::{ActivityKind, ActivityStatus, ContextUsage};

use crate::{ProviderEvent, Turn};

/// One connected adapter owns one native session at a time. Only its current
/// turn may publish samples, even if the transport also carries child events.
#[derive(Default)]
pub struct ContextState {
    thread_id: String,
    model: Option<String>,
    active: Option<Turn>,
    usage: Option<ContextUsage>,
}

impl ContextState {
    pub fn open(&mut self, thread_id: &str, model: Option<&str>) {
        *self = Self {
            thread_id: thread_id.to_owned(),
            model: model.map(str::to_owned),
            ..Self::default()
        };
    }

    pub fn get(&self, thread_id: &str) -> Option<&ContextUsage> {
        self.usage.as_ref().filter(|_| self.thread_id == thread_id)
    }

    pub fn select_model(&mut self, model: &str) {
        if self.model.as_deref() != Some(model) {
            self.model = Some(model.to_owned());
            self.usage = None;
        }
    }

    pub fn start(&mut self, turn: &Turn, model: Option<&str>) {
        if self.thread_id != turn.thread_id {
            self.open(&turn.thread_id, model);
        } else if let Some(model) = model {
            self.select_model(model);
        }
        self.active = Some(turn.clone());
    }

    pub fn update(&mut self, thread_id: &str, mut usage: ContextUsage) -> bool {
        if self.thread_id != thread_id {
            return false;
        }
        usage.retain_window(self.usage.as_ref());
        if self.usage.as_ref() == Some(&usage) {
            return false;
        }
        self.usage = Some(usage);
        true
    }

    /// Apply in delivery order so a queued completion cannot invalidate a
    /// preceding sample before the consumer sees it.
    pub fn observe(&mut self, mut event: ProviderEvent) -> ProviderEvent {
        if let Some(owner) = &self.active {
            match &mut event {
                ProviderEvent::ContextUsage { turn, usage } if turn == owner => {
                    usage.retain_window(self.usage.as_ref());
                    self.usage = Some(usage.clone());
                }
                ProviderEvent::Activity { turn, item }
                    if turn == owner
                        && item.kind == ActivityKind::Compaction
                        && item.status == ActivityStatus::Completed =>
                {
                    self.usage = None;
                }
                ProviderEvent::ModelChanged {
                    turn,
                    model: Some(model),
                    ..
                } if turn == owner => {
                    self.select_model(model);
                }
                ProviderEvent::TurnFinished { turn, .. } if turn == owner => {
                    self.active = None;
                }
                _ => {}
            }
        }
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TurnStatus;

    #[test]
    fn only_the_current_turn_can_update_its_native_window() {
        let turn = Turn {
            thread_id: "main".into(),
            turn_id: "current".into(),
        };
        let mut state = ContextState::default();
        state.open("main", Some("model"));
        let usage = ContextUsage {
            used_tokens: 10,
            max_tokens: Some(200),
            ..Default::default()
        };
        assert!(state.update("main", usage.clone()));
        assert!(!state.update("other", usage.clone()));
        state.start(&turn, Some("model"));
        let sample = |turn| ProviderEvent::ContextUsage {
            turn,
            usage: ContextUsage {
                used_tokens: 0,
                ..Default::default()
            },
        };
        state.observe(sample(Turn {
            thread_id: "child".into(),
            ..turn.clone()
        }));
        state.observe(sample(Turn {
            turn_id: "old".into(),
            ..turn.clone()
        }));
        assert_eq!(state.get("main"), Some(&usage));
        state.observe(sample(turn.clone()));
        let zero = state.get("main").expect("zero is a valid sample");
        assert_eq!((zero.used_tokens, zero.max_tokens), (0, Some(200)));
        state.observe(ProviderEvent::TurnFinished {
            turn: turn.clone(),
            status: TurnStatus::Completed,
        });
        state.observe(ProviderEvent::ContextUsage {
            turn: turn.clone(),
            usage,
        });
        assert_eq!(state.get("main").map(|u| u.used_tokens), Some(0));
        state.start(&turn, Some("other-model"));
        assert!(state.get("main").is_none());
    }
}
