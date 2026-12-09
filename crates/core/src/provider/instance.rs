//! Per-instance launch settings and provider-specific configuration.
use super::claude;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt, io};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub accent_color: Option<String>,
    pub launch_args: String,
    #[serde(flatten, skip_serializing_if = "claude::Settings::is_empty")]
    pub claude: claude::Settings,
    #[serde(skip_serializing_if = "AntigravityAuth::is_personal")]
    pub antigravity_auth: AntigravityAuth,
    pub environment: Vec<Variable>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AntigravityAuth {
    #[default]
    #[serde(rename = "oauth-personal")]
    GoogleAccount,
    #[serde(rename = "gemini-api-key")]
    GeminiApiKey,
}

impl AntigravityAuth {
    fn is_personal(&self) -> bool {
        *self == Self::GoogleAccount
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Variable {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<SecretReference>,
    pub name: String,
    pub value: String,
    pub sensitive: bool,
    pub value_redacted: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SecretReference {
    pub provider: String,
    pub reference: String,
}

impl fmt::Debug for Variable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Variable")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Settings {
    pub fn validate(&self) -> io::Result<()> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidInput, message);
        if !self.claude.auto_compact_window.is_empty()
            && !self
                .claude
                .auto_compact_window
                .parse::<u32>()
                .is_ok_and(|n| {
                    (100_000..=1_000_000).contains(&n)
                        && n.to_string() == self.claude.auto_compact_window
                })
        {
            return Err(invalid(
                "Auto-compact after must be between 100,000 and 1,000,000 tokens",
            ));
        }
        let mut names = BTreeSet::new();
        for var in &self.environment {
            if var.name.is_empty()
                || var.name.contains(['=', '\0'])
                || var.value.contains('\0')
                || var.name.trim() != var.name
            {
                return Err(invalid("Invalid environment variable name or value"));
            }
            let key = if cfg!(windows) {
                var.name.to_uppercase()
            } else {
                var.name.clone()
            };
            if !names.insert(key) {
                return Err(invalid("Duplicate environment variable"));
            }
            if var.secret.as_ref().is_some_and(|r| {
                r.provider.is_empty()
                    || r.reference.trim().is_empty()
                    || !var.value.is_empty()
                    || !var.sensitive
                    || var.value_redacted
            }) {
                return Err(invalid("Invalid secret reference"));
            }
            if var.value_redacted && (!var.value.is_empty() || !var.sensitive) {
                return Err(invalid("Invalid redacted variable"));
            }
        }
        Ok(())
    }
}

impl Settings {
    /// Merge a provider instance envelope; older clients may omit individual fields.
    pub fn read_instance(mut self, instance: &serde_json::Value) -> io::Result<Self> {
        self.accent_color = instance["accentColor"].as_str().map(str::to_owned);
        let config = &instance["config"];
        if let Some(value) = config.get("launchArgs") {
            self.launch_args = serde_json::from_value(value.clone())?;
        }
        if instance["driver"] == "antigravity"
            && let Some(auth) = config.get("authMethod")
        {
            self.antigravity_auth = serde_json::from_value(auth.clone())?;
        }
        if instance["driver"] == "claudeAgent" {
            if let Some(value) = config.get("homePath") {
                self.claude.home_path = serde_json::from_value(value.clone())?;
            }
            if let Some(value) = config.get("autoCompactWindow") {
                self.claude.auto_compact_window = serde_json::from_value(value.clone())?;
            }
            if let Some(mode) = config.get("idleCompaction") {
                self.claude.idle_compaction = serde_json::from_value(mode.clone())?;
            }
            if let Some(access) = instance.get("usageAccess") {
                self.claude.usage_access = access == "allowed";
            }
        }
        if let Some(env) = instance.get("environment") {
            self.environment = serde_json::from_value(env.clone())?;
        }
        Ok(self)
    }

    pub fn write_instance(&self, instance: &mut serde_json::Value) {
        use serde_json::json;
        let claude = instance["driver"] == "claudeAgent";
        if instance["driver"] == "antigravity" {
            instance["config"]["authMethod"] = json!(self.antigravity_auth);
        }
        let config = &mut instance["config"];
        config["launchArgs"] = json!(self.launch_args);
        if claude {
            config["homePath"] = json!(self.claude.home_path);
            config["autoCompactWindow"] = json!(self.claude.auto_compact_window);
            config["idleCompaction"] = json!(self.claude.idle_compaction);
        }
        if let Some(color) = &self.accent_color {
            instance["accentColor"] = json!(color);
        } else if let Some(map) = instance.as_object_mut() {
            map.remove("accentColor");
        }
        instance["environment"] = json!(self.environment);
        if claude {
            instance["usageAccess"] = json!(if self.claude.usage_access {
                "allowed"
            } else {
                "denied"
            });
        }
    }
}

// Tokenize CLI launch arguments, including unquoted Windows paths and empty quoted arguments.
pub fn launch_arguments(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut argument = String::new();
    let mut quote = None;
    let mut quoted = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if quote == Some(ch) {
            quote = None;
        } else if quote.is_none() && matches!(ch, '"' | '\'') {
            quote = Some(ch);
            quoted = true;
        } else if quote.is_none() && ch.is_ascii_whitespace() {
            if quoted || !argument.is_empty() {
                args.push(std::mem::take(&mut argument));
                quoted = false;
            }
        } else if ch == '\\'
            && let Some(next) = chars.next_if(|next| match quote {
                Some('"') => matches!(*next, '"' | '\\' | '$' | '\x60'),
                None => next.is_whitespace() || matches!(*next, '\'' | '"'),
                _ => false,
            })
        {
            argument.push(next);
        } else {
            argument.push(ch);
        }
    }
    if quoted || !argument.is_empty() {
        args.push(argument);
    }
    args
}
