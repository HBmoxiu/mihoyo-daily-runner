use anyhow::{Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(default = "default_w")]
    pub target_width: u32,
    #[serde(default = "default_h")]
    pub target_height: u32,
    #[serde(default = "default_true")]
    pub dry_run: bool,
    #[serde(default = "default_post_action")]
    pub post_run_action: String,
    #[serde(default = "default_hold_ms")]
    pub click_hold_ms: u64,
    #[serde(default = "default_step_delay_ms")]
    pub step_delay_ms: u64,
}

fn default_w() -> u32 {
    2560
}
fn default_h() -> u32 {
    1440
}
fn default_true() -> bool {
    true
}
fn default_post_action() -> String {
    "none".to_string()
}
fn default_hold_ms() -> u64 {
    45
}
fn default_step_delay_ms() -> u64 {
    350
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            target_width: 2560,
            target_height: 1440,
            dry_run: true,
            post_run_action: "none".to_string(),
            click_hold_ms: 45,
            step_delay_ms: 350,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisionConfig {
    #[serde(default = "default_ocr_score")]
    pub ocr_min_score: f64,
    #[serde(default = "default_tpl_thr")]
    pub template_threshold: f64,
}

fn default_ocr_score() -> f64 {
    0.55
}
fn default_tpl_thr() -> f64 {
    0.80
}

impl Default for VisionConfig {
    fn default() -> Self {
        Self {
            ocr_min_score: 0.55,
            template_threshold: 0.80,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiagnosticsConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub save_screenshot: bool,
    #[serde(default = "default_max_diagnostic_reports")]
    pub max_reports: usize,
}

fn default_max_diagnostic_reports() -> usize {
    20
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            save_screenshot: true,
            max_reports: 20,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_order")]
    pub order: u32,
    #[serde(default)]
    pub exe_path: String,
    #[serde(default = "default_true")]
    pub close_after_done: bool,
    #[serde(default)]
    pub enabled_tasks: Vec<String>,
}

fn default_order() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_server")]
    pub server: String,
    #[serde(default = "default_port")]
    pub backend_port: u16,
    #[serde(default = "default_registry_url")]
    pub registry_url: String,
    #[serde(default)]
    pub disclaimer_accepted: bool,
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub vision: VisionConfig,
    #[serde(default)]
    pub diagnostics: DiagnosticsConfig,
    #[serde(default)]
    pub games: BTreeMap<String, GameConfig>,
}

pub const OFFICIAL_REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/HBmoxiu/mihoyo-daily-runner/registry/index.json";

fn default_server() -> String {
    "cn_official".to_string()
}
fn default_port() -> u16 {
    17409
}
fn default_registry_url() -> String {
    OFFICIAL_REGISTRY_URL.to_string()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server: "cn_official".to_string(),
            backend_port: 17409,
            registry_url: OFFICIAL_REGISTRY_URL.to_string(),
            disclaimer_accepted: false,
            general: GeneralConfig::default(),
            vision: VisionConfig::default(),
            diagnostics: DiagnosticsConfig::default(),
            games: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryRecord {
    pub date: String,
    pub timestamp: String,
    pub game_id: String,
    pub display_name: String,
    pub status: String,
    pub dry_run: bool,
    pub duration_secs: f64,
    pub completed_tasks: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct ProjectPaths {
    pub root: PathBuf,
    pub install_dir: PathBuf,
    pub data_dir: PathBuf,
    pub is_dev_mode: bool,
    pub using_fallback_data_dir: bool,
    pub config_dir: PathBuf,
    pub modules_dir: PathBuf,
    pub registry_dir: PathBuf,
    pub templates_dir: PathBuf,
    pub diagnostics_dir: PathBuf,
    pub default_config_path: PathBuf,
    pub user_config_path: PathBuf,
    pub history_path: PathBuf,
}

static WRITE_PROBE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Probes directory writability via atomic create/write/delete of a temporary marker file.
pub fn probe_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = WRITE_PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let probe_path = dir.join(format!(
        ".mdr_write_probe_{}_{}_{}.tmp",
        std::process::id(),
        nanos,
        seq
    ));

    let write_ok = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_path)
    {
        Ok(mut f) => f.write_all(b"ok").is_ok() && f.flush().is_ok(),
        Err(_) => return false,
    };

    let remove_ok = std::fs::remove_file(&probe_path).is_ok();
    write_ok && remove_ok
}

fn is_install_dir_data_writable(install_dir: &Path) -> bool {
    if !install_dir.is_dir() {
        return false;
    }
    let mut root_writable: Option<bool> = None;
    for sub in ["config", "modules", "templates", "diagnostics"] {
        let sub_path = install_dir.join(sub);
        if sub_path.exists() {
            if !sub_path.is_dir() || !probe_dir_writable(&sub_path) {
                return false;
            }
        } else {
            let can_write_root = *root_writable.get_or_insert_with(|| probe_dir_writable(install_dir));
            if !can_write_root {
                return false;
            }
        }
    }
    true
}

impl ProjectPaths {
    fn from_install_and_data(
        install_dir: impl AsRef<Path>,
        data_dir: impl AsRef<Path>,
        is_dev_mode: bool,
        using_fallback_data_dir: bool,
    ) -> Self {
        let install_dir = install_dir.as_ref().to_path_buf();
        let data_dir = data_dir.as_ref().to_path_buf();
        let config_dir = data_dir.join("config");
        let modules_dir = data_dir.join("modules");
        let templates_dir = data_dir.join("templates");
        let diagnostics_dir = data_dir.join("diagnostics");
        let registry_dir = install_dir.join("registry");
        let default_config_path = install_dir.join("config").join("default_config.yaml");
        Self {
            user_config_path: config_dir.join("user_config.yaml"),
            history_path: config_dir.join("history.json"),
            root: install_dir.clone(),
            install_dir,
            data_dir,
            is_dev_mode,
            using_fallback_data_dir,
            config_dir,
            modules_dir,
            registry_dir,
            templates_dir,
            diagnostics_dir,
            default_config_path,
        }
    }

    pub fn from_root(root: impl AsRef<Path>) -> Self {
        let root_ref = root.as_ref();
        Self::from_install_and_data(root_ref, root_ref, Self::is_dev_repo_root(root_ref), false)
    }

    /// Identifies a source-repository checkout so dev mode keeps writing into the repo root.
    pub fn is_dev_repo_root(dir: &Path) -> bool {
        dir.join("backend").join("Cargo.toml").is_file()
    }

    pub fn default_fallback_data_dir() -> PathBuf {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let trimmed = local_app_data.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("MihoyoDailyRunner");
            }
        }
        if let Ok(user_profile) = std::env::var("USERPROFILE") {
            let trimmed = user_profile.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed)
                    .join("AppData")
                    .join("Local")
                    .join("MihoyoDailyRunner");
            }
        }
        std::env::temp_dir().join("MihoyoDailyRunner")
    }

    pub fn resolve_for_install_dir(
        install_dir: impl AsRef<Path>,
        fallback_data_dir: impl AsRef<Path>,
    ) -> Self {
        let install_dir = install_dir.as_ref();
        if Self::is_dev_repo_root(install_dir) {
            return Self::from_install_and_data(install_dir, install_dir, true, false);
        }
        if is_install_dir_data_writable(install_dir) {
            Self::from_install_and_data(install_dir, install_dir, false, false)
        } else {
            Self::from_install_and_data(install_dir, fallback_data_dir.as_ref(), false, true)
        }
    }

    pub fn resolve(explicit_root: Option<PathBuf>) -> Self {
        let fallback = Self::default_fallback_data_dir();
        if let Some(root) = explicit_root {
            return Self::resolve_for_install_dir(root, fallback);
        }
        if let Ok(env_root) = std::env::var("MIHOYO_RUNNER_ROOT") {
            let trimmed = env_root.trim();
            if !trimmed.is_empty() {
                return Self::resolve_for_install_dir(PathBuf::from(trimmed), fallback);
            }
        }
        for candidate in [std::env::current_dir().ok(), std::env::current_exe().ok()]
            .into_iter()
            .flatten()
        {
            for anc in candidate.ancestors() {
                if Self::is_dev_repo_root(anc) {
                    return Self::from_install_and_data(anc, anc, true, false);
                }
            }
        }
        let install_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        Self::resolve_for_install_dir(install_dir, fallback)
    }

    pub fn detect_root() -> PathBuf {
        Self::resolve(None).install_dir
    }
}

pub fn load_config(paths: &ProjectPaths) -> Result<AppConfig> {
    if !paths.user_config_path.is_file() {
        if paths.default_config_path.is_file() {
            if let Some(parent) = paths.user_config_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let content = std::fs::read_to_string(&paths.default_config_path)
                .with_context(|| format!("读取默认配置失败: {}", paths.default_config_path.display()))?;
            std::fs::write(&paths.user_config_path, &content)?;
            let cfg: AppConfig = serde_yaml::from_str(&content)?;
            return Ok(cfg);
        }
        let cfg = AppConfig::default();
        save_config(paths, &cfg)?;
        return Ok(cfg);
    }

    let content = std::fs::read_to_string(&paths.user_config_path)
        .with_context(|| format!("读取用户配置失败: {}", paths.user_config_path.display()))?;
    let cfg: AppConfig = serde_yaml::from_str(&content)?;
    Ok(cfg)
}

pub fn save_config(paths: &ProjectPaths, cfg: &AppConfig) -> Result<()> {
    if let Some(parent) = paths.user_config_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let yaml = serde_yaml::to_string(cfg)?;
    std::fs::write(&paths.user_config_path, yaml)?;
    Ok(())
}

pub fn load_history(paths: &ProjectPaths) -> Vec<HistoryRecord> {
    if !paths.history_path.is_file() {
        return Vec::new();
    }
    let Ok(content) = std::fs::read_to_string(&paths.history_path) else {
        return Vec::new();
    };
    serde_json::from_str(&content).unwrap_or_default()
}

pub fn append_history(paths: &ProjectPaths, record: HistoryRecord) -> Result<()> {
    let mut records = load_history(paths);
    records.insert(0, record);
    records.truncate(200);
    if let Some(parent) = paths.history_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(&records)?;
    std::fs::write(&paths.history_path, json)?;
    Ok(())
}

pub fn today_date_str() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}
