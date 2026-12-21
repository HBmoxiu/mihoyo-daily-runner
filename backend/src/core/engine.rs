use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::config::DiagnosticsConfig;
use crate::core::capture::CaptureBackend;
use crate::core::diagnostics::{display_file_name, write_diagnostic_report, DiagnosticInput};
use crate::core::input::InputDriver;
use crate::core::preflight::{inspect_window_safety, is_black_frame, PreflightCode};
use crate::core::vision::VisionEngine;
use crate::core::window::{WindowBackend, WindowController, WindowRect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineStatus {
    Idle,
    Running,
    PausedForUser,
    Stopped,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowDefinition {
    pub game_id: String,
    pub display_name: String,
    #[serde(default)]
    pub server: String,
    pub process_name: String,
    #[serde(default)]
    pub title_keywords: Vec<String>,
    pub reference_resolution: ResolutionRef,
    pub tasks: Vec<WorkflowTask>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolutionRef {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowTask {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub default_enabled: bool,
    pub steps: Vec<WorkflowStep>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowStep {
    pub action: String,
    #[serde(default)]
    pub seconds: Option<f64>,
    #[serde(default)]
    pub timeout: Option<f64>,
    #[serde(default)]
    pub texts: Vec<String>,
    #[serde(default)]
    pub roi: Option<[f64; 4]>,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub fallback_text: Vec<String>,
    #[serde(default)]
    pub fallback_pos: Option<[f64; 2]>,
    #[serde(default)]
    pub pos: Option<[f64; 2]>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub force: Option<bool>,
    #[serde(default)]
    pub button: Option<String>,
    #[serde(default)]
    pub clicks: Option<u32>,
    #[serde(default)]
    pub match_mode: Option<String>,
    #[serde(default)]
    pub threshold: Option<f64>,
    #[serde(default)]
    pub then: Vec<WorkflowStep>,
    #[serde(default, rename = "else")]
    pub else_steps: Vec<WorkflowStep>,
    #[serde(default)]
    pub max_iterations: Option<u32>,
    #[serde(default)]
    pub stop_texts: Vec<String>,
    #[serde(default)]
    pub steps: Vec<WorkflowStep>,
}

#[derive(Clone)]
pub struct PauseGate {
    state: Arc<(Mutex<bool>, Condvar)>,
}

impl Default for PauseGate {
    fn default() -> Self {
        Self::new()
    }
}

impl PauseGate {
    pub fn new() -> Self {
        Self {
            state: Arc::new((Mutex::new(false), Condvar::new())),
        }
    }

    pub fn pause(&self) {
        if let Ok(mut paused) = self.state.0.lock() {
            *paused = true;
        }
    }

    pub fn resume(&self) {
        if let Ok(mut paused) = self.state.0.lock() {
            *paused = false;
            self.state.1.notify_all();
        }
    }

    pub fn is_paused(&self) -> bool {
        self.state.0.lock().map(|g| *g).unwrap_or(false)
    }

    pub fn wait_while_paused(&self, stop_event: &AtomicBool) -> bool {
        let Ok(mut paused) = self.state.0.lock() else {
            return !stop_event.load(Ordering::SeqCst);
        };
        while *paused {
            if stop_event.load(Ordering::SeqCst) {
                return false;
            }
            let (guard, _) = self
                .state
                .1
                .wait_timeout(paused, Duration::from_millis(120))
                .unwrap();
            paused = guard;
        }
        !stop_event.load(Ordering::SeqCst)
    }
}

pub struct WorkflowContext {
    pub game_id: String,
    pub game_display_name: String,
    pub module_version: String,
    pub process_name: String,
    pub title_keywords: Vec<String>,
    pub exe_path: String,
    pub window_rect: Option<WindowRect>,
    pub stop_event: Arc<AtomicBool>,
    pub pause_gate: PauseGate,
    pub dry_run: bool,
    pub templates_dir: PathBuf,
    pub diagnostics_dir: Option<PathBuf>,
    pub diagnostics_config: DiagnosticsConfig,
    pub ocr_min_score: f64,
    pub template_threshold: f64,
    pub step_delay_ms: u64,
    pub log_fn: Arc<dyn Fn(&str) + Send + Sync>,
    pub status_fn: Arc<dyn Fn(EngineStatus, &str) + Send + Sync>,
}

struct RunTracker {
    task_id: String,
    task_name: String,
    last_frame: Option<image::RgbaImage>,
    failed_step: Option<WorkflowStep>,
    window_rect_hint: Option<WindowRect>,
}

impl WorkflowContext {
    pub fn log(&self, msg: impl AsRef<str>) {
        (self.log_fn)(msg.as_ref());
    }

    pub fn set_status(&self, status: EngineStatus, reason: impl AsRef<str>) {
        (self.status_fn)(status, reason.as_ref());
    }
}

pub struct WorkflowEngine {
    pub capturer: Arc<dyn CaptureBackend>,
    pub input: Arc<dyn InputDriver>,
    pub vision: Arc<VisionEngine>,
    pub window_ctrl: Arc<dyn WindowBackend>,
    pub app_is_admin: bool,
}

impl WorkflowEngine {
    pub fn new(
        capturer: Arc<dyn CaptureBackend>,
        input: Arc<dyn InputDriver>,
        vision: Arc<VisionEngine>,
    ) -> Self {
        Self::with_window_backend(
            capturer,
            input,
            vision,
            Arc::new(WindowController),
            crate::core::win32_env::is_admin(),
        )
    }

    pub fn with_window_backend(
        capturer: Arc<dyn CaptureBackend>,
        input: Arc<dyn InputDriver>,
        vision: Arc<VisionEngine>,
        window_ctrl: Arc<dyn WindowBackend>,
        app_is_admin: bool,
    ) -> Self {
        Self {
            capturer,
            input,
            vision,
            window_ctrl,
            app_is_admin,
        }
    }

    pub fn sleep_interruptible(&self, ctx: &WorkflowContext, seconds: f64) -> bool {
        let total = Duration::from_secs_f64(seconds.max(0.0));
        let start = Instant::now();
        while start.elapsed() < total {
            if ctx.stop_event.load(Ordering::SeqCst) {
                return false;
            }
            if !ctx.pause_gate.wait_while_paused(&ctx.stop_event) {
                return false;
            }
            let remain = total.saturating_sub(start.elapsed());
            std::thread::sleep(remain.min(Duration::from_millis(50)));
        }
        !ctx.stop_event.load(Ordering::SeqCst)
    }

    fn check_stop_and_pause(&self, ctx: &WorkflowContext) -> Result<()> {
        if ctx.stop_event.load(Ordering::SeqCst) {
            return Err(anyhow!("STOPPED_BY_USER"));
        }
        if !ctx.pause_gate.wait_while_paused(&ctx.stop_event) {
            return Err(anyhow!("STOPPED_BY_USER"));
        }
        Ok(())
    }

    fn capture_with_captcha_guard(
        &self,
        ctx: &mut WorkflowContext,
        tracker: &mut RunTracker,
    ) -> Result<image::RgbaImage> {
        self.check_stop_and_pause(ctx)?;
        if let Some(rect) = &ctx.window_rect {
            if rect.hwnd != 0 {
                if let Some(fresh) = self.window_ctrl.refresh_rect(rect.hwnd) {
                    ctx.window_rect = Some(fresh);
                }
            }
        }
        let img = self.capturer.capture(ctx.window_rect.as_ref())?;
        tracker.last_frame = Some(img.clone());

        if let Some(keyword) = self.vision.detect_human_verification(&img)? {
            let reason = format!(
                "检测到人机/安全验证提示（「{}」），已安全暂停。请手动完成验证后点击「继续运行」。",
                keyword
            );
            ctx.log(&reason);
            ctx.pause_gate.pause();
            ctx.set_status(EngineStatus::PausedForUser, &reason);
            if !ctx.pause_gate.wait_while_paused(&ctx.stop_event) {
                return Err(anyhow!("STOPPED_BY_USER"));
            }
            ctx.set_status(EngineStatus::Running, "用户已确认完成验证，恢复运行");
            let fresh_img = self.capturer.capture(ctx.window_rect.as_ref())?;
            tracker.last_frame = Some(fresh_img.clone());
            return Ok(fresh_img);
        }

        Ok(img)
    }

    fn require_rect<'a>(&self, ctx: &'a WorkflowContext) -> Result<&'a WindowRect> {
        ctx.window_rect
            .as_ref()
            .ok_or_else(|| anyhow!("当前未定位到游戏窗口 ({})", ctx.process_name))
    }

    fn emit_failure_diagnostic(
        &self,
        ctx: &WorkflowContext,
        tracker: &RunTracker,
        err: &anyhow::Error,
    ) {
        if !ctx.diagnostics_config.enabled {
            return;
        }
        let Some(diag_dir) = ctx.diagnostics_dir.as_deref() else {
            return;
        };
        let effective_rect = ctx.window_rect.as_ref().or(tracker.window_rect_hint.as_ref());
        let fallback_frame;
        let frame_ref = match tracker.last_frame.as_ref() {
            Some(f) => Some(f),
            None => {
                fallback_frame = self.capturer.capture(effective_rect).ok();
                fallback_frame.as_ref()
            }
        };

        let err_msg = err.to_string();
        let input = DiagnosticInput {
            diagnostics_dir: diag_dir,
            config: &ctx.diagnostics_config,
            game_id: &ctx.game_id,
            game_display_name: &ctx.game_display_name,
            module_version: &ctx.module_version,
            task_id: &tracker.task_id,
            task_name: &tracker.task_name,
            step: tracker.failed_step.as_ref(),
            error_message: &err_msg,
            dry_run: ctx.dry_run,
            window_rect: effective_rect,
            app_is_admin: self.app_is_admin,
            ocr_min_score: ctx.ocr_min_score,
            template_threshold: ctx.template_threshold,
            frame: frame_ref,
            vision: self.vision.as_ref(),
        };

        match write_diagnostic_report(&input) {
            Ok(Some(artifacts)) => {
                let txt_name = display_file_name(&artifacts.text_report_path);
                if let Some(png_path) = artifacts.screenshot_path {
                    let png_name = display_file_name(&png_path);
                    ctx.log(format!("  [失败诊断] 已保存文本日志 {} 与截图 {}", txt_name, png_name));
                } else {
                    ctx.log(format!("  [失败诊断] 已保存纯文本日志 {}", txt_name));
                }
            }
            Ok(None) => {}
            Err(diag_err) => {
                ctx.log(format!("  [警告] 生成失败诊断记录失败: {}", diag_err));
            }
        }
    }

    fn run_with_tracker(
        &self,
        ctx: &mut WorkflowContext,
        task_id: String,
        task_name: String,
        steps: &[WorkflowStep],
    ) -> Result<()> {
        let mut tracker = RunTracker {
            task_id,
            task_name,
            last_frame: None,
            failed_step: None,
            window_rect_hint: None,
        };
        if let Err(err) = self.run_steps_tracked(ctx, steps, &mut tracker, true) {
            if err.to_string() != "STOPPED_BY_USER" {
                self.emit_failure_diagnostic(ctx, &tracker, &err);
            }
            return Err(err);
        }
        Ok(())
    }

    pub fn run_task(&self, ctx: &mut WorkflowContext, task: &WorkflowTask) -> Result<()> {
        ctx.log(format!("▶ 开始子任务: {} ({})", task.name, task.id));
        self.run_with_tracker(ctx, task.id.clone(), task.name.clone(), &task.steps)?;
        ctx.log(format!("✓ 完成子任务: {}", task.name));
        Ok(())
    }

    pub fn run_steps(&self, ctx: &mut WorkflowContext, steps: &[WorkflowStep]) -> Result<()> {
        self.run_with_tracker(ctx, String::new(), String::new(), steps)
    }

    fn run_steps_tracked(
        &self,
        ctx: &mut WorkflowContext,
        steps: &[WorkflowStep],
        tracker: &mut RunTracker,
        is_top_level: bool,
    ) -> Result<()> {
        for step in steps {
            self.check_stop_and_pause(ctx)?;
            if is_top_level && !matches!(step.action.as_str(), "if_text_present" | "loop_until_text") {
                tracker.last_frame = None;
                tracker.window_rect_hint = None;
            }
            if let Err(err) = self.run_step_tracked(ctx, step, tracker) {
                if err.to_string() == "STOPPED_BY_USER" {
                    return Err(err);
                }
                if step.optional {
                    tracker.failed_step = None;
                    ctx.log(format!("  [可选步骤跳过] action={} 原因: {}", step.action, err));
                    continue;
                }
                if tracker.failed_step.is_none() {
                    tracker.failed_step = Some(step.clone());
                }
                return Err(err);
            }
            if ctx.step_delay_ms > 0
                && !self.sleep_interruptible(ctx, ctx.step_delay_ms as f64 / 1000.0)
            {
                return Err(anyhow!("STOPPED_BY_USER"));
            }
        }
        Ok(())
    }

    fn run_step_tracked(
        &self,
        ctx: &mut WorkflowContext,
        step: &WorkflowStep,
        tracker: &mut RunTracker,
    ) -> Result<()> {
        let timeout = step.timeout.unwrap_or(15.0);
        match step.action.as_str() {
            "ensure_game_running" => self.action_ensure_game_running(ctx, timeout, tracker),
            "wait" => {
                let sec = step.seconds.unwrap_or(1.0);
                if !self.sleep_interruptible(ctx, sec) {
                    return Err(anyhow!("STOPPED_BY_USER"));
                }
                Ok(())
            }
            "wait_text" => self.action_wait_text(ctx, step, timeout, tracker),
            "click_text" => self.action_click_text(ctx, step, timeout, tracker),
            "wait_template" => self.action_wait_template(ctx, step, timeout, tracker),
            "click_template" => self.action_click_template(ctx, step, timeout, tracker),
            "click_pos" => {
                let pos = step
                    .pos
                    .ok_or_else(|| anyhow!("click_pos 缺少 pos 参数"))?;
                let rect = self.require_rect(ctx)?;
                let btn = step.button.as_deref().unwrap_or("left");
                let clicks = step.clicks.unwrap_or(1);
                let (px, py) = self
                    .input
                    .click_normalized(rect, pos[0], pos[1], btn, clicks)?;
                ctx.log(format!(
                    "  点击固定坐标 ({:.3}, {:.3}) -> ({}, {})",
                    pos[0], pos[1], px, py
                ));
                Ok(())
            }
            "key_press" => {
                let key = step
                    .key
                    .as_deref()
                    .ok_or_else(|| anyhow!("key_press 缺少 key 参数"))?;
                ctx.log(format!("  按键: {}", key));
                self.input.press_key(key, 50)
            }
            "key_combo" => {
                if step.keys.is_empty() {
                    return Err(anyhow!("key_combo 缺少 keys 参数"));
                }
                ctx.log(format!("  组合键: {}", step.keys.join("+")));
                self.input.key_combo(&step.keys, 50)
            }
            "if_text_present" => self.action_if_text_present(ctx, step, timeout, tracker),
            "loop_until_text" => self.action_loop_until_text(ctx, step, tracker),
            "close_game" => self.action_close_game(ctx, step, timeout),
            other => Err(anyhow!("未知流程动作: {}", other)),
        }
    }

    fn attach_and_validate_window(
        &self,
        ctx: &mut WorkflowContext,
        rect: WindowRect,
        just_launched: bool,
        tracker: &mut RunTracker,
    ) -> Result<()> {
        tracker.window_rect_hint = Some(rect.clone());
        let display = if !rect.title.trim().is_empty() {
            rect.title.as_str()
        } else {
            ctx.game_id.as_str()
        };
        let issues = inspect_window_safety(
            &ctx.game_id,
            display,
            &rect,
            self.app_is_admin,
            self.capturer.as_ref(),
        );

        if let Some(uac) = issues
            .iter()
            .find(|i| i.code == PreflightCode::UacPrivilegeMismatch)
        {
            let msg = format!("运行中权限拦截：{} {}", uac.message, uac.suggestion);
            ctx.log(format!("  ✗ {}", msg));
            return Err(anyhow!(msg));
        }

        if let Some(ratio_warn) = issues
            .iter()
            .find(|i| i.code == PreflightCode::UnsupportedAspectRatio)
        {
            ctx.log(format!(
                "  [警告] {} {}",
                ratio_warn.message, ratio_warn.suggestion
            ));
        }

        if let Some(black) = issues
            .iter()
            .find(|i| i.code == PreflightCode::BlackFrameDetected)
        {
            let extra_attempts = if just_launched {
                6
            } else if !ctx.dry_run {
                2
            } else {
                0
            };
            let mut cleared = false;
            for _ in 0..extra_attempts {
                if !self.sleep_interruptible(ctx, 0.25) {
                    return Err(anyhow!("STOPPED_BY_USER"));
                }
                if let Ok(img) = self.capturer.capture(Some(&rect)) {
                    if !is_black_frame(&img) {
                        cleared = true;
                        break;
                    }
                }
            }
            if !cleared {
                let msg = format!("运行中黑屏帧中止：{} {}", black.message, black.suggestion);
                ctx.log(format!("  ✗ {}", msg));
                return Err(anyhow!(msg));
            }
        }

        ctx.window_rect = Some(rect);
        Ok(())
    }

    fn action_ensure_game_running(
        &self,
        ctx: &mut WorkflowContext,
        timeout: f64,
        tracker: &mut RunTracker,
    ) -> Result<()> {
        if let Some(rect) = self
            .window_ctrl
            .find_game_window(&ctx.process_name, &ctx.title_keywords)
        {
            ctx.log(format!(
                "  检测到已运行窗口: {} ({}x{})",
                rect.title, rect.width, rect.height
            ));
            if !ctx.dry_run {
                let _ = self.window_ctrl.activate(rect.hwnd);
            }
            return self.attach_and_validate_window(ctx, rect, false, tracker);
        }

        if ctx.dry_run {
            return Err(anyhow!(
                "演练模式下游戏尚未运行，已跳过实际启动（请先手动打开游戏或关闭演练模式测试完整启动）"
            ));
        }

        if ctx.exe_path.trim().is_empty() {
            return Err(anyhow!("未配置 {} 的游戏可执行文件路径", ctx.game_id));
        }
        ctx.log(format!("  正在启动游戏: {}", ctx.exe_path));
        let _child = self.window_ctrl.launch_game(&ctx.exe_path, &[])?;

        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(5.0));
        while Instant::now() < deadline {
            self.check_stop_and_pause(ctx)?;
            if let Some(rect) = self
                .window_ctrl
                .find_game_window(&ctx.process_name, &ctx.title_keywords)
            {
                ctx.log(format!(
                    "  游戏窗口已就绪: {} ({}x{})",
                    rect.title, rect.width, rect.height
                ));
                let _ = self.window_ctrl.activate(rect.hwnd);
                return self.attach_and_validate_window(ctx, rect, true, tracker);
            }
            if !self.sleep_interruptible(ctx, 1.0) {
                return Err(anyhow!("STOPPED_BY_USER"));
            }
        }
        Err(anyhow!("等待游戏窗口出现超时 ({:.0}s)", timeout))
    }

    fn action_wait_text(
        &self,
        ctx: &mut WorkflowContext,
        step: &WorkflowStep,
        timeout: f64,
        tracker: &mut RunTracker,
    ) -> Result<()> {
        let mode = step.match_mode.as_deref().unwrap_or("contains");
        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.5));
        loop {
            let img = self.capture_with_captcha_guard(ctx, tracker)?;
            let res = self
                .vision
                .find_text(&img, &step.texts, step.roi, ctx.ocr_min_score, mode)?;
            if res.found {
                ctx.log(format!("  识别到目标文字: 「{}」", res.text));
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(anyhow!("等待文字超时: {:?}", step.texts));
            }
            if !self.sleep_interruptible(ctx, 0.7) {
                return Err(anyhow!("STOPPED_BY_USER"));
            }
        }
    }

    fn action_click_text(
        &self,
        ctx: &mut WorkflowContext,
        step: &WorkflowStep,
        timeout: f64,
        tracker: &mut RunTracker,
    ) -> Result<()> {
        let mode = step.match_mode.as_deref().unwrap_or("contains");
        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.5));
        loop {
            let img = self.capture_with_captcha_guard(ctx, tracker)?;
            let res = self
                .vision
                .find_text(&img, &step.texts, step.roi, ctx.ocr_min_score, mode)?;
            if res.found {
                let rect = self.require_rect(ctx)?;
                let btn = step.button.as_deref().unwrap_or("left");
                let clicks = step.clicks.unwrap_or(1);
                let (px, py) = self.input.click_normalized(
                    rect,
                    res.center_norm[0],
                    res.center_norm[1],
                    btn,
                    clicks,
                )?;
                ctx.log(format!(
                    "  OCR 命中并点击「{}」-> ({}, {})",
                    res.text, px, py
                ));
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(anyhow!("未识别到可点击文字: {:?}", step.texts));
            }
            if !self.sleep_interruptible(ctx, 0.7) {
                return Err(anyhow!("STOPPED_BY_USER"));
            }
        }
    }

    fn action_wait_template(
        &self,
        ctx: &mut WorkflowContext,
        step: &WorkflowStep,
        timeout: f64,
        tracker: &mut RunTracker,
    ) -> Result<()> {
        let rel = step
            .template
            .as_deref()
            .ok_or_else(|| anyhow!("wait_template 缺少 template 参数"))?;
        let tpl_path = ctx.templates_dir.join(rel);
        if !tpl_path.is_file() {
            return Err(anyhow!(
                "模板尚未采集: {}（请在「模板采集工坊」截取保存）",
                rel
            ));
        }

        let thr = step.threshold.unwrap_or(ctx.template_threshold);
        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.5));
        loop {
            let img = self.capture_with_captcha_guard(ctx, tracker)?;
            let res = self
                .vision
                .find_template(&img, &tpl_path, step.roi, Some(thr))?;
            if res.found {
                ctx.log(format!("  匹配到模板 {} (score={:.3})", rel, res.score));
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(anyhow!("等待模板超时: {}", rel));
            }
            if !self.sleep_interruptible(ctx, 0.7) {
                return Err(anyhow!("STOPPED_BY_USER"));
            }
        }
    }

    fn action_click_template(
        &self,
        ctx: &mut WorkflowContext,
        step: &WorkflowStep,
        timeout: f64,
        tracker: &mut RunTracker,
    ) -> Result<()> {
        let rel = step
            .template
            .as_deref()
            .ok_or_else(|| anyhow!("click_template 缺少 template 参数"))?;
        let tpl_path = ctx.templates_dir.join(rel);
        let btn = step.button.as_deref().unwrap_or("left");
        let clicks = step.clicks.unwrap_or(1);

        if tpl_path.is_file() {
            let thr = step.threshold.unwrap_or(ctx.template_threshold);
            let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.5));
            loop {
                let img = self.capture_with_captcha_guard(ctx, tracker)?;
                let res = self
                    .vision
                    .find_template(&img, &tpl_path, step.roi, Some(thr))?;
                if res.found {
                    let rect = self.require_rect(ctx)?;
                    let (px, py) = self.input.click_normalized(
                        rect,
                        res.center_norm[0],
                        res.center_norm[1],
                        btn,
                        clicks,
                    )?;
                    ctx.log(format!(
                        "  模板命中 {} (score={:.3}) 并点击 ({}, {})",
                        rel, res.score, px, py
                    ));
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    break;
                }
                if !self.sleep_interruptible(ctx, 0.7) {
                    return Err(anyhow!("STOPPED_BY_USER"));
                }
            }
        } else {
            ctx.log(format!(
                "  [提示] 模板 {} 尚未采集，建议在「模板采集工坊」截取以提升精度；尝试回退策略...",
                rel
            ));
        }

        if !step.fallback_text.is_empty() {
            let img = self.capture_with_captcha_guard(ctx, tracker)?;
            let res = self.vision.find_text(
                &img,
                &step.fallback_text,
                step.roi,
                ctx.ocr_min_score,
                "contains",
            )?;
            if res.found {
                let rect = self.require_rect(ctx)?;
                let (px, py) = self.input.click_normalized(
                    rect,
                    res.center_norm[0],
                    res.center_norm[1],
                    btn,
                    clicks,
                )?;
                ctx.log(format!(
                    "  回退 OCR 命中并点击「{}」-> ({}, {})",
                    res.text, px, py
                ));
                return Ok(());
            }
        }

        if let Some(pos) = step.fallback_pos {
            let rect = self.require_rect(ctx)?;
            let (px, py) = self
                .input
                .click_normalized(rect, pos[0], pos[1], btn, clicks)?;
            ctx.log(format!(
                "  回退点击预设坐标 ({:.3}, {:.3}) -> ({}, {})",
                pos[0], pos[1], px, py
            ));
            return Ok(());
        }

        Err(anyhow!("模板与回退策略均未命中: {}", rel))
    }

    fn action_if_text_present(
        &self,
        ctx: &mut WorkflowContext,
        step: &WorkflowStep,
        timeout: f64,
        tracker: &mut RunTracker,
    ) -> Result<()> {
        let mode = step.match_mode.as_deref().unwrap_or("contains");
        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.5));
        let mut matched_text: Option<String> = None;

        loop {
            let img = self.capture_with_captcha_guard(ctx, tracker)?;
            let res = self
                .vision
                .find_text(&img, &step.texts, step.roi, ctx.ocr_min_score, mode)?;
            if res.found {
                matched_text = Some(res.text);
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            if !self.sleep_interruptible(ctx, 0.7) {
                return Err(anyhow!("STOPPED_BY_USER"));
            }
        }

        if let Some(txt) = matched_text {
            ctx.log(format!("  条件命中文字「{}」，执行 then 分支", txt));
            self.run_steps_tracked(ctx, &step.then, tracker, false)
        } else if !step.else_steps.is_empty() {
            ctx.log("  条件未命中，执行 else 分支");
            self.run_steps_tracked(ctx, &step.else_steps, tracker, false)
        } else {
            Ok(())
        }
    }

    fn action_loop_until_text(
        &self,
        ctx: &mut WorkflowContext,
        step: &WorkflowStep,
        tracker: &mut RunTracker,
    ) -> Result<()> {
        let max_iter = step.max_iterations.unwrap_or(10).max(1);
        for iter in 1..=max_iter {
            self.check_stop_and_pause(ctx)?;
            let img = self.capture_with_captcha_guard(ctx, tracker)?;
            let res = self.vision.find_text(
                &img,
                &step.stop_texts,
                step.roi,
                ctx.ocr_min_score,
                "contains",
            )?;
            if res.found {
                ctx.log(format!(
                    "  循环在第 {} 轮命中终止文字「{}」",
                    iter, res.text
                ));
                return Ok(());
            }
            self.run_steps_tracked(ctx, &step.steps, tracker, false)?;
        }
        Err(anyhow!(
            "循环达到最大次数 {} 仍未出现 {:?}",
            max_iter,
            step.stop_texts
        ))
    }

    fn action_close_game(
        &self,
        ctx: &mut WorkflowContext,
        step: &WorkflowStep,
        timeout: f64,
    ) -> Result<()> {
        if ctx.dry_run {
            ctx.log(format!("  [演练 Dry-Run] 将关闭进程 {}", ctx.process_name));
            return Ok(());
        }
        let force = step.force.unwrap_or(true);
        ctx.log(format!("  正在关闭游戏进程: {}", ctx.process_name));
        let ok = self.window_ctrl.close_game(&ctx.process_name, timeout, force);
        if ok {
            ctx.window_rect = None;
            Ok(())
        } else {
            Err(anyhow!("无法关闭游戏进程: {}", ctx.process_name))
        }
    }
}
