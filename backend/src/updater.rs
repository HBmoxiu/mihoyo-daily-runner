use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fs::File;
use std::io::{BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::config::ProjectPaths;
use crate::core::win32_env::to_wide_null;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const OFFICIAL_RELEASES_API_URL: &str =
    "https://api.github.com/repos/HBmoxiu/mihoyo-daily-runner/releases/latest";
pub const CURRENT_APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateCheckResult {
    pub status: String,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_name: String,
    pub release_notes: String,
    pub release_url: String,
    pub published_at: String,
    pub installer_name: Option<String>,
    pub installer_url: Option<String>,
    pub installer_size: Option<u64>,
    pub sha256_url: Option<String>,
    pub degraded: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProgressSnapshot {
    pub stage: String,
    pub current_version: String,
    pub target_version: Option<String>,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub progress: f64,
    pub message: String,
    pub verified_sha256: Option<String>,
    pub installer_path: Option<String>,
    pub error: Option<String>,
    pub last_check: Option<UpdateCheckResult>,
}

#[derive(Debug, Deserialize)]
struct GitHubReleasePayload {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    assets: Vec<GitHubAssetPayload>,
}

#[derive(Debug, Deserialize)]
struct GitHubAssetPayload {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemver {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Option<String>,
}

fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    let stripped = normalize_version_str(raw);
    let no_build = stripped.split('+').next()?.trim();
    if no_build.is_empty() {
        return None;
    }
    let (core, pre) = match no_build.split_once('-') {
        Some((c, p)) => (c, Some(p.to_string()).filter(|s| !s.is_empty())),
        None => (no_build, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let major: u64 = parts[0].parse().ok()?;
    let minor: u64 = parts[1].parse().ok()?;
    let patch: u64 = if parts.len() == 3 {
        parts[2].parse().ok()?
    } else {
        0
    };
    Some(ParsedSemver {
        major,
        minor,
        patch,
        pre,
    })
}

pub fn normalize_version_str(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
        .to_string()
}

pub fn compare_semver(a: &str, b: &str) -> Option<Ordering> {
    let pa = parse_semver(a)?;
    let pb = parse_semver(b)?;
    let core_cmp = (pa.major, pa.minor, pa.patch).cmp(&(pb.major, pb.minor, pb.patch));
    if core_cmp != Ordering::Equal {
        return Some(core_cmp);
    }
    Some(match (&pa.pre, &pb.pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(xa), Some(xb)) => xa.cmp(xb),
    })
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    compare_semver(latest, current) == Some(Ordering::Greater)
}

fn select_release_assets(
    assets: &[GitHubAssetPayload],
) -> (Option<&GitHubAssetPayload>, Option<&GitHubAssetPayload>) {
    let installer = assets
        .iter()
        .find(|a| {
            let low = a.name.to_ascii_lowercase();
            low.ends_with(".exe") && low.contains("setup")
        })
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        });

    let sha256 = installer
        .and_then(|inst| {
            let expected = format!("{}.sha256", inst.name.to_ascii_lowercase());
            assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase() == expected)
        })
        .or_else(|| {
            assets.iter().find(|a| {
                let low = a.name.to_ascii_lowercase();
                low.ends_with(".sha256")
                    || low.ends_with(".sha256.txt")
                    || low == "sha256sums"
                    || low == "sha256sums.txt"
            })
        });

    (installer, sha256)
}

fn user_agent_header() -> String {
    format!("mihoyo-daily-runner/{}", CURRENT_APP_VERSION)
}

fn fetch_url_text(url: &str, timeout_secs: u64) -> Result<String> {
    let max_time = timeout_secs.clamp(1, 30).to_string();
    let connect_timeout = timeout_secs.clamp(1, 10).to_string();
    let ua = user_agent_header();
    let out = Command::new("curl.exe")
        .args([
            "-fsSL",
            "--noproxy",
            "127.0.0.1,localhost",
            "--connect-timeout",
            &connect_timeout,
            "--max-time",
            &max_time,
            "-A",
            &ua,
            "-H",
            "Accept: application/vnd.github+json",
            url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .with_context(|| format!("调用 curl.exe 查询更新失败: {}", url))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("请求更新信息失败 ({}): {}", url, stderr.trim());
    }
    String::from_utf8(out.stdout).context("更新接口响应不是有效的 UTF-8 文本")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateApplyResult {
    pub ok: bool,
    pub launched: bool,
    pub version: String,
    pub installer_path: String,
    pub install_dir: String,
    pub message: String,
}

pub trait InstallerLauncher: Send + Sync {
    fn launch(&self, installer_path: &Path, args: &[String]) -> Result<()>;
}

pub struct ShellExecuteInstallerLauncher;

fn format_shell_execute_params(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            if let Some(val) = arg.strip_prefix("/DIR=") {
                if val.chars().any(char::is_whitespace) {
                    format!("/DIR=\"{}\"", val.replace('"', ""))
                } else {
                    arg.clone()
                }
            } else if arg.chars().any(char::is_whitespace) {
                format!("\"{}\"", arg.replace('"', "\\\""))
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl InstallerLauncher for ShellExecuteInstallerLauncher {
    fn launch(&self, installer_path: &Path, args: &[String]) -> Result<()> {
        let cwd = installer_path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| ".".to_string());
        let params_str = format_shell_execute_params(args);

        let verb = to_wide_null("open");
        let file = to_wide_null(&installer_path.to_string_lossy());
        let params = to_wide_null(&params_str);
        let dir = to_wide_null(&cwd);

        unsafe {
            let hinst = ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                PCWSTR(file.as_ptr()),
                if params_str.is_empty() {
                    PCWSTR::null()
                } else {
                    PCWSTR(params.as_ptr())
                },
                PCWSTR(dir.as_ptr()),
                SW_SHOWNORMAL,
            );
            if (hinst.0 as isize) <= 32 {
                anyhow::bail!(
                    "拉起更新安装包失败 (ShellExecuteW 返回 {:?})",
                    hinst.0
                );
            }
        }
        Ok(())
    }
}

pub fn build_installer_args(install_dir: &Path) -> Vec<String> {
    let raw = install_dir.to_string_lossy().to_string();
    let trimmed = if raw.len() > 3 {
        raw.trim_end_matches(['\\', '/']).to_string()
    } else {
        raw
    };
    vec![
        "/SILENT".to_string(),
        "/SP-".to_string(),
        "/SUPPRESSMSGBOXES".to_string(),
        "/NORESTART".to_string(),
        "/CLOSEAPPLICATIONS".to_string(),
        "/RESTARTAPPLICATIONS".to_string(),
        format!("/DIR={}", trimmed),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateDownloadResult {
    pub ok: bool,
    pub version: String,
    pub installer_name: String,
    pub installer_path: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DownloadRequest {
    #[serde(default)]
    pub release_url: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub installer_name: Option<String>,
    #[serde(default)]
    pub installer_url: Option<String>,
    #[serde(default)]
    pub installer_size: Option<u64>,
    #[serde(default)]
    pub sha256_url: Option<String>,
}

#[derive(Debug, Clone)]
pub enum UpdateActionError {
    Busy(String),
    Sha256Mismatch(String),
    Other(String),
}

impl std::fmt::Display for UpdateActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy(msg) | Self::Sha256Mismatch(msg) | Self::Other(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for UpdateActionError {}

struct Sha256 {
    state: [u32; 8],
    bit_len: u64,
    buffer: [u8; 64],
    buf_len: usize,
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            bit_len: 0,
            buffer: [0u8; 64],
            buf_len: 0,
        }
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            let j = i * 4;
            w[i] = u32::from_be_bytes([block[j], block[j + 1], block[j + 2], block[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    fn update(&mut self, data: &[u8]) {
        self.bit_len = self.bit_len.wrapping_add((data.len() as u64) * 8);
        let mut idx = 0usize;
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            let take = need.min(data.len());
            self.buffer[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            idx += take;
            if self.buf_len == 64 {
                let block = self.buffer;
                Self::compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        while idx + 64 <= data.len() {
            let block: [u8; 64] = data[idx..idx + 64].try_into().unwrap();
            Self::compress(&mut self.state, &block);
            idx += 64;
        }
        if idx < data.len() {
            let rem = data.len() - idx;
            self.buffer[..rem].copy_from_slice(&data[idx..]);
            self.buf_len = rem;
        }
    }

    fn finalize_hex(mut self) -> String {
        let total_bits = self.bit_len;
        self.buffer[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buffer[self.buf_len..64].fill(0);
            let block = self.buffer;
            Self::compress(&mut self.state, &block);
            self.buf_len = 0;
        }
        self.buffer[self.buf_len..56].fill(0);
        self.buffer[56..64].copy_from_slice(&total_bits.to_be_bytes());
        let final_block = self.buffer;
        Self::compress(&mut self.state, &final_block);

        let mut out = String::with_capacity(64);
        for word in self.state {
            out.push_str(&format!("{:08x}", word));
        }
        out
    }
}

pub fn compute_file_sha256(path: &Path) -> Result<String> {
    let file = File::open(path).with_context(|| format!("打开待校验文件失败: {}", path.display()))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

fn is_hex_64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn parse_sha256_text(content: &str, expected_filename: Option<&str>) -> Result<String> {
    let mut entries: Vec<(String, Option<String>)> = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("sha256:") {
            let tok = rest.trim();
            if is_hex_64(tok) {
                entries.push((tok.to_ascii_lowercase(), None));
                continue;
            }
        }
        if let Some((lhs, rhs)) = line.split_once('=') {
            let candidate = rhs.trim();
            if is_hex_64(candidate) {
                let fname = lhs
                    .split('(')
                    .nth(1)
                    .and_then(|s| s.split(')').next())
                    .map(|s| s.trim().to_string());
                entries.push((candidate.to_ascii_lowercase(), fname));
                continue;
            }
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let first = parts.next().unwrap_or("").trim();
        if is_hex_64(first) {
            let fname = parts
                .next()
                .map(|s| s.trim().trim_start_matches('*').to_string())
                .filter(|s| !s.is_empty());
            entries.push((first.to_ascii_lowercase(), fname));
        }
    }

    if entries.is_empty() {
        anyhow::bail!("SHA256 校验文件格式无效：未找到 64 位十六进制摘要");
    }
    if entries.len() == 1 {
        return Ok(entries.remove(0).0);
    }
    if let Some(expected) = expected_filename {
        let expected_base = Path::new(expected)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(expected);
        for (hash, fname_opt) in &entries {
            if let Some(fname) = fname_opt {
                let candidate_base = Path::new(fname)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(fname);
                if candidate_base.eq_ignore_ascii_case(expected_base) {
                    return Ok(hash.clone());
                }
            }
        }
    }
    anyhow::bail!("SHA256 校验文件包含多条记录，但未匹配到安装包文件名");
}

struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, AtomicOrdering::SeqCst);
    }
}

struct FileCleanupGuard {
    path: PathBuf,
    armed: bool,
}

impl FileCleanupGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for FileCleanupGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn sanitize_installer_filename(raw: Option<&str>) -> Result<String> {
    let name = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("MihoyoDailyRunner-Setup.exe");
    if name.contains('/') || name.contains('\\') || name.contains("..") || name.contains(':') {
        anyhow::bail!("非法的安装包文件名: {}", name);
    }
    Ok(name.to_string())
}

fn unique_stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
struct VerifiedUpdate {
    version: String,
    installer_path: PathBuf,
    sha256: String,
}

struct UpdateInner {
    snapshot: UpdateProgressSnapshot,
    verified: Option<VerifiedUpdate>,
}

pub struct UpdateManager {
    paths: ProjectPaths,
    staging_dir: PathBuf,
    launcher: Arc<dyn InstallerLauncher>,
    state: Mutex<UpdateInner>,
    busy: AtomicBool,
}

impl UpdateManager {
    pub fn new(paths: ProjectPaths) -> Self {
        let staging_dir = std::env::temp_dir()
            .join("MihoyoDailyRunner")
            .join("updates");
        Self::with_staging(paths, staging_dir)
    }

    pub fn with_staging(paths: ProjectPaths, staging_dir: impl AsRef<Path>) -> Self {
        Self::with_staging_and_launcher(
            paths,
            staging_dir,
            Arc::new(ShellExecuteInstallerLauncher),
        )
    }

    pub fn with_staging_and_launcher(
        paths: ProjectPaths,
        staging_dir: impl AsRef<Path>,
        launcher: Arc<dyn InstallerLauncher>,
    ) -> Self {
        Self {
            paths,
            staging_dir: staging_dir.as_ref().to_path_buf(),
            launcher,
            state: Mutex::new(UpdateInner {
                snapshot: UpdateProgressSnapshot {
                    stage: "idle".to_string(),
                    current_version: CURRENT_APP_VERSION.to_string(),
                    target_version: None,
                    downloaded_bytes: 0,
                    total_bytes: None,
                    progress: 0.0,
                    message: "尚未检查更新".to_string(),
                    verified_sha256: None,
                    installer_path: None,
                    error: None,
                    last_check: None,
                },
                verified: None,
            }),
            busy: AtomicBool::new(false),
        }
    }

    pub fn snapshot(&self) -> UpdateProgressSnapshot {
        self.state.lock().unwrap().snapshot.clone()
    }

    /// Checks GitHub Releases metadata and degrades silently when network/upstream fails.
    pub fn check_for_update(
        &self,
        release_url_override: Option<&str>,
        timeout_secs: Option<u64>,
    ) -> UpdateCheckResult {
        let url = release_url_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(OFFICIAL_RELEASES_API_URL);
        let timeout = timeout_secs.unwrap_or(8).clamp(1, 30);

        let result = match Self::fetch_and_parse_release(url, timeout) {
            Ok(res) => res,
            Err(err) => UpdateCheckResult {
                status: "degraded".to_string(),
                current_version: CURRENT_APP_VERSION.to_string(),
                latest_version: None,
                update_available: false,
                release_name: String::new(),
                release_notes: String::new(),
                release_url: String::new(),
                published_at: String::new(),
                installer_name: None,
                installer_url: None,
                installer_size: None,
                sha256_url: None,
                degraded: true,
                error: Some(err.to_string()),
            },
        };

        let mut inner = self.state.lock().unwrap();
        inner.snapshot.last_check = Some(result.clone());
        if !matches!(
            inner.snapshot.stage.as_str(),
            "downloading" | "verifying" | "applying"
        ) {
            inner.snapshot.target_version = result.latest_version.clone();
            inner.snapshot.message = match result.status.as_str() {
                "update_available" => format!(
                    "发现新版本 v{}（当前 v{}）",
                    result.latest_version.as_deref().unwrap_or(""),
                    result.current_version
                ),
                "up_to_date" => format!("当前已是最新版本 v{}", result.current_version),
                _ => "检查更新失败，已静默降级".to_string(),
            };
        }
        result
    }

    fn fetch_and_parse_release(url: &str, timeout_secs: u64) -> Result<UpdateCheckResult> {
        let raw = fetch_url_text(url, timeout_secs)?;
        let payload: GitHubReleasePayload =
            serde_json::from_str(&raw).context("解析 GitHub Release 元数据 JSON 失败")?;
        let latest = normalize_version_str(&payload.tag_name);
        if parse_semver(&latest).is_none() {
            anyhow::bail!("GitHub Release tag_name 不是有效的版本号: '{}'", payload.tag_name);
        }
        let update_available = is_newer_version(CURRENT_APP_VERSION, &latest);
        let (installer, sha256) = select_release_assets(&payload.assets);

        Ok(UpdateCheckResult {
            status: if update_available {
                "update_available".to_string()
            } else {
                "up_to_date".to_string()
            },
            current_version: CURRENT_APP_VERSION.to_string(),
            latest_version: Some(latest),
            update_available,
            release_name: payload.name,
            release_notes: payload.body,
            release_url: payload.html_url,
            published_at: payload.published_at,
            installer_name: installer.map(|a| a.name.clone()),
            installer_url: installer.map(|a| a.browser_download_url.clone()),
            installer_size: installer.map(|a| a.size),
            sha256_url: sha256.map(|a| a.browser_download_url.clone()),
            degraded: false,
            error: None,
        })
    }

    fn set_failed(&self, msg: &str) {
        let mut inner = self.state.lock().unwrap();
        inner.snapshot.stage = "failed".to_string();
        inner.snapshot.error = Some(msg.to_string());
        inner.snapshot.message = msg.to_string();
        inner.snapshot.verified_sha256 = None;
        inner.snapshot.installer_path = None;
        inner.verified = None;
    }

    fn fail_other(&self, msg: impl Into<String>) -> UpdateActionError {
        let msg = msg.into();
        self.set_failed(&msg);
        UpdateActionError::Other(msg)
    }

    fn try_acquire_busy(
        &self,
        busy_msg: &str,
    ) -> std::result::Result<BusyGuard<'_>, UpdateActionError> {
        if self
            .busy
            .compare_exchange(false, true, AtomicOrdering::SeqCst, AtomicOrdering::SeqCst)
            .is_err()
        {
            return Err(UpdateActionError::Busy(busy_msg.to_string()));
        }
        Ok(BusyGuard(&self.busy))
    }

    pub fn download_and_verify(
        &self,
        req: DownloadRequest,
    ) -> std::result::Result<UpdateDownloadResult, UpdateActionError> {
        let _busy_guard = self.try_acquire_busy("正在执行更新下载或校验，请稍候")?;

        let check = if let Some(ref rel_url) = req.release_url {
            let trimmed = rel_url.trim();
            if !trimmed.is_empty() {
                Some(self.check_for_update(Some(trimmed), None))
            } else {
                self.state.lock().unwrap().snapshot.last_check.clone()
            }
        } else {
            let cached = self.state.lock().unwrap().snapshot.last_check.clone();
            match cached {
                Some(c) if !c.degraded && c.installer_url.is_some() => Some(c),
                _ if req.installer_url.is_none() => Some(self.check_for_update(None, None)),
                other => other,
            }
        };

        let installer_url = req
            .installer_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| check.as_ref().and_then(|c| c.installer_url.clone()))
            .ok_or_else(|| {
                let msg = check
                    .as_ref()
                    .and_then(|c| c.error.as_deref())
                    .map(|e| format!("未获取到可用安装包下载链接: {}", e))
                    .unwrap_or_else(|| "Release 中未包含可下载的 Windows 安装包 (.exe)".to_string());
                self.fail_other(msg)
            })?;

        let sha256_url = req
            .sha256_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| check.as_ref().and_then(|c| c.sha256_url.clone()))
            .ok_or_else(|| {
                self.fail_other(
                    "Release 中缺少对应的 .sha256 校验文件，已拒绝下载未签名校验的安装包",
                )
            })?;

        let version = req
            .version
            .as_deref()
            .map(normalize_version_str)
            .filter(|s| !s.is_empty())
            .or_else(|| check.as_ref().and_then(|c| c.latest_version.clone()))
            .unwrap_or_else(|| "latest".to_string());

        let installer_name = sanitize_installer_filename(
            req.installer_name
                .as_deref()
                .or_else(|| check.as_ref().and_then(|c| c.installer_name.as_deref())),
        )
        .map_err(|e| self.fail_other(e.to_string()))?;

        let total_bytes = req
            .installer_size
            .or_else(|| check.as_ref().and_then(|c| c.installer_size))
            .filter(|&sz| sz > 0);

        std::fs::create_dir_all(&self.staging_dir)
            .map_err(|e| self.fail_other(format!("创建更新临时目录失败: {}", e)))?;

        let part_path = self.staging_dir.join(format!(
            "{}.{}.{}.part",
            installer_name,
            std::process::id(),
            unique_stamp()
        ));
        let final_path = self.staging_dir.join(&installer_name);
        let mut part_guard = FileCleanupGuard::new(part_path.clone());

        {
            let mut inner = self.state.lock().unwrap();
            inner.verified = None;
            inner.snapshot.stage = "downloading".to_string();
            inner.snapshot.target_version = Some(version.clone());
            inner.snapshot.downloaded_bytes = 0;
            inner.snapshot.total_bytes = total_bytes;
            inner.snapshot.progress = 0.0;
            inner.snapshot.verified_sha256 = None;
            inner.snapshot.installer_path = None;
            inner.snapshot.error = None;
            inner.snapshot.message = format!("正在下载安装包 {}...", installer_name);
        }

        let ua = user_agent_header();
        let mut child = Command::new("curl.exe")
            .args([
                "-fsSL",
                "--noproxy",
                "127.0.0.1,localhost",
                "--connect-timeout",
                "15",
                "--max-time",
                "600",
                "-A",
                &ua,
                "-o",
            ])
            .arg(&part_path)
            .arg(&installer_url)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| self.fail_other(format!("启动 curl.exe 下载安装包失败: {}", e)))?;

        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        let mut stderr_buf = String::new();
                        if let Some(mut err_stream) = child.stderr.take() {
                            let _ = err_stream.read_to_string(&mut stderr_buf);
                        }
                        return Err(self.fail_other(format!(
                            "下载安装包失败: {}",
                            stderr_buf.trim()
                        )));
                    }
                    break;
                }
                Ok(None) => {
                    let downloaded = std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
                    let mut inner = self.state.lock().unwrap();
                    inner.snapshot.downloaded_bytes = downloaded;
                    if let Some(total) = total_bytes {
                        inner.snapshot.progress =
                            (downloaded as f64 / total as f64).clamp(0.0, 0.99);
                    }
                    drop(inner);
                    std::thread::sleep(Duration::from_millis(150));
                }
                Err(e) => {
                    return Err(self.fail_other(format!("轮询下载进程状态失败: {}", e)));
                }
            }
        }

        let actual_bytes = std::fs::metadata(&part_path)
            .map(|m| m.len())
            .unwrap_or(0);
        {
            let mut inner = self.state.lock().unwrap();
            inner.snapshot.stage = "verifying".to_string();
            inner.snapshot.downloaded_bytes = actual_bytes;
            inner.snapshot.total_bytes = Some(total_bytes.unwrap_or(actual_bytes));
            inner.snapshot.progress = 0.99;
            inner.snapshot.message = "正在核对 SHA256 校验值...".to_string();
        }

        let sha_raw = fetch_url_text(&sha256_url, 20)
            .map_err(|e| self.fail_other(format!("下载 SHA256 校验文件失败: {}", e)))?;
        let expected_sha = parse_sha256_text(&sha_raw, Some(&installer_name))
            .map_err(|e| self.fail_other(e.to_string()))?;
        let actual_sha = compute_file_sha256(&part_path)
            .map_err(|e| self.fail_other(format!("计算安装包 SHA256 失败: {}", e)))?;

        if !actual_sha.eq_ignore_ascii_case(&expected_sha) {
            drop(part_guard);
            let msg = format!(
                "SHA256 校验不通过，已立即删除损坏的临时安装包（期望 {}...，实际 {}...）",
                &expected_sha[..12],
                &actual_sha[..12]
            );
            self.set_failed(&msg);
            return Err(UpdateActionError::Sha256Mismatch(msg));
        }

        if final_path.exists() {
            std::fs::remove_file(&final_path)
                .map_err(|e| self.fail_other(format!("清理旧安装包临时文件失败: {}", e)))?;
        }
        std::fs::rename(&part_path, &final_path)
            .map_err(|e| self.fail_other(format!("保存已校验安装包失败: {}", e)))?;
        part_guard.disarm();

        let final_str = final_path.to_string_lossy().to_string();
        {
            let mut inner = self.state.lock().unwrap();
            inner.snapshot.stage = "ready".to_string();
            inner.snapshot.progress = 1.0;
            inner.snapshot.downloaded_bytes = actual_bytes;
            inner.snapshot.total_bytes = Some(actual_bytes);
            inner.snapshot.verified_sha256 = Some(actual_sha.clone());
            inner.snapshot.installer_path = Some(final_str.clone());
            inner.snapshot.error = None;
            inner.snapshot.message = format!(
                "安装包校验通过 (SHA256: {}...)，准备就绪",
                &actual_sha[..12]
            );
            inner.verified = Some(VerifiedUpdate {
                version: version.clone(),
                installer_path: final_path,
                sha256: actual_sha.clone(),
            });
        }

        Ok(UpdateDownloadResult {
            ok: true,
            version,
            installer_name,
            installer_path: final_str,
            sha256: actual_sha,
            bytes: actual_bytes,
        })
    }

    /// Re-verifies the staged installer's SHA256 (TOCTOU guard) and launches it targeting `install_dir`.
    pub fn apply_verified_update(&self) -> std::result::Result<UpdateApplyResult, UpdateActionError> {
        let _busy_guard = self.try_acquire_busy("正在执行更新下载或安装，请稍候")?;

        let verified = {
            let inner = self.state.lock().unwrap();
            inner.verified.clone()
        }
        .ok_or_else(|| {
            UpdateActionError::Other("尚未下载并校验通过更新安装包，请先下载更新".to_string())
        })?;

        if !verified.installer_path.is_file() {
            return Err(self.fail_other(format!(
                "已校验的安装包不存在，请重新下载: {}",
                verified.installer_path.display()
            )));
        }

        let current_sha = compute_file_sha256(&verified.installer_path)
            .map_err(|e| self.fail_other(format!("启动安装前复核安装包 SHA256 失败: {}", e)))?;

        if !current_sha.eq_ignore_ascii_case(&verified.sha256) {
            let _ = std::fs::remove_file(&verified.installer_path);
            let msg = format!(
                "安装前 SHA256 复核不通过，已删除被修改的临时安装包（期望 {}...，实际 {}...）",
                &verified.sha256[..12],
                &current_sha[..12]
            );
            self.set_failed(&msg);
            return Err(UpdateActionError::Sha256Mismatch(msg));
        }

        let args = build_installer_args(&self.paths.install_dir);
        {
            let mut inner = self.state.lock().unwrap();
            inner.snapshot.stage = "applying".to_string();
            inner.snapshot.error = None;
            inner.snapshot.message = "正在启动安装向导覆盖升级，旧进程即将退出...".to_string();
        }

        self.launcher
            .launch(&verified.installer_path, &args)
            .map_err(|e| self.fail_other(e.to_string()))?;

        Ok(UpdateApplyResult {
            ok: true,
            launched: true,
            version: verified.version,
            installer_path: verified.installer_path.to_string_lossy().to_string(),
            install_dir: self.paths.install_dir.to_string_lossy().to_string(),
            message: "已启动安装程序覆盖升级当前目录，应用即将退出并自动重启新版本".to_string(),
        })
    }
}
