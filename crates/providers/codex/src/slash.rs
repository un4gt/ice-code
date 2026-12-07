use super::*;
use std::time::Duration;
use uuid::Uuid;

pub(super) enum GoalAction {
    Complete(String),
    Activate(Value),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn controls_use_native_methods_and_match_the_compaction_turn() -> io::Result<()> {
        // This process implements only control requests. A real feedback upload or model turn
        // is impossible, and an unexpected request fails the test.
        let script = r#"
import json, sys
goal = None
for line in sys.stdin:
    frame = json.loads(line)
    if 'id' not in frame: continue
    method = frame['method']
    p = frame['params']
    if method == 'initialize': result = {'userAgent':'fixture/1.0'}
    elif method == 'skills/list':
        assert len(p['cwds']) == 1
        result = {'data':[{'skills':[{'name':'review','enabled':True,'path':'skills/review','interface':{'displayName':'Code Review'}}]}]}
    elif method == 'thread/goal/get': result = {'goal':goal}
    elif method == 'thread/goal/set':
        goal = dict(goal or {}, **p)
        result = {'goal':goal}
    elif method == 'thread/goal/clear':
        goal = None
        result = {'cleared':True}
    elif method == 'thread/compact/start':
        print(json.dumps({'method':'turn/started','params':{'threadId':p['threadId'],'turn':{'id':'compaction'}}}),flush=True)
        result = {}
    elif method == 'feedback/upload':
        assert p == {'threadId':'thread','classification':'bug','includeLogs':True,'reason':'fixture'}
        result = {'threadId':'fixture-feedback'}
    else: raise ValueError(method)
    print(json.dumps({'id':frame['id'],'result':result}),flush=True)
"#;
        let mut command =
            tokio::process::Command::new(if cfg!(windows) { "python" } else { "python3" });
        command.args(["-I", "-u", "-c", script]);
        let mut client = Codex::connect_command(command).await?;
        let inventory = client.inventory(&std::env::current_dir()?).await?;
        assert_eq!(
            inventory
                .slash_commands
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["compact", "goal", "feedback"]
        );
        assert_eq!(
            inventory.skills[0].display_name.as_deref(),
            Some("Code Review")
        );
        assert!(matches!(
            client.goal("thread", "objective").await?,
            GoalAction::Activate(_)
        ));
        assert!(matches!(
            client.goal("thread", "pause").await?,
            GoalAction::Complete(_)
        ));
        assert!(client.goal("thread", &"字".repeat(4001)).await.is_err());
        assert!(
            matches!(client.goal("thread","edit").await?, GoalAction::Complete(value) if value.contains("objective"))
        );
        assert!(matches!(
            client.goal("thread", "resume").await?,
            GoalAction::Activate(_)
        ));
        client.goal("thread", "clear").await?;
        assert!(
            matches!(client.goal("thread","").await?, GoalAction::Complete(value) if value == "No goal is set.")
        );
        assert_eq!(client.compact("thread").await?.turn_id, "compaction");
        assert_eq!(
            client.feedback("thread", Some("fixture")).await?,
            "fixture-feedback"
        );
        client.shutdown().await
    }
}

pub(super) fn usage_limits(reply: &Value) -> Option<ice::provider::UsageLimits> {
    use ice::provider::{UsageLimits, UsageWindow};
    let mut windows = Vec::new();
    let mut snapshots = reply["rateLimitsByLimitId"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .collect::<Vec<_>>();
    if snapshots.is_empty() {
        snapshots.push(&reply["rateLimits"]);
    }
    for snapshot in snapshots {
        for field in ["primary", "secondary"] {
            let value = &snapshot[field];
            let Some(used_percent) = value["usedPercent"].as_f64() else {
                continue;
            };
            let duration = value["windowDurationMins"].as_u64();
            let kind = match duration {
                Some(10080) => "weekly",
                Some(1..=1440) => "session",
                Some(40320..=44640) => "monthly",
                _ => "other",
            };
            let name = snapshot["limitName"]
                .as_str()
                .or(snapshot["limitId"].as_str())
                .unwrap_or("Codex");
            let period = match duration {
                Some(m) if m % 1440 == 0 => format!("{}d", m / 1440),
                Some(m) if m % 60 == 0 => format!("{}h", m / 60),
                Some(m) => format!("{m}m"),
                None => field.into(),
            };
            windows.push(UsageWindow {
                id: format!("{name}-{field}"),
                kind: kind.into(),
                label: format!("{name} · {period}"),
                group: Some(name.into()),
                group_description: None,
                description: None,
                used_percent: used_percent.clamp(0.0, 100.0),
                resets_at: value["resetsAt"]
                    .as_i64()
                    .and_then(|t| time::OffsetDateTime::from_unix_timestamp(t).ok())
                    .and_then(|t| {
                        t.format(&time::format_description::well_known::Rfc3339)
                            .ok()
                    }),
                window_duration_mins: duration,
            });
        }
    }
    (!windows.is_empty()).then(|| UsageLimits {
        checked_at: ice::orchestration::timestamp(),
        windows,
        description: None,
    })
}

impl Codex {
    pub async fn feedback(&mut self, thread: &str, reason: Option<&str>) -> io::Result<String> {
        let mut params = json!({"threadId":thread,"classification":"bug","includeLogs":true});
        if let Some(reason) = reason {
            params["reason"] = json!(reason);
        }
        let reply: Value = self.connection.request("feedback/upload", params).await?;
        reply["threadId"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("Codex did not return a feedback ID"))
    }

    pub(super) fn command_result(&mut self, thread: &str, message: String) -> Turn {
        let turn = Turn {
            thread_id: thread.into(),
            turn_id: Uuid::new_v4().to_string(),
        };
        self.pending.push_back(ProviderEvent::TextCompleted {
            turn: turn.clone(),
            item_id: Uuid::new_v4().to_string(),
            text: message,
        });
        self.pending.push_back(ProviderEvent::TurnFinished {
            turn: turn.clone(),
            status: TurnStatus::Completed,
        });
        turn
    }

    pub(super) async fn goal(&mut self, thread: &str, argument: &str) -> io::Result<GoalAction> {
        if argument.chars().count() > 4_000 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Goal objectives support at most 4,000 characters",
            ));
        }
        let params = json!({"threadId":thread});
        let current: Value = self
            .connection
            .request("thread/goal/get", params.clone())
            .await?;
        let current = &current["goal"];
        let action = argument.to_ascii_lowercase();
        if matches!(action.as_str(), "" | "edit") {
            let description = current["objective"]
                .as_str()
                .map(|s| {
                    format!(
                        "{} ({})",
                        s,
                        current["status"].as_str().unwrap_or("unknown")
                    )
                })
                .unwrap_or_else(|| "No goal is set.".into());
            return Ok(GoalAction::Complete(description));
        }
        if !current.is_null() && !matches!(action.as_str(), "pause" | "resume") {
            let _: Value = self.connection.request("thread/goal/clear", params).await?;
        }
        if action == "clear" {
            return Ok(GoalAction::Complete("No goal is set.".into()));
        }
        if current.is_null() && matches!(action.as_str(), "pause" | "resume") {
            return Ok(GoalAction::Complete("No goal is set.".into()));
        }
        if action == "resume" {
            return Ok(GoalAction::Activate(json!([])));
        }
        let mut paused = json!({"threadId":thread,"status":"paused"});
        if action != "pause" {
            paused["objective"] = json!(argument);
        }
        let _: Value = self.connection.request("thread/goal/set", paused).await?;
        if action == "pause" {
            return Ok(GoalAction::Complete("Goal paused.".into()));
        }
        Ok(GoalAction::Activate(
            json!([{"type":"text","text":format!("This thread's goal is already set. Do not call create_goal. Start working on it now: {argument}")}]),
        ))
    }

    pub(super) async fn compact(&mut self, thread: &str) -> io::Result<Turn> {
        let _: Value = self
            .connection
            .request("thread/compact/start", json!({"threadId":thread}))
            .await?;
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                match self.connection.next_event().await? {
                    Event::Notification(n)
                        if n.method == "turn/started" && n.params["threadId"] == thread =>
                    {
                        let id = n.params["turn"]["id"]
                            .as_str()
                            .ok_or_else(|| io::Error::other("Compaction omitted turn ID"))?;
                        let turn = Turn {
                            thread_id: thread.into(),
                            turn_id: id.into(),
                        };
                        self.active_turn = Some((turn.clone(), false));
                        return Ok(turn);
                    }
                    Event::Request(r) => {
                        return Err(io::Error::other(format!(
                            "Unexpected request during compaction: {}",
                            r.method
                        )));
                    }
                    _ => {}
                }
            }
        })
        .await
        .map_err(io::Error::other)?
    }
}
