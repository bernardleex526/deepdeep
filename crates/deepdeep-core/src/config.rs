use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::debug;

use crate::types::DemoScenario;

/// Default loopback HTTP ingest port (DESIGN.md Section 3.2).
pub const DEFAULT_HTTP_PORT: u16 = 47821;
/// Default built-in skin ID.
pub const DEFAULT_SKIN_ID: &str = "default-whale";
/// Default settings schema version.
pub const SETTINGS_SCHEMA_VERSION: u16 = 1;
/// Minimum accepted length for a persisted bearer token.
const MIN_TOKEN_LEN: usize = 32;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not resolve platform application data directory")]
    MissingDataDir,
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to serialize/deserialize settings JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Notification, sound, and Do-Not-Disturb settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct NotificationSettings {
    pub enabled: bool,
    pub dnd_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dnd_start_hour: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dnd_end_hour: Option<u8>,
    pub muted: bool,
    pub volume: f32,
    pub cooldown_secs: u64,
    pub skip_when_focused: bool,
    pub on_done: bool,
    pub on_waiting_approval: bool,
    pub on_stalled: bool,
    pub on_retrying: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            dnd_enabled: false,
            dnd_start_hour: None,
            dnd_end_hour: None,
            muted: false,
            volume: 0.6,
            cooldown_secs: 60,
            skip_when_focused: true,
            on_done: true,
            on_waiting_approval: true,
            on_stalled: true,
            on_retrying: true,
        }
    }
}

/// Partial update for [`NotificationSettings`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct NotificationSettingsPatch {
    pub enabled: Option<bool>,
    pub dnd_enabled: Option<bool>,
    pub dnd_start_hour: Option<Option<u8>>,
    pub dnd_end_hour: Option<Option<u8>>,
    pub muted: Option<bool>,
    pub volume: Option<f32>,
    pub cooldown_secs: Option<u64>,
    pub skip_when_focused: Option<bool>,
    pub on_done: Option<bool>,
    pub on_waiting_approval: Option<bool>,
    pub on_stalled: Option<bool>,
    pub on_retrying: Option<bool>,
}

/// Optional semantic LLM helper provider (strictly disabled by default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LlmProvider {
    #[default]
    #[serde(alias = "disabled")]
    None,
    Ollama,
    OpenAiCompatible,
}

/// Optional sparse LLM / Ollama semantic assist settings (DESIGN.md Section 5.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct LlmAssistSettings {
    pub enabled: bool,
    pub provider: LlmProvider,
    pub endpoint: String,
    pub model: String,
    pub api_key_configured: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    pub consent_granted: bool,
    pub timeout_ms: u64,
    pub cooldown_secs: u64,
}

impl Default for LlmAssistSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: LlmProvider::None,
            endpoint: "http://127.0.0.1:11434".to_string(),
            model: "qwen2.5:3b".to_string(),
            api_key_configured: false,
            api_key: None,
            consent_granted: false,
            timeout_ms: 4_000,
            cooldown_secs: 60,
        }
    }
}

/// Partial update for [`LlmAssistSettings`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct LlmAssistSettingsPatch {
    pub enabled: Option<bool>,
    pub provider: Option<LlmProvider>,
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub api_key_configured: Option<bool>,
    pub api_key: Option<Option<String>>,
    pub consent_granted: Option<bool>,
    pub timeout_ms: Option<u64>,
    pub cooldown_secs: Option<u64>,
}

/// Local archival, secret redaction, backfill, and storage hygiene settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PrivacySettings {
    pub redact_secrets: bool,
    pub backfill_days: u32,
    pub backfill_max_sessions: u32,
    pub db_soft_limit_mb: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retention_days: Option<u32>,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            redact_secrets: true,
            backfill_days: 90,
            backfill_max_sessions: 500,
            db_soft_limit_mb: 500,
            retention_days: None,
        }
    }
}

/// Partial update for [`PrivacySettings`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PrivacySettingsPatch {
    pub redact_secrets: Option<bool>,
    pub backfill_days: Option<u32>,
    pub backfill_max_sessions: Option<u32>,
    pub db_soft_limit_mb: Option<u64>,
    pub retention_days: Option<Option<u32>>,
}

/// Floating HUD display, skin, shortcut, and docking settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct HudSettings {
    pub always_visible: bool,
    pub auto_hide_delay_secs: u64,
    pub edge_peek_enabled: bool,
    pub global_shortcut: String,
    pub active_skin_id: String,
    pub reduced_motion: bool,
    pub scale: f32,
    pub follow_fullscreen_spaces: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_y: Option<f64>,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self {
            always_visible: false,
            auto_hide_delay_secs: 15,
            edge_peek_enabled: true,
            global_shortcut: "CommandOrControl+Shift+D".to_string(),
            active_skin_id: DEFAULT_SKIN_ID.to_string(),
            reduced_motion: false,
            scale: 1.0,
            follow_fullscreen_spaces: false,
            anchor_x: None,
            anchor_y: None,
        }
    }
}

/// Partial update for [`HudSettings`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct HudSettingsPatch {
    pub always_visible: Option<bool>,
    pub auto_hide_delay_secs: Option<u64>,
    pub edge_peek_enabled: Option<bool>,
    pub global_shortcut: Option<String>,
    pub active_skin_id: Option<String>,
    pub reduced_motion: Option<bool>,
    pub scale: Option<f32>,
    pub follow_fullscreen_spaces: Option<bool>,
    pub anchor_x: Option<Option<f64>>,
    pub anchor_y: Option<Option<f64>>,
}

/// Complete persisted application configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct AppSettings {
    pub schema_version: u16,
    pub http_port: u16,
    pub hud: HudSettings,
    pub notifications: NotificationSettings,
    pub llm_assist: LlmAssistSettings,
    pub privacy: PrivacySettings,
    pub demo_mode: bool,
    pub demo_scenario: DemoScenario,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            http_port: DEFAULT_HTTP_PORT,
            hud: HudSettings::default(),
            notifications: NotificationSettings::default(),
            llm_assist: LlmAssistSettings::default(),
            privacy: PrivacySettings::default(),
            demo_mode: false,
            demo_scenario: DemoScenario::SingleSmooth,
        }
    }
}

/// Partial update payload accepted by `update_settings`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct SettingsPatch {
    pub http_port: Option<u16>,
    pub hud: Option<HudSettingsPatch>,
    pub notifications: Option<NotificationSettingsPatch>,
    pub llm_assist: Option<LlmAssistSettingsPatch>,
    pub privacy: Option<PrivacySettingsPatch>,
    pub demo_mode: Option<bool>,
    pub demo_scenario: Option<DemoScenario>,
}

impl AppSettings {
    /// Applies a partial settings patch in place.
    pub fn apply_patch(&mut self, patch: SettingsPatch) {
        if let Some(port) = patch.http_port {
            self.http_port = port;
        }
        if let Some(hud) = patch.hud {
            if let Some(v) = hud.always_visible {
                self.hud.always_visible = v;
            }
            if let Some(v) = hud.auto_hide_delay_secs {
                self.hud.auto_hide_delay_secs = v;
            }
            if let Some(v) = hud.edge_peek_enabled {
                self.hud.edge_peek_enabled = v;
            }
            if let Some(v) = hud.global_shortcut {
                self.hud.global_shortcut = v;
            }
            if let Some(v) = hud.active_skin_id {
                self.hud.active_skin_id = v;
            }
            if let Some(v) = hud.reduced_motion {
                self.hud.reduced_motion = v;
            }
            if let Some(v) = hud.scale {
                self.hud.scale = v.clamp(0.75, 1.5);
            }
            if let Some(v) = hud.follow_fullscreen_spaces {
                self.hud.follow_fullscreen_spaces = v;
            }
            if let Some(v) = hud.anchor_x {
                self.hud.anchor_x = v;
            }
            if let Some(v) = hud.anchor_y {
                self.hud.anchor_y = v;
            }
        }
        if let Some(n) = patch.notifications {
            if let Some(v) = n.enabled {
                self.notifications.enabled = v;
            }
            if let Some(v) = n.dnd_enabled {
                self.notifications.dnd_enabled = v;
            }
            if let Some(v) = n.dnd_start_hour {
                self.notifications.dnd_start_hour = v;
            }
            if let Some(v) = n.dnd_end_hour {
                self.notifications.dnd_end_hour = v;
            }
            if let Some(v) = n.muted {
                self.notifications.muted = v;
            }
            if let Some(v) = n.volume {
                self.notifications.volume = v.clamp(0.0, 1.0);
            }
            if let Some(v) = n.cooldown_secs {
                self.notifications.cooldown_secs = v;
            }
            if let Some(v) = n.skip_when_focused {
                self.notifications.skip_when_focused = v;
            }
            if let Some(v) = n.on_done {
                self.notifications.on_done = v;
            }
            if let Some(v) = n.on_waiting_approval {
                self.notifications.on_waiting_approval = v;
            }
            if let Some(v) = n.on_stalled {
                self.notifications.on_stalled = v;
            }
            if let Some(v) = n.on_retrying {
                self.notifications.on_retrying = v;
            }
        }
        if let Some(llm) = patch.llm_assist {
            if let Some(v) = llm.enabled {
                self.llm_assist.enabled = v;
            }
            if let Some(v) = llm.provider {
                self.llm_assist.provider = v;
            }
            if let Some(v) = llm.endpoint {
                self.llm_assist.endpoint = v;
            }
            if let Some(v) = llm.model {
                self.llm_assist.model = v;
            }
            if let Some(v) = llm.api_key {
                self.llm_assist.api_key_configured = v.as_deref().is_some_and(|s| !s.is_empty());
                self.llm_assist.api_key = v;
            } else if let Some(v) = llm.api_key_configured {
                self.llm_assist.api_key_configured = v;
            }
            if let Some(v) = llm.consent_granted {
                self.llm_assist.consent_granted = v;
            }
            if let Some(v) = llm.timeout_ms {
                self.llm_assist.timeout_ms = v;
            }
            if let Some(v) = llm.cooldown_secs {
                self.llm_assist.cooldown_secs = v;
            }
        }
        if let Some(p) = patch.privacy {
            if let Some(v) = p.redact_secrets {
                self.privacy.redact_secrets = v;
            }
            if let Some(v) = p.backfill_days {
                self.privacy.backfill_days = v;
            }
            if let Some(v) = p.backfill_max_sessions {
                self.privacy.backfill_max_sessions = v;
            }
            if let Some(v) = p.db_soft_limit_mb {
                self.privacy.db_soft_limit_mb = v;
            }
            if let Some(v) = p.retention_days {
                self.privacy.retention_days = v;
            }
        }
        if let Some(v) = patch.demo_mode {
            self.demo_mode = v;
        }
        if let Some(v) = patch.demo_scenario {
            self.demo_scenario = v;
        }
    }

    /// Loads settings from disk, returning [`AppSettings::default`] if the file does not exist.
    pub fn load_or_default(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(serde_json::from_str(&raw)?)
    }

    /// Persists settings as formatted JSON, creating parent directories if necessary.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let encoded = serde_json::to_string_pretty(self)?;
        fs::write(path, encoded).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(())
    }
}

/// Cross-platform filesystem layout for DeepDeep local storage (DESIGN.md Section 6.1).
///
/// - macOS: `~/Library/Application Support/dev.deepdeep.app`
/// - Windows: `%APPDATA%\DeepDeep`
/// - Linux: `~/.local/share/deepdeep` (or `$XDG_DATA_HOME/deepdeep`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub settings_path: PathBuf,
    pub token_path: PathBuf,
    pub skins_dir: PathBuf,
    pub backups_dir: PathBuf,
}

impl AppPaths {
    /// Resolves standard platform paths using OS data directories.
    pub fn resolve() -> Result<Self, ConfigError> {
        let base = dirs::data_dir().ok_or(ConfigError::MissingDataDir)?;
        Ok(Self::from_data_dir(base.join(platform_app_dir_name())))
    }

    /// Builds an [`AppPaths`] layout rooted at an explicit directory (useful for tests/overrides).
    pub fn from_data_dir(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let db_path = data_dir.join("deepdeep.db");
        let settings_path = data_dir.join("settings.json");
        let token_path = data_dir.join("local_token");
        let skins_dir = data_dir.join("skins");
        let backups_dir = data_dir.join("backups");
        Self {
            data_dir,
            db_path,
            settings_path,
            token_path,
            skins_dir,
            backups_dir,
        }
    }

    /// Ensures the data, skins, and backups directories exist on disk.
    pub fn ensure_dirs(&self) -> Result<(), ConfigError> {
        for dir in [&self.data_dir, &self.skins_dir, &self.backups_dir] {
            fs::create_dir_all(dir).map_err(|source| ConfigError::Io {
                path: dir.clone(),
                source,
            })?;
        }
        Ok(())
    }
}

fn platform_app_dir_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "dev.deepdeep.app"
    }
    #[cfg(target_os = "windows")]
    {
        "DeepDeep"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "deepdeep"
    }
}

/// Generates a 256-bit cryptographically secure random bearer token encoded as 64 lowercase hex chars.
pub fn generate_bearer_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let mut hex = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Loads the local HTTP ingest bearer token from `token_path`, or generates and persists a new
/// high-entropy token if missing or invalid. On Unix platforms, permissions are enforced to `0600`.
pub fn load_or_create_token(token_path: &Path) -> Result<String, ConfigError> {
    if token_path.exists() {
        let existing = fs::read_to_string(token_path).map_err(|source| ConfigError::Io {
            path: token_path.to_path_buf(),
            source,
        })?;
        let trimmed = existing.trim();
        if trimmed.len() >= MIN_TOKEN_LEN
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            enforce_owner_only_permissions(token_path)?;
            return Ok(trimmed.to_string());
        }
    }

    if let Some(parent) = token_path.parent() {
        fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let token = generate_bearer_token();
    write_token_file(token_path, &token)?;
    enforce_owner_only_permissions(token_path)?;
    debug!(path = %token_path.display(), "generated new local bearer token");
    Ok(token)
}

fn write_token_file(token_path: &Path, token: &str) -> Result<(), ConfigError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(token_path)
            .map_err(|source| ConfigError::Io {
                path: token_path.to_path_buf(),
                source,
            })?;
        file.write_all(token.as_bytes())
            .and_then(|_| file.write_all(b"\n"))
            .map_err(|source| ConfigError::Io {
                path: token_path.to_path_buf(),
                source,
            })?;
    }
    #[cfg(not(unix))]
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(token_path)
            .map_err(|source| ConfigError::Io {
                path: token_path.to_path_buf(),
                source,
            })?;
        file.write_all(token.as_bytes())
            .and_then(|_| file.write_all(b"\n"))
            .map_err(|source| ConfigError::Io {
                path: token_path.to_path_buf(),
                source,
            })?;
    }
    Ok(())
}

fn enforce_owner_only_permissions(token_path: &Path) -> Result<(), ConfigError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(token_path, fs::Permissions::from_mode(0o600)).map_err(|source| {
            ConfigError::Io {
                path: token_path.to_path_buf(),
                source,
            }
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = token_path;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn settings_default_patch_and_snake_case_roundtrip() {
        let dir = tempdir().unwrap();
        let paths = AppPaths::from_data_dir(dir.path());
        paths.ensure_dirs().unwrap();
        assert!(paths.skins_dir.is_dir());
        assert!(paths.backups_dir.is_dir());

        let mut settings = AppSettings::load_or_default(&paths.settings_path).unwrap();
        assert_eq!(settings.http_port, DEFAULT_HTTP_PORT);
        assert!(!settings.llm_assist.enabled);
        assert!(settings.privacy.redact_secrets);

        settings.apply_patch(SettingsPatch {
            http_port: Some(47825),
            notifications: Some(NotificationSettingsPatch {
                muted: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        });
        assert!(settings.notifications.muted);
        assert!(settings.notifications.enabled);
        settings.save(&paths.settings_path).unwrap();

        let raw = fs::read_to_string(&paths.settings_path).unwrap();
        assert!(raw.contains("\"http_port\": 47825"));
        assert!(raw.contains("\"llm_assist\""));
        assert!(raw.contains("\"active_skin_id\": \"default-whale\""));
        assert!(raw.contains("\"muted\": true"));

        let reloaded = AppSettings::load_or_default(&paths.settings_path).unwrap();
        assert_eq!(reloaded, settings);
    }

    #[test]
    fn bearer_token_created_reloaded_and_chmod_0600() {
        let dir = tempdir().unwrap();
        let token_path = dir.path().join("local_token");

        let token1 = load_or_create_token(&token_path).unwrap();
        assert_eq!(token1.len(), 64);
        assert!(token1.chars().all(|c| c.is_ascii_hexdigit()));

        // Reload returns the exact same persisted token
        let token2 = load_or_create_token(&token_path).unwrap();
        assert_eq!(token1, token2);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&token_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn resolve_app_paths_matches_platform_convention() {
        let paths = AppPaths::resolve().unwrap();
        let name = paths
            .data_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap();
        #[cfg(target_os = "macos")]
        assert_eq!(name, "dev.deepdeep.app");
        #[cfg(target_os = "windows")]
        assert_eq!(name, "DeepDeep");
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        assert_eq!(name, "deepdeep");
        assert!(paths.db_path.ends_with("deepdeep.db"));
    }
}
