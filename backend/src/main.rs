use anyhow::Result;
use clap::Parser;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use mihoyo_runner_backend::config::{load_config, save_config, ProjectPaths};
use mihoyo_runner_backend::core::capture::{CaptureBackend, Win32GdiCapturer};
use mihoyo_runner_backend::core::engine::EngineStatus;
use mihoyo_runner_backend::core::vision::VisionEngine;
use mihoyo_runner_backend::core::win32_env::{
    discover_game_paths, enable_dpi_awareness, get_dpi_info, is_admin,
};
use mihoyo_runner_backend::games::{all_game_specs, get_templates_status, load_all_workflows};
use mihoyo_runner_backend::modules::list_installed_modules_info;
use mihoyo_runner_backend::runner::DailyOrchestrator;
use mihoyo_runner_backend::server::{build_router, ApiState};

#[derive(Parser, Debug)]
#[command(
    name = "mihoyo-runner-backend",
    version,
    about = "米家三游（原神/星铁/绝区零）2K 官服纯视觉日常一条龙后端引擎"
)]
struct Cli {
    /// 启动本地 HTTP/WebSocket API 服务供 WinUI 3 前端连接
    #[arg(long)]
    serve: bool,

    /// API 监听端口（仅绑定 127.0.0.1）
    #[arg(long, default_value_t = 17409)]
    port: u16,

    /// 环境、OCR、官服路径与工作流自检
    #[arg(long)]
    check: bool,

    /// 命令行直接执行指定游戏（逗号分隔，如 genshin,starrail,zzz）
    #[arg(long)]
    run: Option<String>,

    /// 演练模式（仅识别和打印计划动作，不发送真实键鼠输入）
    #[arg(long)]
    dry_run: bool,

    /// 项目根目录（默认自动向上探测 config/workflows）
    #[arg(long)]
    root: Option<PathBuf>,
}

fn run_check(paths: &ProjectPaths, awareness_mode: &str) -> Result<i32> {
    let dpi = get_dpi_info(awareness_mode);
    let admin = is_admin();
    let ocr_ok = VisionEngine::is_winrt_ocr_available();
    let specs = all_game_specs(paths);
    let installed_modules = list_installed_modules_info(paths);
    let discovered = discover_game_paths(&specs);
    let cfg = load_config(paths)?;
    let workflows = load_all_workflows(paths)?;
    let templates = get_templates_status(paths);

    println!("=== 日常一条龙（模块化引擎）环境自检 ===");
    println!(
        "运行模式: {}",
        if paths.is_dev_mode {
            "开发态 (仓库根目录)"
        } else if paths.using_fallback_data_dir {
            "安装态 (只读安装目录，已回退至本地应用数据目录)"
        } else {
            "安装态 (安装目录优先)"
        }
    );
    println!("程序安装目录: {}", paths.install_dir.display());
    println!("运行数据目录: {}", paths.data_dir.display());
    println!("诊断记录目录: {}", paths.diagnostics_dir.display());
    println!(
        "屏幕与 DPI: {}x{} | DPI={} ({}%) | 感知模式={}",
        dpi.width, dpi.height, dpi.dpi, dpi.scale_percent, dpi.awareness_mode
    );
    println!(
        "管理员权限: {}",
        if admin {
            "是 (已提升，可向高权限游戏发送输入)"
        } else {
            "否 (普通权限；向管理员游戏发键鼠需提权)"
        }
    );
    println!(
        "Windows 原生 OCR (zh-Hans-CN): {}",
        if ocr_ok { "可用 ✓" } else { "不可用 ✗" }
    );
    println!(
        "配置区服: {} | 组件源: {} | 默认目标分辨率: {}x{}",
        cfg.server, cfg.registry_url, cfg.general.target_width, cfg.general.target_height
    );

    println!("\n--- 已安装游戏组件: {} 个 ---", installed_modules.len());
    if installed_modules.is_empty() {
        println!("  (尚未安装任何游戏组件；可在桌面端「组件商店」或控制台「下载游戏组件」中按需添加)");
    } else {
        for m in &installed_modules {
            println!(
                "  • {} ({}) v{} | 进程: {} | 任务数: {} | 模板: {}/{}",
                m.manifest.display_name,
                m.manifest.id,
                m.manifest.version,
                m.manifest.process_name,
                m.tasks_count,
                m.templates_ready,
                m.templates_total
            );
        }
    }

    if !specs.is_empty() {
        println!("\n--- 已安装组件客户端路径探测 ---");
        for spec in &specs {
            let configured = cfg
                .games
                .get(&spec.game_id)
                .map(|g| g.exe_path.clone())
                .unwrap_or_default();
            let auto_hit = discovered.get(&spec.game_id).cloned().unwrap_or_default();
            println!(
                "  {} ({}): 配置=\"{}\" | 自动扫描=\"{}\"",
                spec.display_name,
                spec.process_name,
                if configured.is_empty() { "未设置" } else { &configured },
                if auto_hit.is_empty() { "未发现" } else { &auto_hit }
            );
        }
    }

    println!("\n--- 工作流 YAML 校验 ---");
    for wf in &workflows {
        println!(
            "  ✓ {} ({}) - {} 个子任务",
            wf.display_name,
            wf.game_id,
            wf.tasks.len()
        );
    }

    let ready_count = templates.iter().filter(|t| t.exists).count();
    println!(
        "\n--- 2K 模板状态: {}/{} 已采集 ---",
        ready_count,
        templates.len()
    );
    for t in &templates {
        println!(
            "  {} [{}] {}",
            if t.exists { "✓" } else { "○" },
            t.game_id,
            t.relative_path
        );
    }
    Ok(0)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "mihoyo_runner_backend=info".into()),
        )
        .init();

    let awareness_mode = enable_dpi_awareness();
    let cli = Cli::parse();

    let paths = ProjectPaths::resolve(cli.root);

    if cli.check {
        let code = run_check(&paths, &awareness_mode)?;
        std::process::exit(code);
    }

    if let Some(games_csv) = cli.run {
        let mut cfg = load_config(&paths)?;
        // 若配置中路径为空，尝试自动填充一次
        let specs = all_game_specs(&paths);
        let discovered = discover_game_paths(&specs);
        let mut changed = false;
        for (gid, path) in discovered {
            if let Some(g) = cfg.games.get_mut(&gid) {
                if g.exe_path.trim().is_empty() {
                    g.exe_path = path;
                    changed = true;
                }
            }
        }
        if changed {
            let _ = save_config(&paths, &cfg);
        }

        let filter: Vec<String> = games_csv
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let orch = DailyOrchestrator::new(paths);
        let dry_run = cli.dry_run || cfg.general.dry_run;
        let capturer: Arc<dyn CaptureBackend> = Arc::new(Win32GdiCapturer);
        let vision = Arc::new(VisionEngine::new());
        let status = orch.run_blocking_with_backends(
            cfg,
            if filter.is_empty() { None } else { Some(filter) },
            dry_run,
            capturer,
            vision,
            true,
        );
        for line in orch.snapshot().recent_logs {
            println!("{}", line);
        }
        if status == EngineStatus::Failed {
            std::process::exit(1);
        }
        return Ok(());
    }

    // 默认或显式 --serve：启动本地 Axum 服务
    let cfg = load_config(&paths)?;
    let port = if cli.serve || cli.port != 17409 {
        cli.port
    } else {
        cfg.backend_port
    };

    let orchestrator = Arc::new(DailyOrchestrator::new(paths.clone()));
    if paths.using_fallback_data_dir {
        tracing::warn!(
            "安装目录不可写 ({})，运行数据已安全回退至 {}",
            paths.install_dir.display(),
            paths.data_dir.display()
        );
    }
    tracing::info!(
        "目录解析完成 | 模式={} | 安装目录={} | 数据目录={} | 诊断目录={}",
        if paths.is_dev_mode { "dev" } else { "installed" },
        paths.install_dir.display(),
        paths.data_dir.display(),
        paths.diagnostics_dir.display()
    );
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    let mut state = ApiState::new(paths, awareness_mode, orchestrator);
    state.shutdown_tx = Some(shutdown_tx);

    let app = build_router(state);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    tracing::info!("米家三游后端服务监听于 http://{}", addr);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            while !*shutdown_rx.borrow() {
                if shutdown_rx.changed().await.is_err() {
                    break;
                }
            }
            tracing::info!("收到更新重启信号，后端服务正在优雅退出...");
        })
        .await?;
    Ok(())
}
