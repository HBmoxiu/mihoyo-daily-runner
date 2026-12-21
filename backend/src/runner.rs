use anyhow::Result;
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::broadcast;

use crate::config::{
    append_history, load_config, today_date_str, AppConfig, HistoryRecord, ProjectPaths,
};
use crate::core::capture::{CaptureBackend, Win32GdiCapturer};
use crate::core::engine::{EngineStatus, PauseGate, WorkflowContext, WorkflowEngine};
use crate::core::hotkey::GlobalStopMonitor;
use crate::core::input::{DryRunInputDriver, InputDriver, Win32InputDriver};
use crate::core::vision::VisionEngine;
use crate::games::{get_game_spec, load_workflow};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunEvent {
    pub kind: String, // log | status | progress | game_done | finished
    pub timestamp: String,
    pub status: EngineStatus,
    pub game_id: Option<String>,
    pub task_id: Option<String>,
    pub progress: f64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunStatusSnapshot {
    pub status: EngineStatus,
    pub dry_run: bool,
    pub current_game: Option<String>,
    pub current_task: Option<String>,
    pub progress: f64,
    pub pause_reason: String,
    pub recent_logs: Vec<String>,
}

impl Default for RunStatusSnapshot {
    fn default() -> Self {
        Self {
            status: EngineStatus::Idle,
            dry_run: true,
            current_game: None,
            current_task: None,
            progress: 0.0,
            pause_reason: String::new(),
            recent_logs: Vec::new(),
        }
    }
}

pub struct DailyOrchestrator {
    pub paths: ProjectPaths,
    pub state: Arc<Mutex<RunStatusSnapshot>>,
    pub stop_event: Arc<AtomicBool>,
    pub pause_gate: PauseGate,
    pub events_tx: broadcast::Sender<RunEvent>,
    running_lock: Arc<Mutex<bool>>,
}

impl DailyOrchestrator {
    pub fn new(paths: ProjectPaths) -> Self {
        let (events_tx, _) = broadcast::channel(512);
        Self {
            paths,
            state: Arc::new(Mutex::new(RunStatusSnapshot::default())),
            stop_event: Arc::new(AtomicBool::new(false)),
            pause_gate: PauseGate::new(),
            events_tx,
            running_lock: Arc::new(Mutex::new(false)),
        }
    }

    pub fn snapshot(&self) -> RunStatusSnapshot {
        self.state.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn request_stop(&self) {
        self.stop_event.store(true, Ordering::SeqCst);
        self.pause_gate.resume();
        self.emit_log("收到停止指令（F12 或按钮），正在安全中断流程...");
    }

    pub fn request_resume(&self) {
        if self.pause_gate.is_paused() {
            self.pause_gate.resume();
            self.emit_log("用户确认恢复执行。");
        }
    }

    pub fn is_running(&self) -> bool {
        self.running_lock.lock().map(|g| *g).unwrap_or(false)
    }

    fn emit_log(&self, msg: impl AsRef<str>) {
        let line = format!("[{}] {}", Local::now().format("%H:%M:%S"), msg.as_ref());
        let status = if let Ok(mut st) = self.state.lock() {
            st.recent_logs.push(line.clone());
            if st.recent_logs.len() > 300 {
                let drain = st.recent_logs.len() - 300;
                st.recent_logs.drain(0..drain);
            }
            st.status
        } else {
            EngineStatus::Idle
        };
        let _ = self.events_tx.send(RunEvent {
            kind: "log".into(),
            timestamp: Local::now().format("%H:%M:%S").to_string(),
            status,
            game_id: self.snapshot().current_game,
            task_id: self.snapshot().current_task,
            progress: self.snapshot().progress,
            message: line,
        });
    }

    fn update_state(
        &self,
        status: EngineStatus,
        game_id: Option<String>,
        task_id: Option<String>,
        progress: f64,
        pause_reason: String,
    ) {
        if let Ok(mut st) = self.state.lock() {
            st.status = status;
            st.current_game = game_id.clone();
            st.current_task = task_id.clone();
            st.progress = progress;
            st.pause_reason = pause_reason.clone();
        }
        let _ = self.events_tx.send(RunEvent {
            kind: "status".into(),
            timestamp: Local::now().format("%H:%M:%S").to_string(),
            status,
            game_id,
            task_id,
            progress,
            message: pause_reason,
        });
    }

    pub fn start_async(
        self: &Arc<Self>,
        game_ids: Option<Vec<String>>,
        dry_run_override: Option<bool>,
    ) -> Result<()> {
        {
            let mut running = self.running_lock.lock().unwrap();
            if *running {
                anyhow::bail!("已有任务正在运行中，请先等待完成或按 F12 停止");
            }
            *running = true;
        }

        let cfg = load_config(&self.paths)?;
        let dry_run = dry_run_override.unwrap_or(cfg.general.dry_run);
        self.stop_event.store(false, Ordering::SeqCst);
        self.pause_gate.resume();
        if let Ok(mut st) = self.state.lock() {
            st.dry_run = dry_run;
            st.status = EngineStatus::Running;
            st.progress = 0.0;
            st.pause_reason.clear();
            st.recent_logs.clear();
        }

        let orch = Arc::clone(self);
        std::thread::Builder::new()
            .name("daily-orchestrator".to_string())
            .spawn(move || {
                let capturer: Arc<dyn CaptureBackend> = Arc::new(Win32GdiCapturer);
                let vision = Arc::new(VisionEngine::new());
                let _ = orch.run_blocking_with_backends(
                    cfg,
                    game_ids,
                    dry_run,
                    capturer,
                    vision,
                    true,
                );
                if let Ok(mut running) = orch.running_lock.lock() {
                    *running = false;
                }
            })?;

        Ok(())
    }

    pub fn run_blocking_with_backends(
        &self,
        cfg: AppConfig,
        game_ids_filter: Option<Vec<String>>,
        dry_run: bool,
        capturer: Arc<dyn CaptureBackend>,
        vision: Arc<VisionEngine>,
        enable_hotkey: bool,
    ) -> EngineStatus {
        let mut hotkey_guard = if enable_hotkey {
            let stop_ref = Arc::clone(&self.stop_event);
            Some(GlobalStopMonitor::start(
                stop_ref,
                Some(Arc::new(|| {
                    // 仅置位 stop_event
                })),
            ))
        } else {
            None
        };

        let log_cb: Arc<dyn Fn(&str) + Send + Sync> = {
            let events_tx = self.events_tx.clone();
            let state = Arc::clone(&self.state);
            Arc::new(move |msg: &str| {
                let line = format!("[{}] {}", Local::now().format("%H:%M:%S"), msg);
                let (status, gid, tid, prog) = if let Ok(mut st) = state.lock() {
                    st.recent_logs.push(line.clone());
                    if st.recent_logs.len() > 300 {
                        let d = st.recent_logs.len() - 300;
                        st.recent_logs.drain(0..d);
                    }
                    (
                        st.status,
                        st.current_game.clone(),
                        st.current_task.clone(),
                        st.progress,
                    )
                } else {
                    (EngineStatus::Running, None, None, 0.0)
                };
                let _ = events_tx.send(RunEvent {
                    kind: "log".into(),
                    timestamp: Local::now().format("%H:%M:%S").to_string(),
                    status,
                    game_id: gid,
                    task_id: tid,
                    progress: prog,
                    message: line,
                });
            })
        };

        let input: Arc<dyn InputDriver> = if dry_run {
            Arc::new(DryRunInputDriver::new(Some(Arc::clone(&log_cb))))
        } else {
            Arc::new(Win32InputDriver {
                click_hold_ms: cfg.general.click_hold_ms,
            })
        };

        let engine = WorkflowEngine::new(capturer, input, vision);

        // 筛选并排序待执行游戏
        let mut queue: Vec<(String, crate::config::GameConfig)> = cfg
            .games
            .iter()
            .filter(|(gid, gcfg)| match &game_ids_filter {
                Some(filter) => filter.iter().any(|x| x == *gid),
                None => gcfg.enabled,
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        queue.sort_by_key(|(_, g)| g.order);

        if queue.is_empty() {
            self.emit_log("没有可执行的启用游戏。");
            self.update_state(EngineStatus::Completed, None, None, 1.0, String::new());
            if let Some(ref mut hk) = hotkey_guard {
                hk.stop();
            }
            return EngineStatus::Completed;
        }

        self.emit_log(format!(
            "开始执行日常一条龙 | 模式: {} | 目标分辨率: {}x{} | 游戏数: {}",
            if dry_run { "演练 Dry-Run" } else { "真实运行" },
            cfg.general.target_width,
            cfg.general.target_height,
            queue.len()
        ));

        let total_games = queue.len() as f64;
        let mut final_status = EngineStatus::Completed;

        for (g_idx, (game_id, game_cfg)) in queue.iter().enumerate() {
            if self.stop_event.load(Ordering::SeqCst) {
                final_status = EngineStatus::Stopped;
                break;
            }

            let Some(spec) = get_game_spec(&self.paths, game_id) else {
                self.emit_log(format!("跳过未安装或未知游戏组件: {}", game_id));
                continue;
            };
            let wf = match load_workflow(&self.paths, game_id) {
                Ok(w) => w,
                Err(e) => {
                    self.emit_log(format!("加载 {} 工作流失败: {}", spec.display_name, e));
                    final_status = EngineStatus::Failed;
                    continue;
                }
            };

            let status_cb: Arc<dyn Fn(EngineStatus, &str) + Send + Sync> = {
                let state = Arc::clone(&self.state);
                let events_tx = self.events_tx.clone();
                let gid = game_id.clone();
                Arc::new(move |st_val: EngineStatus, reason: &str| {
                    let (tid, prog) = if let Ok(mut st) = state.lock() {
                        st.status = st_val;
                        st.pause_reason = reason.to_string();
                        (st.current_task.clone(), st.progress)
                    } else {
                        (None, 0.0)
                    };
                    let _ = events_tx.send(RunEvent {
                        kind: "status".into(),
                        timestamp: Local::now().format("%H:%M:%S").to_string(),
                        status: st_val,
                        game_id: Some(gid.clone()),
                        task_id: tid,
                        progress: prog,
                        message: reason.to_string(),
                    });
                })
            };

            let mut ctx = WorkflowContext {
                game_id: game_id.clone(),
                game_display_name: spec.display_name.clone(),
                module_version: spec.version.clone(),
                process_name: wf.process_name.clone(),
                title_keywords: wf.title_keywords.clone(),
                exe_path: game_cfg.exe_path.clone(),
                window_rect: None,
                stop_event: Arc::clone(&self.stop_event),
                pause_gate: self.pause_gate.clone(),
                dry_run,
                templates_dir: self.paths.templates_dir.clone(),
                diagnostics_dir: Some(self.paths.diagnostics_dir.clone()),
                diagnostics_config: cfg.diagnostics.clone(),
                ocr_min_score: cfg.vision.ocr_min_score,
                template_threshold: cfg.vision.template_threshold,
                step_delay_ms: cfg.general.step_delay_ms,
                log_fn: Arc::clone(&log_cb),
                status_fn: status_cb,
            };

            let active_tasks: Vec<_> = wf
                .tasks
                .iter()
                .filter(|t| {
                    if t.id == "close_game" && !game_cfg.close_after_done {
                        return false;
                    }
                    if game_cfg.enabled_tasks.is_empty() {
                        t.default_enabled
                    } else {
                        game_cfg.enabled_tasks.iter().any(|id| id == &t.id)
                    }
                })
                .collect();

            let game_start = Instant::now();
            let mut completed_tasks = Vec::new();
            let mut game_status = "completed".to_string();
            let mut game_msg = "执行完成".to_string();

            self.emit_log(format!(
                "========== [{}] 开始 ({} 个子任务) ==========",
                spec.display_name,
                active_tasks.len()
            ));

            let t_len = active_tasks.len().max(1) as f64;
            for (t_idx, task) in active_tasks.iter().enumerate() {
                if self.stop_event.load(Ordering::SeqCst) {
                    game_status = "stopped".into();
                    game_msg = "用户中断".into();
                    final_status = EngineStatus::Stopped;
                    break;
                }

                let prog = (g_idx as f64 + (t_idx as f64 / t_len)) / total_games;
                self.update_state(
                    EngineStatus::Running,
                    Some(game_id.clone()),
                    Some(task.id.clone()),
                    prog,
                    String::new(),
                );

                match engine.run_task(&mut ctx, task) {
                    Ok(()) => completed_tasks.push(task.id.clone()),
                    Err(e) if e.to_string() == "STOPPED_BY_USER" => {
                        game_status = "stopped".into();
                        game_msg = "用户中断 (F12/停止)".into();
                        final_status = EngineStatus::Stopped;
                        break;
                    }
                    Err(e) => {
                        game_status = "failed".into();
                        game_msg = format!("任务 {} 失败: {}", task.id, e);
                        self.emit_log(format!("✗ [{}] {}", spec.display_name, game_msg));
                        final_status = EngineStatus::Failed;
                        break;
                    }
                }
            }

            let elapsed = game_start.elapsed().as_secs_f64();
            let _ = append_history(
                &self.paths,
                HistoryRecord {
                    date: today_date_str(),
                    timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                    game_id: game_id.clone(),
                    display_name: spec.display_name.clone(),
                    status: game_status,
                    dry_run,
                    duration_secs: (elapsed * 10.0).round() / 10.0,
                    completed_tasks,
                    message: game_msg,
                },
            );

            if final_status == EngineStatus::Stopped {
                break;
            }
        }

        if final_status == EngineStatus::Completed && !dry_run {
            execute_post_run_action(&cfg.general.post_run_action, |m| self.emit_log(m));
        } else if dry_run && cfg.general.post_run_action != "none" {
            self.emit_log(format!(
                "[演练 Dry-Run] 跳过完成后系统动作: {}",
                cfg.general.post_run_action
            ));
        }

        self.update_state(final_status, None, None, 1.0, String::new());
        self.emit_log(format!("一条龙结束，最终状态: {:?}", final_status));

        if let Some(ref mut hk) = hotkey_guard {
            hk.stop();
        }
        final_status
    }
}

pub fn should_execute_power_action(action: &str, dry_run: bool) -> bool {
    !dry_run && matches!(action, "lock" | "sleep" | "shutdown")
}

fn execute_post_run_action(action: &str, log: impl Fn(&str)) {
    if !should_execute_power_action(action, false) {
        return;
    }
    match action {
        "lock" => {
            log("执行完成后操作：锁定屏幕...");
            unsafe {
                let _ = windows::Win32::System::Shutdown::LockWorkStation();
            }
        }
        "sleep" => {
            log("执行完成后操作：系统睡眠...");
            let _ = Command::new("rundll32.exe")
                .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                .spawn();
        }
        "shutdown" => {
            log("执行完成后操作：60 秒后关机（可用 shutdown -a 取消）...");
            let _ = Command::new("shutdown.exe")
                .args(["/s", "/t", "60"])
                .spawn();
        }
        _ => {}
    }
}
