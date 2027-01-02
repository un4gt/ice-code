use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use futures_util::future::BoxFuture;
use ice::{
    orchestration::Subagent,
    provider::{
        AuthStatus, ProviderRuntime, UsageLimits,
        failure::{FailureCode, FailureStage, ProviderFailure},
        instance::{AntigravityAuth, Settings},
        inventory::Inventory,
    },
};
use ring::digest::{SHA256, digest};
use semver::Version;
use serde_json::{Value, json};
use tokio::process::Command;

use ice_provider::{FileInput, command, discovery};
use ice_provider_acp as acp;

pub mod children;
pub mod installation;
pub mod login;
mod outcome;
pub mod profile;
mod prompt;
pub mod skills;
#[cfg(test)]
mod tests;
pub mod text;
mod usage;

#[derive(Clone, Debug, Default)]
pub struct Config {
    pub binary_path: Option<String>,
    pub settings: Settings,
}

impl Config {
    fn command(&self) -> Option<&str> {
        self.binary_path.as_deref()
    }
}

const KEY: &str = "GEMINI_API_KEY";
const GATEWAY: &str = "GOOGLE_GEMINI_BASE_URL";
const PRIVATE_ENV: &[&str] = &[
    KEY,
    GATEWAY,
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GCLOUD_PROJECT",
    "CLOUDSDK_CORE_PROJECT",
    "AGY_ACP_CCPA_PROJECT",
    "AGY_ACP_ENABLE_OAUTH",
    "GEMINI_HOME",
    "AGY_ACP_FORCE_FILE_STORAGE",
    "AGY_CLI_DISABLE_AUTO_UPDATE",
    "BROWSER",
    "PYTHONUNBUFFERED",
    "ELECTRON_RUN_AS_NODE",
    "CHROME_CRASHPAD_PIPE_NAME",
    "GEMINI_BASE_URL",
];

pub struct Launch {
    executable: discovery::Executable,
    pub profile: PathBuf,
    environment_auth: bool,
    settings: Settings,
    _runtime_lease: Option<fs::File>,
    _profile_lease: fs::File,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfileAccess {
    Run,
    Login,
    Logout,
}

impl Launch {
    pub async fn prepare(
        config: &Config,
        userdata: &Path,
        id: &str,
        runtime: &mut ProviderRuntime,
    ) -> io::Result<Arc<Self>> {
        Self::prepare_profile_launch(
            config,
            userdata,
            id,
            runtime,
            profile::environment_root().as_deref(),
            ProfileAccess::Run,
        )
        .await
    }

    pub async fn for_auth_change(
        config: &Config,
        userdata: &Path,
        id: &str,
        login: bool,
    ) -> io::Result<Arc<Self>> {
        Self::prepare_profile_launch(
            config,
            userdata,
            id,
            &mut ProviderRuntime::default(),
            profile::environment_root().as_deref(),
            if login {
                ProfileAccess::Login
            } else {
                ProfileAccess::Logout
            },
        )
        .await
    }

    async fn prepare_profile_launch(
        config: &Config,
        userdata: &Path,
        id: &str,
        runtime: &mut ProviderRuntime,
        gemini_root: Option<&Path>,
        access: ProfileAccess,
    ) -> io::Result<Arc<Self>> {
        let executable = installation::resolve(config.command(), userdata)
            .await
            .inspect_err(|error| {
                runtime.runtime_missing = error.kind() == io::ErrorKind::NotFound
                    && config.command().is_none()
                    && !runtime.managed_runtime;
            })?;
        executable.report(runtime);
        let settings = config.settings.clone();
        let profile = profile_path(userdata, id);
        let lease = installation::lease(userdata, &executable.program)?;
        let profile_lease = if access != ProfileAccess::Run {
            exclusive_profile(&profile).await?
        } else {
            let lock = profile_lock(&profile)?;
            lock.try_lock_shared().map_err(|_| {
                io::Error::other("Antigravity sign-in or profile maintenance in progress")
            })?;
            lock
        };
        let environment_root = gemini_root.filter(|_| {
            id == "antigravity"
                && access != ProfileAccess::Login
                && settings.antigravity_auth == AntigravityAuth::GoogleAccount
                && lease.is_none()
        });
        let mut launch = Self {
            executable,
            profile: environment_root.unwrap_or(&profile).to_owned(),
            environment_auth: environment_root.is_some(),
            settings,
            _runtime_lease: lease,
            _profile_lease: profile_lease,
        };
        let version = launch.version().await?;
        runtime.version = Some(version.to_string());
        if version < Version::new(1, 5, 1) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Antigravity ACP requires agy 1.5.1 or later",
            ));
        }
        // Older Ice versions could already have a separate login for the default instance.
        if launch.environment_auth
            && profile
                .join("antigravity-acp/antigravity-oauth-token")
                .try_exists()?
            && launch.environment_requires_login().await?
        {
            launch.environment_auth = false;
            launch.profile = profile;
        }
        if launch.environment_auth && access == ProfileAccess::Logout {
            return Err(io::Error::other("Manage the environment’s login in agy"));
        }
        if !launch.environment_auth {
            launch.prepare_profile()?;
            if let Some(gemini) = gemini_root {
                profile::sync(&launch.profile, gemini)?;
            }
        }
        Ok(Arc::new(launch))
    }

    async fn environment_requires_login(&self) -> io::Result<bool> {
        let cwd = tempfile::tempdir()?;
        let output = tokio::time::timeout(
            Duration::from_secs(30),
            self.command()?
                .arg("models")
                .current_dir(cwd.path())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .output(),
        )
        .await
        .map_err(|_| {
            io::Error::new(io::ErrorKind::TimedOut, "Antigravity model check timed out")
        })??;
        // Only a sign-in failure can select the instance login. ACP handles other diagnostics.
        Ok(!output.status.success()
            && String::from_utf8_lossy(&output.stderr)
                .to_ascii_lowercase()
                .contains("please sign in"))
    }

    fn prepare_profile(&self) -> io::Result<()> {
        let dir = self.profile.join("antigravity-acp");
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        safe_path(&self.profile)?;
        safe_path(&dir)?;
        builder.create(&dir)?;
        let file = dir.join("settings.json");
        safe_path(&file)?;
        let mut value: Value = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => json!({}),
            Err(e) => return Err(e),
        };
        let auth = value
            .as_object_mut()
            .ok_or_else(|| io::Error::other("Invalid Antigravity profile settings"))?
            .entry("auth")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| io::Error::other("Invalid Antigravity auth settings"))?;
        let desired = json!(self.settings.antigravity_auth);
        if auth.get("type") != Some(&desired) {
            auth.insert("type".into(), desired);
            let temp = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer_pretty(temp.as_file(), &value)?;
            temp.persist(file).map_err(|e| e.error)?;
        }
        Ok(())
    }

    fn version_command(&self) -> io::Result<Command> {
        let mut cmd = command::configured(self.executable.program.as_os_str())?;
        cmd.env_clear()
            .envs(std::env::vars_os().filter(|(k, _)| !k.to_str().is_some_and(reserved)));
        cmd.env("PATH", &self.executable.path);
        self.executable.apply(&mut cmd);
        let inherited: Vec<_> = cmd
            .as_std()
            .get_envs()
            .filter(|(k, _)| k.to_str().is_some_and(reserved))
            .map(|(k, _)| k.to_owned())
            .collect();
        for key in inherited {
            cmd.env_remove(key);
        }
        cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .kill_on_drop(true);
        Ok(cmd)
    }

    async fn version(&self) -> io::Result<Version> {
        let output = tokio::time::timeout(
            Duration::from_secs(90),
            self.version_command()?.arg("--version").output(),
        )
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "Antigravity version probe timed out",
            )
        })??;
        if !output.status.success() {
            return Err(io::Error::other("Antigravity version probe failed"));
        }
        String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .find_map(|s| Version::parse(s.trim_start_matches('v')).ok())
            .ok_or_else(|| io::Error::other("Unrecognized Antigravity CLI version"))
    }

    pub(crate) fn command(&self) -> io::Result<Command> {
        let mut cmd = self.version_command()?;
        let mut settings = self.settings.clone();
        let mut instance_key = None;
        let mut gateway = None;
        for var in &settings.environment {
            if var.name.eq_ignore_ascii_case(KEY)
                && settings.antigravity_auth == AntigravityAuth::GeminiApiKey
            {
                instance_key = Some(match &var.secret {
                    Some(source) => std::env::var(&source.reference)
                        .map_err(|_| io::Error::other("Missing Gemini API key reference"))?,
                    None => var.value.clone(),
                });
            } else if var.name.eq_ignore_ascii_case(GATEWAY)
                && settings.antigravity_auth == AntigravityAuth::GeminiApiKey
            {
                if var.secret.is_some() {
                    return Err(io::Error::other(
                        "Enter the Gemini gateway URL explicitly in Provider → Env",
                    ));
                }
                gateway = Some(var.value.trim().to_owned());
            }
        }
        settings.environment.retain(|v| !reserved(&v.name));
        discovery::apply_environment(&settings, &mut cmd)?;
        cmd.env("GEMINI_HOME", &self.profile);
        if self.environment_auth {
            if let Some(storage) = std::env::var_os("AGY_ACP_FORCE_FILE_STORAGE") {
                cmd.env("AGY_ACP_FORCE_FILE_STORAGE", storage);
            }
            return Ok(cmd);
        }
        cmd.env("AGY_ACP_FORCE_FILE_STORAGE", "1");
        if settings.antigravity_auth == AntigravityAuth::GeminiApiKey {
            let key = instance_key
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Set the Gemini API key for this instance",
                    )
                })?;
            cmd.env(KEY, key);
            if let Some(url) = gateway.filter(|s| !s.is_empty()) {
                cmd.env(GATEWAY, url);
            }
        } else {
            cmd.env("SSH_CONNECTION", "127.0.0.1 0 127.0.0.1 0");
        }
        Ok(cmd)
    }

    pub(crate) fn acp_command(&self) -> io::Result<Command> {
        let mut cmd = self.command()?;
        cmd.arg("acp").arg("--gemini-dir").arg(&self.profile).args([
            "--app-data-dir",
            profile::app_data_name(self.environment_auth),
        ]);
        Ok(cmd)
    }

    pub(crate) fn app_data(&self) -> PathBuf {
        self.profile
            .join(profile::app_data_name(self.environment_auth))
    }

    pub fn config(self: &Arc<Self>) -> acp::Config {
        acp::Config {
            auth_method_id: (!self.environment_auth).then(|| {
                match self.settings.antigravity_auth {
                    AntigravityAuth::GoogleAccount => "oauth-personal",
                    AntigravityAuth::GeminiApiKey => "gemini-api-key",
                }
                .into()
            }),
            extension: Some(self.clone()),
            ..Default::default()
        }
    }
}

impl acp::Extension for Launch {
    fn profile(&self) -> acp::Profile {
        acp::Profile {
            init_timeout: Duration::from_secs(90),
            outgoing_limit: 72 * 1024 * 1024,
            elicitation: true,
            pre_authenticate: true,
            resume_method: Some("session/resume"),
            probe_model_efforts: true,
            allow_permission_modes: true,
            allow_plan_mode: true,
            allow_context: true,
            allow_steering: true,
            settle_background_work: true,
            rich_tool_fields: true,
            ignored_stdout_prefix: Some(
                b"Open the following link to authenticate the ACP server: ",
            ),
            logout_unsupported_message: "Update Antigravity to a version supporting sign-out",
        }
    }

    fn spawn_command(&self) -> io::Result<Command> {
        self.acp_command()
    }

    fn session_meta(&self, capability_meta: &Value) -> Option<Value> {
        if capability_meta["antigravity"]["systemPrompt"]["append"] != true {
            return None;
        }
        Some(json!({"antigravity": {"systemPrompt": {"append": prompt::QUESTION_GUIDANCE}}}))
    }

    fn append_instructions(&self, meta: &mut Value, instructions: &str) -> bool {
        let Value::String(append) = &mut meta["antigravity"]["systemPrompt"]["append"] else {
            return false;
        };
        append.push_str("\n\n");
        append.push_str(instructions);
        true
    }

    fn auth_error(&self, error: acp::RpcError, auth_method_id: Option<&str>) -> io::Error {
        auth_error(
            error,
            auth_method_id.is_none_or(|id| id == "oauth-personal"),
        )
    }

    fn validate_command(&self, text: &str, inventory: Option<&Inventory>) -> io::Result<()> {
        prompt::validate_command(text, inventory)
    }

    fn attachment<'a>(
        &'a self,
        file: &'a FileInput,
        cwd: &'a Path,
        prompt_capabilities: &'a Value,
        attached_bytes: &'a mut u64,
    ) -> BoxFuture<'a, io::Result<Option<Value>>> {
        Box::pin(async move {
            prompt::attachment(file, cwd, prompt_capabilities, attached_bytes)
                .await
                .map(Some)
        })
    }

    fn wait_for_ready(&self, started: SystemTime) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            prompt::wait_for_mcp(&self.profile, &self.app_data(), started).await;
        })
    }

    fn start_outcome(&self, thread_id: &str) -> Option<Box<dyn acp::TurnOutcome>> {
        outcome::Baseline::start(&self.app_data(), thread_id)
            .map(|baseline| Box::new(baseline) as Box<dyn acp::TurnOutcome>)
    }

    fn subagents(&self, thread_id: &str) -> io::Result<Vec<Subagent>> {
        children::list(&self.app_data(), thread_id)
    }
}

fn auth_error(error: acp::RpcError, google_account: bool) -> io::Error {
    match error {
        // Only the Google login flow uses a browser. The same RPC code on
        // its own does not establish that a user needs to sign in.
        acp::RpcError::NoBrowser if google_account => io::Error::new(
            io::ErrorKind::PermissionDenied,
            ProviderFailure {
                code: FailureCode::AuthRequired,
                stage: FailureStage::Connect,
                rpc_code: Some(-32603),
            },
        ),
        acp::RpcError::Code(-32603) | acp::RpcError::NoBrowser => {
            let credential = if google_account {
                "Google Account"
            } else {
                "Gemini API key"
            };
            io::Error::other(format!(
                "Antigravity could not authenticate this instance using {credential} (JSON-RPC -32603). Check the instance settings and retry."
            ))
        }
        other => other.for_method("authenticate"),
    }
}

fn reserved(name: &str) -> bool {
    PRIVATE_ENV.iter().any(|key| name.eq_ignore_ascii_case(key))
}

pub(crate) fn safe_path(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    let link = {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let link = meta.file_type().is_symlink();
    if link {
        return Err(io::Error::other(
            "Unexpected link in the Antigravity private directory",
        ));
    }
    Ok(())
}

fn profile_lock(profile: &Path) -> io::Result<fs::File> {
    let parent = profile
        .parent()
        .ok_or_else(|| io::Error::other("Missing profile directory"))?;
    safe_path(parent)?;
    fs::create_dir_all(parent)?;
    let lock = profile.with_extension("lock");
    safe_path(&lock)?;
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)
}

async fn exclusive_profile(profile: &Path) -> io::Result<fs::File> {
    let lock = profile_lock(profile)?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match lock.try_lock() {
                Ok(()) => return Ok(lock),
                Err(fs::TryLockError::Error(e)) => return Err(e),
                Err(fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
            }
        }
    })
    .await
    .map_err(|_| io::Error::other("This Antigravity instance is still in use"))?
}

pub async fn reset_profile(
    userdata: &Path,
    id: &str,
    reset: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let profile = profile_path(userdata, id);
    let _lock = exclusive_profile(&profile).await?;
    safe_path(&profile)?;
    if !profile.try_exists()? {
        return reset();
    }
    let parent = profile
        .parent()
        .ok_or_else(|| io::Error::other("Missing profile directory"))?;
    let retired = tempfile::tempdir_in(parent)?;
    let held = retired.path().join("profile");
    fs::rename(&profile, &held)?;
    if let Err(error) = reset() {
        if let Err(restore) = fs::rename(&held, &profile) {
            let backup = retired.keep();
            return Err(io::Error::other(format!(
                "Could not restore profile at {}: {restore}",
                backup.display()
            )));
        }
        return Err(error);
    }
    retired.close()
}

pub fn profile_path(userdata: &Path, id: &str) -> PathBuf {
    let key = hex::encode(digest(&SHA256, id.as_bytes()).as_ref());
    userdata.join("providers").join("antigravity").join(key)
}

pub async fn probe(
    config: &Config,
    userdata: &Path,
    id: &str,
    runtime: &mut ProviderRuntime,
) -> io::Result<Vec<ice::orchestration::ProviderModel>> {
    let launch = Launch::prepare(config, userdata, id, runtime).await?;
    probe_prepared(&launch, userdata, id, runtime).await
}

pub async fn refresh_quota(config: &Config, userdata: &Path, id: &str) -> io::Result<UsageLimits> {
    if config.settings.antigravity_auth == AntigravityAuth::GeminiApiKey {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Project usage and quota are unavailable with a Gemini API key",
        ));
    }
    let mut runtime = ProviderRuntime::default();
    let launch = Launch::prepare(config, userdata, id, &mut runtime).await?;
    read_quota(&launch, runtime.version.as_deref()).await
}

async fn read_quota(launch: &Launch, version: Option<&str>) -> io::Result<UsageLimits> {
    if version
        .and_then(|s| Version::parse(s).ok())
        .is_some_and(|v| v >= Version::new(1, 5, 22))
    {
        usage::read(launch).await
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Update to Antigravity 1.5.22 or later to read subscription quota",
        ))
    }
}

async fn probe_prepared(
    launch: &Arc<Launch>,
    userdata: &Path,
    id: &str,
    runtime: &mut ProviderRuntime,
) -> io::Result<Vec<ice::orchestration::ProviderModel>> {
    if launch.settings.antigravity_auth == AntigravityAuth::GeminiApiKey {
        runtime.usage_status =
            Some("Project usage and quota are unavailable with a Gemini API key".into());
    }
    let cwd = tempfile::tempdir()?;
    runtime.environment_auth = launch.environment_auth;
    let result = acp::Acp::probe(&launch.config(), cwd.path(), userdata, id).await;
    runtime.auth_label = Some(
        match launch.settings.antigravity_auth {
            AntigravityAuth::GoogleAccount if launch.environment_auth => "Environment agy login",
            AntigravityAuth::GoogleAccount => "Google Account",
            AntigravityAuth::GeminiApiKey => "Gemini API key",
        }
        .into(),
    );
    match &result {
        Ok(_) => {
            if launch.settings.antigravity_auth == AntigravityAuth::GoogleAccount {
                runtime.auth = AuthStatus::Authenticated;
                match read_quota(launch, runtime.version.as_deref()).await {
                    Ok(limits) => runtime.usage_limits = Some(limits),
                    Err(error) => runtime.usage_status = Some(error.to_string()),
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            runtime.auth = AuthStatus::Unauthenticated
        }
        _ => {}
    }
    result
}
