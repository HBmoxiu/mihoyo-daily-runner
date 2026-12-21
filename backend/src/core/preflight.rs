use anyhow::Result;
use image::RgbaImage;
use serde::{Deserialize, Serialize};

use crate::config::{load_config, ProjectPaths};
use crate::core::capture::{CaptureBackend, Win32GdiCapturer};
use crate::core::win32_env::is_admin;
use crate::core::window::{WindowController, WindowRect};
use crate::games::get_game_spec;

const ASPECT_TOLERANCE: f64 = 0.04;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightSeverity {
    Blocker,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightCode {
    UacPrivilegeMismatch,
    BlackFrameDetected,
    UnsupportedAspectRatio,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightIssue {
    pub code: PreflightCode,
    pub severity: PreflightSeverity,
    pub game_id: String,
    pub display_name: String,
    pub title: String,
    pub message: String,
    pub suggestion: String,
    pub window_width: Option<i32>,
    pub window_height: Option<i32>,
    pub aspect_ratio: Option<f64>,
    pub can_relaunch_admin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightReport {
    pub can_start: bool,
    pub is_admin: bool,
    pub checked_games: Vec<String>,
    pub blockers: Vec<PreflightIssue>,
    pub warnings: Vec<PreflightIssue>,
}

/// Checks whether a captured frame is nearly solid black (typical of exclusive fullscreen GDI capture).
pub fn is_black_frame(img: &RgbaImage) -> bool {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return true;
    }

    let step_x = (w / 160).max(1);
    let step_y = (h / 90).max(1);
    let mut count = 0.0f64;
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;

    for y in (0..h).step_by(step_y as usize) {
        for x in (0..w).step_by(step_x as usize) {
            let px = img.get_pixel(x, y).0;
            let luma = 0.299 * px[0] as f64 + 0.587 * px[1] as f64 + 0.114 * px[2] as f64;
            sum += luma;
            sum_sq += luma * luma;
            count += 1.0;
        }
    }

    if count == 0.0 {
        return true;
    }
    let mean = sum / count;
    let variance = (sum_sq / count - mean * mean).max(0.0);
    mean <= 4.0 && variance <= 9.0
}

/// Checks whether a window's aspect ratio falls within 16:9 or 16:10 tolerance.
pub fn is_supported_aspect_ratio(width: i32, height: i32) -> (bool, f64) {
    if width <= 0 || height <= 0 {
        return (false, 0.0);
    }
    let ratio = width as f64 / height as f64;
    let supported =
        (ratio - 16.0 / 9.0).abs() <= ASPECT_TOLERANCE || (ratio - 16.0 / 10.0).abs() <= ASPECT_TOLERANCE;
    (supported, ratio)
}

struct IssueTarget<'a> {
    game_id: &'a str,
    display_name: &'a str,
    rect: &'a WindowRect,
}

fn make_issue(
    code: PreflightCode,
    severity: PreflightSeverity,
    target: IssueTarget<'_>,
    title: impl Into<String>,
    message: impl Into<String>,
    suggestion: impl Into<String>,
    can_relaunch_admin: bool,
) -> PreflightIssue {
    let rect = target.rect;
    let aspect_ratio =
        (rect.width > 0 && rect.height > 0).then_some(rect.width as f64 / rect.height as f64);
    PreflightIssue {
        code,
        severity,
        game_id: target.game_id.to_string(),
        display_name: target.display_name.to_string(),
        title: title.into(),
        message: message.into(),
        suggestion: suggestion.into(),
        window_width: Some(rect.width),
        window_height: Some(rect.height),
        aspect_ratio,
        can_relaunch_admin,
    }
}

/// Inspects a running game window for UAC privilege mismatch, exclusive-fullscreen black frame, and aspect ratio.
pub fn inspect_window_safety(
    game_id: &str,
    display_name: &str,
    rect: &WindowRect,
    app_is_admin: bool,
    capturer: &dyn CaptureBackend,
) -> Vec<PreflightIssue> {
    let mut issues = Vec::new();
    let target = IssueTarget {
        game_id,
        display_name,
        rect,
    };

    if !app_is_admin && rect.is_elevated {
        issues.push(make_issue(
            PreflightCode::UacPrivilegeMismatch,
            PreflightSeverity::Blocker,
            IssueTarget { ..target },
            "游戏以管理员权限运行，助手权限不足",
            format!(
                "检测到「{}」当前处于管理员（提权）状态，而日常助手为普通权限，Windows 安全隔离会拦截鼠标键盘输入与前台激活。",
                display_name
            ),
            "请点击「以管理员身份重启」提升助手权限，或改用普通权限重启游戏。",
            true,
        ));
    }

    if let Ok(img) = capturer.capture(Some(rect)) {
        if is_black_frame(&img) {
            issues.push(make_issue(
                PreflightCode::BlackFrameDetected,
                PreflightSeverity::Blocker,
                IssueTarget { ..target },
                "检测到游戏画面为纯黑（疑似独占全屏）",
                format!(
                    "对「{}」窗口采集画面返回纯黑帧，通常是因为游戏当前处于「独占全屏」模式，导致桌面采集与视觉识别失效。",
                    display_name
                ),
                "请进入游戏图形设置切换为「无边框窗口」或「窗口模式」（也可尝试在游戏内按 Alt+Enter 切换）后再重试。",
                false,
            ));
        }
    }

    let (supported, ratio) = is_supported_aspect_ratio(rect.width, rect.height);
    if !supported {
        issues.push(make_issue(
            PreflightCode::UnsupportedAspectRatio,
            PreflightSeverity::Warning,
            target,
            "当前窗口比例非 16:9 或 16:10",
            format!(
                "「{}」当前窗口分辨率为 {}×{}（宽高比 {:.2}:1），不在 16:9 / 16:10 容差范围内，可能影响部分界面按钮识别精度。",
                display_name, rect.width, rect.height, ratio
            ),
            "建议调整为 16:9（如 1920×1080、2560×1440）或 16:10（如 1920×1200、2560×1600）窗口；若需临时测试也可确认继续。",
            false,
        ));
    }

    issues
}

/// Runs preflight safety checks using injected privilege state, capturer, and window lookup.
pub fn run_preflight_with<F>(
    paths: &ProjectPaths,
    game_ids_filter: Option<&[String]>,
    app_is_admin: bool,
    capturer: &dyn CaptureBackend,
    find_window: F,
) -> Result<PreflightReport>
where
    F: Fn(&str, &[String]) -> Option<WindowRect>,
{
    let cfg = load_config(paths)?;

    let mut ordered_ids: Vec<String> = {
        let mut queue: Vec<(&String, u32)> = cfg
            .games
            .iter()
            .filter(|(gid, gcfg)| match game_ids_filter {
                Some(filter) => filter.iter().any(|x| x == *gid),
                None => gcfg.enabled,
            })
            .map(|(gid, gcfg)| (gid, gcfg.order))
            .collect();
        queue.sort_by_key(|(_, order)| *order);
        queue.into_iter().map(|(gid, _)| gid.clone()).collect()
    };

    if let Some(filter) = game_ids_filter {
        for gid in filter {
            if !ordered_ids.iter().any(|x| x == gid) {
                ordered_ids.push(gid.clone());
            }
        }
    }

    let mut checked_games = Vec::new();
    let mut blockers = Vec::new();
    let mut warnings = Vec::new();

    for game_id in ordered_ids {
        let Some(spec) = get_game_spec(paths, &game_id) else {
            continue;
        };
        checked_games.push(game_id.clone());

        if let Some(rect) = find_window(&spec.process_name, &spec.title_keywords) {
            for issue in inspect_window_safety(&game_id, &spec.display_name, &rect, app_is_admin, capturer) {
                match issue.severity {
                    PreflightSeverity::Blocker => blockers.push(issue),
                    PreflightSeverity::Warning => warnings.push(issue),
                }
            }
        }
    }

    Ok(PreflightReport {
        can_start: blockers.is_empty(),
        is_admin: app_is_admin,
        checked_games,
        blockers,
        warnings,
    })
}

/// Runs preflight safety checks against live Win32 windows and desktop capture.
pub fn run_preflight(paths: &ProjectPaths, game_ids_filter: Option<&[String]>) -> Result<PreflightReport> {
    let ctrl = WindowController;
    let capturer = Win32GdiCapturer;
    run_preflight_with(paths, game_ids_filter, is_admin(), &capturer, |proc_name, kws| {
        ctrl.find_game_window(proc_name, kws)
    })
}
