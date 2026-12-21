use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::{load_config, save_config, AppConfig, GameConfig, ProjectPaths};
use crate::core::engine::WorkflowDefinition;
use crate::core::win32_env::discover_game_paths;
use crate::games::{GameSpec, RecommendedTemplate};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const ALLOWED_MODULE_EXTENSIONS: &[&str] =
    &["yaml", "yml", "json", "md", "txt", "png", "jpg", "jpeg"];

fn default_workflow_file() -> String {
    "workflow.yaml".to_string()
}

fn default_version() -> String {
    "1.0.0".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleManifest {
    pub id: String,
    pub name: String,
    pub display_name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub process_name: String,
    #[serde(default)]
    pub title_keywords: Vec<String>,
    #[serde(default)]
    pub discovery_subdirs: Vec<String>,
    #[serde(default)]
    pub registry_dir_hints: Vec<String>,
    #[serde(default = "default_workflow_file")]
    pub workflow_file: String,
    #[serde(default)]
    pub recommended_templates: Vec<RecommendedTemplate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledModuleInfo {
    #[serde(flatten)]
    pub manifest: ModuleManifest,
    pub tasks_count: usize,
    pub templates_ready: usize,
    pub templates_total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryModuleItem {
    pub id: String,
    pub name: String,
    pub display_name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub process_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub tasks_preview: Vec<String>,
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryIndex {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub registry_name: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub modules: Vec<RegistryModuleItem>,
}

fn default_schema_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogModuleView {
    #[serde(flatten)]
    pub item: RegistryModuleItem,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub update_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogResponse {
    pub registry_name: String,
    pub registry_url: String,
    pub updated_at: String,
    pub modules: Vec<CatalogModuleView>,
}

pub fn validate_module_id(id: &str) -> Result<()> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if !valid {
        anyhow::bail!("非法的组件 ID '{}': 仅允许 1~64 位小写字母、数字、'-' 或 '_'", id);
    }
    Ok(())
}

pub fn list_installed_manifests(paths: &ProjectPaths) -> Vec<ModuleManifest> {
    if !paths.modules_dir.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(&paths.modules_dir) else {
        return Vec::new();
    };

    let mut manifests = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(folder_name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if folder_name.starts_with('.') {
            continue;
        }
        let manifest_path = dir.join("module.yaml");
        if !manifest_path.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(manifest) = serde_yaml::from_str::<ModuleManifest>(&raw) else {
            continue;
        };
        if validate_module_id(&manifest.id).is_ok() && manifest.id == folder_name {
            manifests.push(manifest);
        }
    }
    manifests.sort_by(|a, b| a.id.cmp(&b.id));
    manifests
}

pub fn get_installed_manifest(paths: &ProjectPaths, game_id: &str) -> Option<ModuleManifest> {
    if validate_module_id(game_id).is_err() {
        return None;
    }
    let manifest_path = paths.modules_dir.join(game_id).join("module.yaml");
    let raw = std::fs::read_to_string(manifest_path).ok()?;
    let manifest: ModuleManifest = serde_yaml::from_str(&raw).ok()?;
    if manifest.id == game_id {
        Some(manifest)
    } else {
        None
    }
}

pub fn list_installed_modules_info(paths: &ProjectPaths) -> Vec<InstalledModuleInfo> {
    list_installed_manifests(paths)
        .into_iter()
        .map(|manifest| {
            let wf_path = paths
                .modules_dir
                .join(&manifest.id)
                .join(&manifest.workflow_file);
            let tasks_count = std::fs::read_to_string(&wf_path)
                .ok()
                .and_then(|s| serde_yaml::from_str::<WorkflowDefinition>(&s).ok())
                .map(|w| w.tasks.len())
                .unwrap_or(0);
            let templates_total = manifest.recommended_templates.len();
            let templates_ready = manifest
                .recommended_templates
                .iter()
                .filter(|t| paths.templates_dir.join(&t.relative_path).is_file())
                .count();
            InstalledModuleInfo {
                manifest,
                tasks_count,
                templates_ready,
                templates_total,
            }
        })
        .collect()
}

fn is_http_url(s: &str) -> bool {
    let lower = s.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn run_curl(extra_args: &[&std::ffi::OsStr], action_desc: &str, url: &str) -> Result<Vec<u8>> {
    let out = Command::new("curl.exe")
        .args(["-fsSL", "--noproxy", "127.0.0.1,localhost"])
        .args(extra_args)
        .arg(url)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .with_context(|| format!("调用 curl.exe {}失败: {}", action_desc, url))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("{}失败 ({}): {}", action_desc, url, stderr.trim());
    }
    Ok(out.stdout)
}

fn run_curl_text(url: &str) -> Result<String> {
    let stdout = run_curl(
        &["--max-time".as_ref(), "20".as_ref()],
        "获取远程组件源",
        url,
    )?;
    String::from_utf8(stdout).context("远程组件源响应不是有效的 UTF-8 文本")
}

fn run_curl_download(url: &str, dest_zip: &Path) -> Result<()> {
    run_curl(
        &["--max-time".as_ref(), "60".as_ref(), "-o".as_ref(), dest_zip.as_os_str()],
        "下载组件包",
        url,
    )?;
    Ok(())
}

fn effective_registry_url(paths: &ProjectPaths, override_url: Option<&str>) -> String {
    if let Some(u) = override_url {
        let trimmed = u.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(cfg) = load_config(paths) {
        let trimmed = cfg.registry_url.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    crate::config::OFFICIAL_REGISTRY_URL.to_string()
}

pub fn load_registry_index(
    paths: &ProjectPaths,
    registry_url_override: Option<&str>,
) -> Result<(String, RegistryIndex)> {
    let target = effective_registry_url(paths, registry_url_override);
    let raw = if target.eq_ignore_ascii_case("local") {
        let index_path = paths.registry_dir.join("index.json");
        std::fs::read_to_string(&index_path)
            .with_context(|| format!("读取预设本地组件源索引失败: {}", index_path.display()))?
    } else if is_http_url(&target) {
        run_curl_text(&target)?
    } else {
        let p = PathBuf::from(&target);
        let file_path = if p.is_dir() { p.join("index.json") } else { p };
        std::fs::read_to_string(&file_path)
            .with_context(|| format!("读取本地组件源索引失败: {}", file_path.display()))?
    };

    let idx: RegistryIndex = serde_json::from_str(&raw).context("解析组件源 index.json 失败")?;
    Ok((target, idx))
}

pub fn get_catalog(
    paths: &ProjectPaths,
    registry_url_override: Option<&str>,
) -> Result<CatalogResponse> {
    let (used_url, idx) = load_registry_index(paths, registry_url_override)?;
    let installed_map: HashMap<String, ModuleManifest> = list_installed_manifests(paths)
        .into_iter()
        .map(|m| (m.id.clone(), m))
        .collect();

    let modules = idx
        .modules
        .into_iter()
        .map(|item| {
            let inst = installed_map.get(&item.id);
            let installed = inst.is_some();
            let installed_version = inst.map(|m| m.version.clone());
            let update_available = inst
                .map(|m| m.version != item.version)
                .unwrap_or(false);
            CatalogModuleView {
                item,
                installed,
                installed_version,
                update_available,
            }
        })
        .collect();

    Ok(CatalogResponse {
        registry_name: idx.registry_name,
        registry_url: used_url,
        updated_at: idx.updated_at,
        modules,
    })
}

fn validate_relative_safe_path(entry: &str) -> Result<()> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        anyhow::bail!("组件包包含空的路径条目");
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        anyhow::bail!("压缩包包含不安全的绝对路径条目: {}", entry);
    }
    for seg in normalized.split('/') {
        if seg == ".." {
            anyhow::bail!("压缩包包含不安全的上级路径条目: {}", entry);
        }
    }
    Ok(())
}

fn validate_allowed_file_extension(entry_display: &str) -> Result<()> {
    let normalized = entry_display.trim().replace('\\', "/");
    let file_name = Path::new(&normalized)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let ext_ok = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ALLOWED_MODULE_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        });
    if !ext_ok {
        anyhow::bail!(
            "组件包包含不允许的文件 '{}'：仅允许声明式配置（.yaml/.yml/.json/.md/.txt）与静态图片（.png/.jpg/.jpeg），禁止包含任何可执行程序或脚本",
            entry_display
        );
    }
    Ok(())
}

fn validate_extracted_tree(root: &Path, current: &Path) -> Result<()> {
    for entry in std::fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let rel_display = rel.to_string_lossy().replace('\\', "/");
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            anyhow::bail!("组件包包含不安全的符号链接条目: {}", rel_display);
        }
        if meta.is_dir() {
            validate_extracted_tree(root, &path)?;
        } else if meta.is_file() {
            validate_allowed_file_extension(&rel_display)?;
        } else {
            anyhow::bail!("组件包包含不支持的文件类型: {}", rel_display);
        }
    }
    Ok(())
}

fn validate_zip_entries(zip_path: &Path) -> Result<()> {
    let out = Command::new("tar.exe")
        .arg("-tf")
        .arg(zip_path)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .with_context(|| format!("无法读取压缩包内容: {}", zip_path.display()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("校验压缩包失败: {}", stderr.trim());
    }
    let listing = String::from_utf8_lossy(&out.stdout);
    let mut has_any = false;
    for raw_line in listing.lines() {
        let entry = raw_line.trim();
        if entry.is_empty() {
            continue;
        }
        has_any = true;
        validate_relative_safe_path(entry)?;
        let normalized = entry.replace('\\', "/");
        if !normalized.ends_with('/') {
            validate_allowed_file_extension(entry)?;
        }
    }
    if !has_any {
        anyhow::bail!("组件压缩包为空");
    }
    Ok(())
}

fn locate_package_root(staging_dir: &Path) -> Result<PathBuf> {
    if staging_dir.join("module.yaml").is_file() {
        return Ok(staging_dir.to_path_buf());
    }
    let mut subdirs = Vec::new();
    for entry in std::fs::read_dir(staging_dir)? {
        let p = entry?.path();
        if p.is_dir() {
            subdirs.push(p);
        }
    }
    if subdirs.len() == 1 && subdirs[0].join("module.yaml").is_file() {
        return Ok(subdirs.remove(0));
    }
    anyhow::bail!("组件包中缺少有效的 module.yaml 清单文件")
}

fn copy_dir_recursive(src: &Path, dst: &Path, overwrite: bool) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path, overwrite)?;
        } else if overwrite || !dst_path.exists() {
            std::fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

fn register_module_in_config(
    paths: &ProjectPaths,
    manifest: &ModuleManifest,
    wf: &WorkflowDefinition,
) -> Result<()> {
    let mut cfg = load_config(paths).unwrap_or_else(|_| AppConfig::default());
    let spec = GameSpec::from(manifest.clone());
    let discovered = discover_game_paths(&[spec]);
    let auto_exe = discovered.get(&manifest.id).cloned().unwrap_or_default();

    let default_tasks: Vec<String> = wf
        .tasks
        .iter()
        .filter(|t| t.default_enabled)
        .map(|t| t.id.clone())
        .collect();

    if let Some(existing) = cfg.games.get_mut(&manifest.id) {
        if existing.exe_path.trim().is_empty() && !auto_exe.is_empty() {
            existing.exe_path = auto_exe;
        }
        if existing.enabled_tasks.is_empty() {
            existing.enabled_tasks = default_tasks;
        }
    } else {
        let next_order = cfg.games.values().map(|g| g.order).max().unwrap_or(0) + 1;
        cfg.games.insert(
            manifest.id.clone(),
            GameConfig {
                enabled: true,
                order: next_order,
                exe_path: auto_exe,
                close_after_done: true,
                enabled_tasks: default_tasks,
            },
        );
    }

    save_config(paths, &cfg)?;
    Ok(())
}

struct DirCleanupGuard(PathBuf);

impl Drop for DirCleanupGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct FileCleanupGuard(PathBuf);

impl Drop for FileCleanupGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn unique_stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

pub fn install_from_zip(paths: &ProjectPaths, zip_path: &Path) -> Result<ModuleManifest> {
    if !zip_path.is_file() {
        anyhow::bail!("找不到组件包文件: {}", zip_path.display());
    }
    validate_zip_entries(zip_path)?;

    std::fs::create_dir_all(&paths.modules_dir)?;
    let staging_dir = paths
        .modules_dir
        .join(format!(".staging_{}_{}", std::process::id(), unique_stamp()));
    std::fs::create_dir_all(&staging_dir)?;
    let _cleanup = DirCleanupGuard(staging_dir.clone());

    let out = Command::new("tar.exe")
        .arg("-xf")
        .arg(zip_path)
        .arg("-C")
        .arg(&staging_dir)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .with_context(|| format!("解压组件包失败: {}", zip_path.display()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("解压组件包失败: {}", stderr.trim());
    }
    validate_extracted_tree(&staging_dir, &staging_dir)?;

    let pkg_root = locate_package_root(&staging_dir)?;
    let manifest_raw = std::fs::read_to_string(pkg_root.join("module.yaml"))
        .context("读取组件 module.yaml 失败")?;
    let manifest: ModuleManifest =
        serde_yaml::from_str(&manifest_raw).context("解析组件 module.yaml 失败")?;
    validate_module_id(&manifest.id)?;
    validate_relative_safe_path(&manifest.workflow_file)?;
    validate_allowed_file_extension(&manifest.workflow_file)?;

    let wf_path = pkg_root.join(&manifest.workflow_file);
    if !wf_path.is_file() {
        anyhow::bail!("组件包缺少工作流文件: {}", manifest.workflow_file);
    }
    let wf_raw = std::fs::read_to_string(&wf_path).context("读取组件工作流文件失败")?;
    let wf: WorkflowDefinition =
        serde_yaml::from_str(&wf_raw).context("解析组件工作流 YAML 失败")?;
    if wf.game_id != manifest.id {
        anyhow::bail!(
            "工作流 game_id ('{}') 与组件 id ('{}') 不一致",
            wf.game_id,
            manifest.id
        );
    }
    if wf.tasks.is_empty() {
        anyhow::bail!("组件工作流中没有任何任务定义");
    }

    let pkg_templates = pkg_root.join("templates");
    if pkg_templates.is_dir() {
        copy_dir_recursive(&pkg_templates, &paths.templates_dir, false)?;
    }

    let target_dir = paths.modules_dir.join(&manifest.id);
    if target_dir.exists() {
        std::fs::remove_dir_all(&target_dir)?;
    }
    copy_dir_recursive(&pkg_root, &target_dir, true)?;

    register_module_in_config(paths, &manifest, &wf)?;
    Ok(manifest)
}

fn resolve_download_source(
    paths: &ProjectPaths,
    registry_used: &str,
    download_url: &str,
) -> String {
    let dl = download_url.trim();
    if is_http_url(dl) {
        return dl.to_string();
    }
    if is_http_url(registry_used) {
        let clean_registry = registry_used
            .split(['?', '#'])
            .next()
            .unwrap_or(registry_used);
        let base = clean_registry
            .rsplit_once('/')
            .map(|(head, _)| head)
            .unwrap_or(clean_registry);
        return format!("{}/{}", base.trim_end_matches('/'), dl.trim_start_matches('/'));
    }
    if registry_used.eq_ignore_ascii_case("local") {
        return paths.registry_dir.join(dl).to_string_lossy().to_string();
    }
    let reg_path = Path::new(registry_used);
    let base_dir = if reg_path.is_dir() {
        reg_path
    } else {
        reg_path.parent().unwrap_or(&paths.registry_dir)
    };
    base_dir.join(dl).to_string_lossy().to_string()
}

pub fn install_from_catalog(
    paths: &ProjectPaths,
    module_id: &str,
    registry_url_override: Option<&str>,
) -> Result<ModuleManifest> {
    validate_module_id(module_id)?;
    let (used_url, idx) = load_registry_index(paths, registry_url_override)?;
    let item = idx
        .modules
        .into_iter()
        .find(|m| m.id == module_id)
        .with_context(|| format!("组件源中未找到组件 '{}'", module_id))?;

    let resolved = resolve_download_source(paths, &used_url, &item.download_url);
    import_module_source(paths, &resolved)
}

pub fn import_module_source(paths: &ProjectPaths, source: &str) -> Result<ModuleManifest> {
    let trimmed = source.trim().trim_matches('"');
    if trimmed.is_empty() {
        anyhow::bail!("组件包路径或下载链接不能为空");
    }
    if is_http_url(trimmed) {
        std::fs::create_dir_all(&paths.modules_dir)?;
        let tmp_zip = paths
            .modules_dir
            .join(format!(".download_{}_{}.zip", std::process::id(), unique_stamp()));
        let _cleanup = FileCleanupGuard(tmp_zip.clone());
        run_curl_download(trimmed, &tmp_zip)?;
        return install_from_zip(paths, &tmp_zip);
    }

    let p = Path::new(trimmed);
    install_from_zip(paths, p)
}

pub fn uninstall_module(
    paths: &ProjectPaths,
    module_id: &str,
    remove_templates: bool,
) -> Result<AppConfig> {
    validate_module_id(module_id)?;
    let mod_dir = paths.modules_dir.join(module_id);
    if mod_dir.exists() {
        std::fs::remove_dir_all(&mod_dir)
            .with_context(|| format!("删除组件目录失败: {}", mod_dir.display()))?;
    }
    if remove_templates {
        let tpl_dir = paths.templates_dir.join(module_id);
        if tpl_dir.exists() {
            std::fs::remove_dir_all(&tpl_dir)
                .with_context(|| format!("删除组件模板目录失败: {}", tpl_dir.display()))?;
        }
    }

    let mut cfg = load_config(paths).unwrap_or_else(|_| AppConfig::default());
    cfg.games.remove(module_id);
    save_config(paths, &cfg)?;
    Ok(cfg)
}

pub fn merge_missing_games_defaults(_games: &mut BTreeMap<String, GameConfig>) {
    // 保留空实现占位说明：游戏配置随组件安装动态注册
}
