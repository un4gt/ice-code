use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Inventory {
    pub slash_commands: Vec<Command>,
    pub skills: Vec<Skill>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Command {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<CommandInput>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandInput {
    pub hint: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    pub name: String,
    pub path: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_invocable: Option<bool>,
}

pub fn skill_mentions(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .filter_map(|word| {
            let name = word.strip_prefix('$')?;
            let valid = name.starts_with(|c: char| c.is_ascii_alphanumeric())
                && name.bytes().any(|c| c.is_ascii_alphabetic())
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b':'));
            valid.then_some(name)
        })
        .collect()
}

impl Inventory {
    pub fn add_command(&mut self, name: &str, description: &str, hint: Option<&str>) {
        let name = name.trim();
        let description = description.trim();
        if name.is_empty()
            || self
                .slash_commands
                .iter()
                .any(|c| c.name.eq_ignore_ascii_case(name))
        {
            return;
        }
        self.slash_commands.push(Command {
            name: name.to_owned(),
            description: (!description.is_empty()).then(|| description.to_owned()),
            input: hint
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| CommandInput { hint: s.to_owned() }),
        });
    }

    pub fn compact(&mut self) {
        self.add_command(
            "compact",
            "Summarize the conversation and reduce context usage",
            None,
        );
    }
}
