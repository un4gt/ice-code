use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase")]
pub enum Action {
    Refresh,
    RefreshQuota,
    Install,
    CancelInstall,
    RemoveRuntime,
    RemoveInstance,
    Login,
    Complete { flow: String, response: String },
    Cancel { flow: String },
    Logout,
}

impl std::fmt::Debug for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Refresh => "Refresh",
            Self::RefreshQuota => "RefreshQuota",
            Self::Install => "Install",
            Self::CancelInstall => "CancelInstall",
            Self::RemoveRuntime => "RemoveRuntime",
            Self::Login => "Login",
            Self::RemoveInstance => "RemoveInstance",
            Self::Complete { .. } => "Complete",
            Self::Cancel { .. } => "Cancel",
            Self::Logout => "Logout",
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SignIn {
    pub flow: String,
    pub url: String,
}

impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Antigravity sign-in")
    }
}
