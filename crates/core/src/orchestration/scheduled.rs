use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{ModelSelection, TurnOptions};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Schedule {
    Interval {
        every_ms: i64,
    },
    FixedTime {
        time_of_day: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        weekdays: Option<Vec<u8>>,
    },
    Once {
        run_at: String,
    },
    Webhook {
        signature: Option<serde_json::Value>,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledRunStatus {
    Never,
    Running,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ScheduledTask {
    pub id: Uuid,
    pub title: String,
    pub prompt: String,
    pub project_id: String,
    pub thread_id: Option<String>,
    pub fresh_session: bool,
    pub enabled: bool,
    pub schedule: Schedule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_signing_key: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_save_request: Option<Uuid>,
    pub next_run_at: Option<String>,
    pub model: ModelSelection,
    pub options: TurnOptions,
    pub last_run_id: Option<Uuid>,
    pub last_thread: Option<String>,
    pub last_run_status: ScheduledRunStatus,
    pub last_run_error: Option<String>,
    pub run_count: u64,
}

#[derive(Clone, Debug)]
pub struct ScheduledTaskSettings {
    pub title: String,
    pub prompt: String,
    pub project_id: String,
    pub thread_id: Option<String>,
    pub fresh_session: bool,
    pub enabled: bool,
    pub schedule: Schedule,
    pub model: ModelSelection,
    pub options: TurnOptions,
}
