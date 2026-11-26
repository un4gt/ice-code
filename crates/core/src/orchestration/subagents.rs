use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Subagent {
    pub id: String,
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub model: Option<String>,
    pub status: SubagentStatus,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SubagentStatus {
    #[default]
    Unknown,
    Pending,
    Running,
    Completed,
    Interrupted,
    Failed,
    Closed,
}

pub fn record_subagents(
    log: &mut Vec<Subagent>,
    observations: Vec<Subagent>,
    discover: bool,
) -> bool {
    let mut changed = false;
    for observation in observations {
        if let Some(agent) = log.iter_mut().find(|agent| agent.id == observation.id) {
            if let Some(title) = observation.title
                && agent.title.as_ref() != Some(&title)
            {
                agent.title = Some(title);
                changed = true;
            }
            if let Some(path) = observation.path
                && agent.path.as_ref() != Some(&path)
            {
                agent.path = Some(path);
                changed = true;
            }
            if let Some(parent) = observation.parent
                && agent.parent.as_ref() != Some(&parent)
            {
                agent.parent = Some(parent);
                changed = true;
            }
            if let Some(model) = observation.model
                && agent.model.as_ref() != Some(&model)
            {
                agent.model = Some(model);
                changed = true;
            }
            if observation.status != SubagentStatus::Unknown && agent.status != observation.status {
                agent.status = observation.status;
                changed = true;
            }
        } else if discover {
            log.push(observation);
            changed = true;
        }
    }
    changed
}
