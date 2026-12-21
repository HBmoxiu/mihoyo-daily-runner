use anyhow::Result;
use chrono::Local;
use image::RgbaImage;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::DiagnosticsConfig;
use crate::core::engine::WorkflowStep;
use crate::core::vision::{OcrItem, VisionEngine};
use crate::core::win32_env::{current_dpi_awareness_mode, get_dpi_info};
use crate::core::window::WindowRect;

static REPORT_SEQ: AtomicU64 = AtomicU64::new(0);

/// Inputs required to emit a dual-track diagnostic report for a failed workflow step.
pub struct DiagnosticInput<'a> {
    pub diagnostics_dir: &'a Path,
    pub config: &'a DiagnosticsConfig,
    pub game_id: &'a str,
    pub game_display_name: &'a str,
    pub module_version: &'a str,
    pub task_id: &'a str,
    pub task_name: &'a str,
    pub step: Option<&'a WorkflowStep>,
    pub error_message: &'a str,
    pub dry_run: bool,
    pub window_rect: Option<&'a WindowRect>,
    pub app_is_admin: bool,
    pub ocr_min_score: f64,
    pub template_threshold: f64,
    pub frame: Option<&'a RgbaImage>,
    pub vision: &'a VisionEngine,
}

/// Paths of the files created by [`write_diagnostic_report`].
#[derive(Debug, Clone)]
pub struct DiagnosticArtifacts {
    pub text_report_path: PathBuf,
    pub screenshot_path: Option<PathBuf>,
}

pub(crate) fn display_file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

fn sanitize_game_id(game_id: &str) -> String {
    let cleaned: String = game_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if cleaned.is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

fn format_roi(roi: Option<[f64; 4]>) -> String {
    match roi {
        Some([x1, y1, x2, y2]) => format!("[{x1:.3}, {y1:.3}, {x2:.3}, {y2:.3}]"),
        None => "全屏 (无 ROI)".to_string(),
    }
}

fn format_expected_targets(
    step: Option<&WorkflowStep>,
    ocr_min_score: f64,
    template_threshold: f64,
) -> String {
    let Some(s) = step else {
        return "  (无步骤详情)\n".to_string();
    };
    let mut out = String::new();
    if !s.texts.is_empty() {
        let mode = s.match_mode.as_deref().unwrap_or("contains");
        let _ = writeln!(out, "  目标文字: {:?} (match_mode={mode})", s.texts);
    }
    if let Some(tpl) = &s.template {
        let _ = writeln!(out, "  目标视觉模板: {tpl}");
    }
    if !s.fallback_text.is_empty() {
        let _ = writeln!(out, "  回退文字: {:?}", s.fallback_text);
    }
    if let Some([x, y]) = s.fallback_pos {
        let _ = writeln!(out, "  回退坐标: ({x:.3}, {y:.3})");
    }
    if !s.stop_texts.is_empty() {
        let _ = writeln!(out, "  循环终止文字: {:?}", s.stop_texts);
    }
    if let Some([x, y]) = s.pos {
        let _ = writeln!(out, "  固定点击坐标: ({x:.3}, {y:.3})");
    }
    if let Some(key) = &s.key {
        let _ = writeln!(out, "  按键: {key}");
    }
    if !s.keys.is_empty() {
        let _ = writeln!(out, "  组合键: {}", s.keys.join("+"));
    }
    let _ = writeln!(out, "  搜索区域 ROI: {}", format_roi(s.roi));
    if let Some(timeout) = s.timeout {
        let _ = writeln!(out, "  步骤超时: {timeout:.1}s");
    }
    let eff_thr = s.threshold.unwrap_or(template_threshold);
    let _ = writeln!(
        out,
        "  识别阈值: OCR最低置信度={ocr_min_score:.2} | 模板匹配阈值={eff_thr:.2}"
    );
    out
}

fn format_ocr_lines(ocr_result: Option<Result<Vec<OcrItem>>>) -> String {
    match ocr_result {
        None => "--- 全屏 OCR 识别结果 (共 0 条) ---\n  (无可用画面帧)\n".to_string(),
        Some(Err(err)) => format!("--- 全屏 OCR 识别结果 ---\n  (全屏 OCR 执行失败: {err})\n"),
        Some(Ok(items)) => {
            let mut out = format!("--- 全屏 OCR 识别结果 (共 {} 条) ---\n", items.len());
            if items.is_empty() {
                out.push_str("  (未识别到任何文字)\n");
            } else {
                for (idx, item) in items.iter().enumerate() {
                    let clean_text = item.text.replace(['\r', '\n'], " ");
                    let _ = writeln!(
                        out,
                        "  [{:02}] score={:.2} | box=[{}, {}, {}, {}] | center=[{}, {}] | text=\"{}\"",
                        idx + 1,
                        item.score,
                        item.box_px[0],
                        item.box_px[1],
                        item.box_px[2],
                        item.box_px[3],
                        item.center_px[0],
                        item.center_px[1],
                        clean_text
                    );
                }
            }
            out
        }
    }
}

/// Generates a plain-text OCR diagnostic report and optional PNG screenshot, then prunes old reports.
pub fn write_diagnostic_report(input: &DiagnosticInput<'_>) -> Result<Option<DiagnosticArtifacts>> {
    if !input.config.enabled {
        return Ok(None);
    }

    std::fs::create_dir_all(input.diagnostics_dir)?;

    let now = Local::now();
    let seq = REPORT_SEQ.fetch_add(1, Ordering::Relaxed) % 10000;
    let safe_game = sanitize_game_id(input.game_id);
    let stem = format!(
        "diag_{}_{:04}_{}",
        now.format("%Y%m%d_%H%M%S_%3f"),
        seq,
        safe_game
    );

    let txt_path = input.diagnostics_dir.join(format!("{stem}.txt"));
    let png_path = input.diagnostics_dir.join(format!("{stem}.png"));

    let ocr_result = input.frame.map(|img| input.vision.ocr(img, None));

    let screenshot_path = if input.config.save_screenshot {
        if let Some(frame) = input.frame {
            frame.save(&png_path)?;
            Some(png_path)
        } else {
            None
        }
    } else {
        None
    };

    let display_name = if input.game_display_name.trim().is_empty() {
        input.game_id
    } else {
        input.game_display_name
    };
    let module_version = if input.module_version.trim().is_empty() {
        "unknown"
    } else {
        input.module_version
    };
    let task_desc = if input.task_id.trim().is_empty() {
        "(未指定任务)".to_string()
    } else if input.task_name.trim().is_empty() {
        input.task_id.to_string()
    } else {
        format!("{} ({})", input.task_name, input.task_id)
    };
    let action_name = input
        .step
        .map(|s| s.action.as_str())
        .unwrap_or("unknown");

    let dpi = get_dpi_info(current_dpi_awareness_mode());
    let app_priv = if input.app_is_admin {
        "管理员"
    } else {
        "普通权限"
    };
    let game_priv = match input.window_rect {
        Some(rect) if rect.is_elevated => "管理员",
        Some(_) => "普通权限",
        None => "未知 (未定位窗口)",
    };

    let mut report = String::new();
    let _ = writeln!(report, "=== Mihoyo Daily Runner 失败诊断记录 (Diagnostic Report) ===");
    let _ = writeln!(report, "时间: {}", now.format("%Y-%m-%d %H:%M:%S%.3f"));
    let _ = writeln!(
        report,
        "运行模式: {}",
        if input.dry_run {
            "演练模式 (Dry-Run)"
        } else {
            "真实运行"
        }
    );
    let _ = writeln!(
        report,
        "游戏组件: {display_name} ({}) | 版本: {module_version}",
        input.game_id
    );
    let _ = writeln!(report, "任务: {task_desc}");
    let _ = writeln!(report, "失败步骤动作: {action_name}");
    let _ = writeln!(report, "失败原因: {}", input.error_message);
    report.push_str("\n期望目标:\n");
    report.push_str(&format_expected_targets(
        input.step,
        input.ocr_min_score,
        input.template_threshold,
    ));

    report.push_str("\n环境状态:\n");
    match input.window_rect {
        Some(rect) => {
            let title = if rect.title.trim().is_empty() {
                "(无标题)"
            } else {
                rect.title.as_str()
            };
            let _ = writeln!(report, "  窗口标题: {title}");
            let _ = writeln!(
                report,
                "  窗口分辨率: {}x{} (位置: {}, {})",
                rect.width, rect.height, rect.left, rect.top
            );
        }
        None => {
            let _ = writeln!(report, "  窗口分辨率: (未定位窗口)");
        }
    }
    match input.frame {
        Some(f) => {
            let _ = writeln!(report, "  画面帧尺寸: {}x{}", f.width(), f.height());
        }
        None => {
            let _ = writeln!(report, "  画面帧尺寸: (未捕获)");
        }
    }
    let _ = writeln!(
        report,
        "  系统屏幕与 DPI: {}x{} | DPI={} ({}%) | 感知模式={}",
        dpi.width, dpi.height, dpi.dpi, dpi.scale_percent, dpi.awareness_mode
    );
    let _ = writeln!(report, "  进程权限状态: 助手={app_priv} | 游戏窗口={game_priv}");

    let screenshot_note = if !input.config.save_screenshot {
        "已关闭（仅保存纯文本日志）".to_string()
    } else if let Some(ref p) = screenshot_path {
        display_file_name(p)
    } else {
        "无可用画面".to_string()
    };
    let _ = writeln!(report, "  截图留档: {screenshot_note}");
    report.push('\n');
    report.push_str(&format_ocr_lines(ocr_result));

    std::fs::write(&txt_path, report.as_bytes())?;
    let _ = prune_old_reports(input.diagnostics_dir, input.config.max_reports);

    Ok(Some(DiagnosticArtifacts {
        text_report_path: txt_path,
        screenshot_path,
    }))
}

/// Removes the oldest `diag_*` report pairs when the directory exceeds `max_reports`.
pub fn prune_old_reports(diagnostics_dir: &Path, max_reports: usize) -> Result<usize> {
    if !diagnostics_dir.is_dir() {
        return Ok(0);
    }
    let limit = max_reports.max(1);

    let mut groups: BTreeMap<String, (SystemTime, Vec<PathBuf>)> = BTreeMap::new();
    for entry in std::fs::read_dir(diagnostics_dir)? {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !file_name.starts_with("diag_") {
            continue;
        }
        let is_report_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("png"))
            .unwrap_or(false);
        if !is_report_ext {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);

        let group = groups
            .entry(stem.to_string())
            .or_insert_with(|| (mtime, Vec::new()));
        if mtime > group.0 {
            group.0 = mtime;
        }
        group.1.push(path);
    }

    if groups.len() <= limit {
        return Ok(0);
    }

    let mut ordered: Vec<(SystemTime, String, Vec<PathBuf>)> = groups
        .into_iter()
        .map(|(stem, (mtime, files))| (mtime, stem, files))
        .collect();
    ordered.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let remove_count = ordered.len() - limit;
    let mut removed = 0;
    for (_, _, files) in ordered.into_iter().take(remove_count) {
        for path in files {
            let _ = std::fs::remove_file(path);
        }
        removed += 1;
    }

    Ok(removed)
}
