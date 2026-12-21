use anyhow::Result;
use image::{Rgba, RgbaImage};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use windows::Win32::UI::Input::KeyboardAndMouse::INPUT;

use mihoyo_runner_backend::config::{
    append_history, load_config, load_history, save_config, AppConfig, DiagnosticsConfig,
    GameConfig, HistoryRecord, ProjectPaths, OFFICIAL_REGISTRY_URL,
};
use mihoyo_runner_backend::core::capture::{crop_normalized_roi, CaptureBackend};
use mihoyo_runner_backend::core::engine::{
    EngineStatus, PauseGate, WorkflowContext, WorkflowEngine, WorkflowStep, WorkflowTask,
};
use mihoyo_runner_backend::core::input::{DryRunInputDriver, InputDriver};
use mihoyo_runner_backend::core::preflight::{run_preflight_with, PreflightCode};
use mihoyo_runner_backend::core::vision::{
    save_template_meta, OcrItem, TemplateMeta, VisionEngine,
};
use mihoyo_runner_backend::core::window::{WindowBackend, WindowRect};
use mihoyo_runner_backend::games::load_all_workflows;
use mihoyo_runner_backend::modules::{
    get_catalog, import_module_source, install_from_catalog, install_from_zip,
    list_installed_modules_info, uninstall_module,
};
use mihoyo_runner_backend::runner::{should_execute_power_action, DailyOrchestrator};
use mihoyo_runner_backend::server::{build_router, ApiState};
use mihoyo_runner_backend::updater::{InstallerLauncher, UpdateManager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct FakeCapturer {
    image: RgbaImage,
}

impl CaptureBackend for FakeCapturer {
    fn capture(&self, _rect: Option<&WindowRect>) -> Result<RgbaImage> {
        Ok(self.image.clone())
    }
}

struct SequenceCapturer {
    images: Vec<RgbaImage>,
    idx: AtomicUsize,
}

impl CaptureBackend for SequenceCapturer {
    fn capture(&self, _rect: Option<&WindowRect>) -> Result<RgbaImage> {
        let i = self.idx.fetch_add(1, Ordering::SeqCst);
        let clamped = i.min(self.images.len().saturating_sub(1));
        Ok(self.images[clamped].clone())
    }
}

fn temp_project_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mihoyo_runner_test_{}_{}",
        name,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::create_dir_all(dir.join("modules")).unwrap();
    std::fs::create_dir_all(dir.join("templates")).unwrap();
    dir
}

fn real_project_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn draw_synthetic_pattern(img: &mut RgbaImage, ox: u32, oy: u32, w: u32, h: u32) {
    for y in 0..h {
        for x in 0..w {
            let r = ((x * 255) / w.max(1)) as u8;
            let g = ((y * 255) / h.max(1)) as u8;
            let b = if (x / 6 + y / 6) % 2 == 0 { 220 } else { 40 };
            if ox + x < img.width() && oy + y < img.height() {
                img.put_pixel(ox + x, oy + y, Rgba([r, g, b, 255]));
            }
        }
    }
}

#[test]
fn test_win32_input_struct_size_on_x64() {
    if cfg!(target_arch = "x86_64") {
        assert_eq!(std::mem::size_of::<INPUT>(), 40);
    }
}

#[test]
fn test_config_roundtrip_and_history() {
    let dir = temp_project_dir("cfg");
    let paths = ProjectPaths::from_root(&dir);

    let cfg = load_config(&paths).expect("should create default config");
    assert_eq!(cfg.server, "cn_official");
    assert_eq!(cfg.registry_url, OFFICIAL_REGISTRY_URL);
    assert_eq!(cfg.general.target_width, 2560);
    assert_eq!(cfg.general.target_height, 1440);
    assert!(cfg.general.dry_run);
    assert!(cfg.games.is_empty());

    let mut modified = AppConfig::default();
    modified.general.dry_run = false;
    modified.games.insert(
        "genshin".to_string(),
        GameConfig {
            enabled: true,
            order: 1,
            exe_path: r"E:\Games\原神\Genshin Impact Game\YuanShen.exe".to_string(),
            close_after_done: true,
            enabled_tasks: vec!["launch_and_login".into()],
        },
    );
    save_config(&paths, &modified).unwrap();

    let reloaded = load_config(&paths).unwrap();
    assert!(!reloaded.general.dry_run);
    assert!(reloaded.games["genshin"].exe_path.contains("原神"));

    append_history(
        &paths,
        HistoryRecord {
            date: "2026-12-15".into(),
            timestamp: "2026-12-15 01:00:00".into(),
            game_id: "genshin".into(),
            display_name: "原神".into(),
            status: "completed".into(),
            dry_run: true,
            duration_secs: 1.5,
            completed_tasks: vec!["launch_and_login".into()],
            message: "ok".into(),
        },
    )
    .unwrap();
    let hist = load_history(&paths);
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].game_id, "genshin");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_default_registry_url_and_local_custom_modes() {
    let expected_url = "https://raw.githubusercontent.com/HBmoxiu/mihoyo-daily-runner/registry/index.json";
    assert_eq!(OFFICIAL_REGISTRY_URL, expected_url);

    let default_yaml_path = real_project_root().join("config").join("default_config.yaml");
    let default_raw = std::fs::read_to_string(&default_yaml_path).unwrap();
    let parsed_default: AppConfig = serde_yaml::from_str(&default_raw).unwrap();
    assert_eq!(parsed_default.registry_url, expected_url);

    let dir = temp_project_dir("registry_modes");
    let mut paths = ProjectPaths::from_root(&dir);
    paths.registry_dir = real_project_root().join("registry");

    // 1. 显式使用 local 离线模式仍可读取预设本地组件源
    let local_catalog = get_catalog(&paths, Some("local")).expect("local override should load");
    assert_eq!(local_catalog.registry_url, "local");
    assert_eq!(local_catalog.modules.len(), 3);

    // 2. 配置中保存为 local 时，不传 override 也能加载本地预设组件源
    let mut cfg = load_config(&paths).unwrap();
    assert_eq!(cfg.registry_url, expected_url);
    cfg.registry_url = "local".to_string();
    save_config(&paths, &cfg).unwrap();
    let cfg_local_catalog = get_catalog(&paths, None).expect("saved local mode should load");
    assert_eq!(cfg_local_catalog.registry_url, "local");
    assert_eq!(cfg_local_catalog.modules.len(), 3);

    // 3. 自定义本地目录/文件组件源
    let custom_reg_dir = dir.join("custom_registry");
    std::fs::create_dir_all(custom_reg_dir.join("packages")).unwrap();
    let custom_zip = custom_reg_dir.join("packages").join("custom_demo.zip");
    let mod_yaml = sample_module_yaml("custom_demo");
    let wf_yaml = sample_workflow_yaml("custom_demo");
    build_test_zip(
        &custom_zip,
        &[
            ("module.yaml", mod_yaml.as_bytes()),
            ("workflow.yaml", wf_yaml.as_bytes()),
        ],
    );
    let custom_index = serde_json::json!({
        "schema_version": 1,
        "registry_name": "自定义本地源",
        "updated_at": "2026-12-15",
        "modules": [{
            "id": "custom_demo",
            "name": "自定义示例",
            "display_name": "自定义示例",
            "version": "1.0.0",
            "process_name": "TestGame.exe",
            "download_url": "packages/custom_demo.zip"
        }]
    });
    let custom_index_file = custom_reg_dir.join("index.json");
    std::fs::write(&custom_index_file, serde_json::to_string_pretty(&custom_index).unwrap()).unwrap();

    let custom_catalog =
        get_catalog(&paths, Some(custom_index_file.to_str().unwrap())).expect("custom index file");
    assert_eq!(custom_catalog.modules.len(), 1);
    assert_eq!(custom_catalog.modules[0].item.id, "custom_demo");

    // 4. 本地 .zip 直接导入
    let imported = import_module_source(&paths, custom_zip.to_str().unwrap())
        .expect("local zip import should succeed");
    assert_eq!(imported.id, "custom_demo");
    assert!(paths.modules_dir.join("custom_demo").join("module.yaml").is_file());

    let _ = std::fs::remove_dir_all(&dir);
}

fn collect_workflow_steps<'a>(steps: &'a [WorkflowStep], out: &mut Vec<&'a WorkflowStep>) {
    for s in steps {
        out.push(s);
        collect_workflow_steps(&s.then, out);
        collect_workflow_steps(&s.else_steps, out);
        collect_workflow_steps(&s.steps, out);
    }
}

fn assert_valid_roi(roi: [f64; 4], context: &str) {
    for v in roi {
        assert!((0.0..=1.0).contains(&v), "roi out of bounds ({}): {:?}", context, roi);
    }
    assert!(roi[0] < roi[2] && roi[1] < roi[3], "invalid roi ({}): {:?}", context, roi);
}

#[test]
fn test_workflows_schema_and_bounds() {
    let dir = temp_project_dir("wf_schema");
    let mut paths = ProjectPaths::from_root(&dir);
    paths.registry_dir = real_project_root().join("registry");

    for id in ["genshin", "starrail", "zzz"] {
        install_from_catalog(&paths, id, Some("local")).expect("install preset module");
    }

    let workflows = load_all_workflows(&paths).expect("workflows should load cleanly");
    assert_eq!(workflows.len(), 3);

    let valid_actions = [
        "ensure_game_running",
        "wait",
        "wait_text",
        "click_text",
        "wait_template",
        "click_template",
        "click_pos",
        "key_press",
        "key_combo",
        "if_text_present",
        "loop_until_text",
        "close_game",
    ];

    for wf in &workflows {
        assert_eq!(wf.reference_resolution.width, 2560);
        assert_eq!(wf.reference_resolution.height, 1440);
        assert!(!wf.tasks.is_empty());
        for t in &wf.tasks {
            let mut steps = Vec::new();
            collect_workflow_steps(&t.steps, &mut steps);
            for s in steps {
                assert!(
                    valid_actions.contains(&s.action.as_str()),
                    "unknown action {}",
                    s.action
                );
                if let Some(roi) = s.roi {
                    assert_valid_roi(roi, &wf.game_id);
                }
                if let Some(pos) = s.pos {
                    assert!((0.0..=1.0).contains(&pos[0]) && (0.0..=1.0).contains(&pos[1]));
                }
                if let Some(pos) = s.fallback_pos {
                    assert!((0.0..=1.0).contains(&pos[0]) && (0.0..=1.0).contains(&pos[1]));
                }
            }
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_vision_zncc_2k_and_cross_resolution() {
    let dir = temp_project_dir("vision");
    let tpl_path = dir.join("templates").join("测试模板.png");

    // 构造 2560x1440 合成图像并在 (1900, 1100) 绘制 80x40 图案
    let mut img_2k = RgbaImage::from_pixel(2560, 1440, Rgba([22, 24, 30, 255]));
    draw_synthetic_pattern(&mut img_2k, 1900, 1100, 80, 40);

    let tpl = image::imageops::crop_imm(&img_2k, 1900, 1100, 80, 40).to_image();
    tpl.save(&tpl_path).unwrap();
    save_template_meta(
        &tpl_path,
        &TemplateMeta {
            ref_width: 2560,
            ref_height: 1440,
            roi: Some([0.70, 0.70, 0.90, 0.90]),
            threshold: 0.85,
        },
    )
    .unwrap();

    let vision = VisionEngine::new();
    let res_2k = vision.find_template(&img_2k, &tpl_path, None, None).unwrap();
    assert!(res_2k.found, "2K exact match should succeed, score={}", res_2k.score);
    assert!((res_2k.center_px[0] as i32 - 1940).abs() <= 2);
    assert!((res_2k.center_px[1] as i32 - 1120).abs() <= 2);

    // 跨分辨率缩放测试：2560x1440 -> 1920x1080
    let img_1080p = image::imageops::resize(
        &img_2k,
        1920,
        1080,
        image::imageops::FilterType::Triangle,
    );
    let res_1080p = vision
        .find_template(&img_1080p, &tpl_path, None, Some(0.80))
        .unwrap();
    assert!(
        res_1080p.found,
        "1080p cross-res match should succeed, score={}",
        res_1080p.score
    );
    assert!((res_1080p.center_norm[0] - res_2k.center_norm[0]).abs() < 0.02);

    let (cropped, (ox, oy)) = crop_normalized_roi(&img_2k, Some([0.5, 0.5, 0.75, 0.75]));
    assert_eq!((ox, oy), (1280, 720));
    assert_eq!((cropped.width(), cropped.height()), (640, 360));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_winrt_ocr_available_and_mock_captcha_pause() {
    let ocr_available = VisionEngine::is_winrt_ocr_available();
    if std::env::var_os("CI").is_none() && std::env::var_os("GITHUB_ACTIONS").is_none() {
        assert!(ocr_available, "Windows 简体中文 WinRT OCR 应当可用");
    }

    let mock_vision = VisionEngine::with_mock_ocr(Arc::new(|_img| {
        Ok(vec![
            OcrItem {
                text: "请完成安全验证后继续".into(),
                score: 0.99,
                box_px: [100, 100, 300, 140],
                center_px: [200, 120],
            },
            OcrItem {
                text: "点击进入".into(),
                score: 0.96,
                box_px: [1200, 1200, 1360, 1260],
                center_px: [1280, 1230],
            },
        ])
    }));

    let img = RgbaImage::from_pixel(2560, 1440, Rgba([0, 0, 0, 255]));
    let captcha = mock_vision.detect_human_verification(&img).unwrap();
    assert_eq!(captcha.as_deref(), Some("安全验证"));

    let found = mock_vision
        .find_text(&img, &["点击进入".into()], None, 0.6, "contains")
        .unwrap();
    assert!(found.found);
    assert!((found.center_norm[0] - 0.5).abs() < 0.01);
}

#[test]
fn test_workflow_engine_actions_and_stop_and_captcha_pause() {
    let dir = temp_project_dir("engine");
    let capturer = Arc::new(FakeCapturer {
        image: RgbaImage::from_pixel(2560, 1440, Rgba([10, 10, 10, 255])),
    });
    let driver = Arc::new(DryRunInputDriver::new(None));
    let input: Arc<dyn InputDriver> = driver.clone();

    let call_counter = Arc::new(AtomicUsize::new(0));
    let cnt_clone = Arc::clone(&call_counter);
    let vision = Arc::new(VisionEngine::with_mock_ocr(Arc::new(move |_img| {
        let n = cnt_clone.fetch_add(1, Ordering::SeqCst);
        if n < 2 {
            Ok(vec![OcrItem {
                text: "一键领取".into(),
                score: 0.95,
                box_px: [2000, 1200, 2200, 1260],
                center_px: [2100, 1230],
            }])
        } else {
            Ok(vec![OcrItem {
                text: "已全部领取".into(),
                score: 0.95,
                box_px: [2000, 1200, 2200, 1260],
                center_px: [2100, 1230],
            }])
        }
    })));

    let engine = WorkflowEngine::new(capturer, input, vision);
    let stop_event = Arc::new(AtomicBool::new(false));
    let pause_gate = PauseGate::new();

    let mut ctx = WorkflowContext {
        game_id: "genshin".into(),
        game_display_name: "原神".into(),
        module_version: "1.0.0".into(),
        process_name: "YuanShen.exe".into(),
        title_keywords: vec!["原神".into()],
        exe_path: String::new(),
        window_rect: Some(WindowRect {
            left: 0,
            top: 0,
            width: 2560,
            height: 1440,
            hwnd: 0,
            title: "原神".into(),
            pid: 0,
            is_elevated: false,
        }),
        stop_event: Arc::clone(&stop_event),
        pause_gate: pause_gate.clone(),
        dry_run: true,
        templates_dir: dir.join("templates"),
        diagnostics_dir: None,
        diagnostics_config: DiagnosticsConfig::default(),
        ocr_min_score: 0.55,
        template_threshold: 0.80,
        step_delay_ms: 10,
        log_fn: Arc::new(|_| {}),
        status_fn: Arc::new(|_, _| {}),
    };

    let task = WorkflowTask {
        id: "t1".into(),
        name: "测试流程".into(),
        description: String::new(),
        default_enabled: true,
        steps: vec![
            WorkflowStep {
                action: "click_template".into(),
                seconds: None,
                timeout: Some(1.0),
                texts: vec![],
                roi: None,
                template: Some("genshin/missing.png".into()),
                fallback_text: vec!["一键领取".into()],
                fallback_pos: None,
                pos: None,
                key: None,
                keys: vec![],
                optional: false,
                force: None,
                button: None,
                clicks: None,
                match_mode: None,
                threshold: None,
                then: vec![],
                else_steps: vec![],
                max_iterations: None,
                stop_texts: vec![],
                steps: vec![],
            },
            WorkflowStep {
                action: "loop_until_text".into(),
                seconds: None,
                timeout: None,
                texts: vec![],
                roi: None,
                template: None,
                fallback_text: vec![],
                fallback_pos: None,
                pos: None,
                key: None,
                keys: vec![],
                optional: false,
                force: None,
                button: None,
                clicks: None,
                match_mode: None,
                threshold: None,
                then: vec![],
                else_steps: vec![],
                max_iterations: Some(5),
                stop_texts: vec!["已全部领取".into()],
                steps: vec![WorkflowStep {
                    action: "wait".into(),
                    seconds: Some(0.02),
                    timeout: None,
                    texts: vec![],
                    roi: None,
                    template: None,
                    fallback_text: vec![],
                    fallback_pos: None,
                    pos: None,
                    key: None,
                    keys: vec![],
                    optional: false,
                    force: None,
                    button: None,
                    clicks: None,
                    match_mode: None,
                    threshold: None,
                    then: vec![],
                    else_steps: vec![],
                    max_iterations: None,
                    stop_texts: vec![],
                    steps: vec![],
                }],
            },
        ],
    };

    engine.run_task(&mut ctx, &task).unwrap();
    assert!(!driver.recorded.lock().unwrap().is_empty());

    // 测试 stop_event 立即中断
    stop_event.store(true, Ordering::SeqCst);
    let stopped_res = engine.run_task(&mut ctx, &task);
    assert!(stopped_res.is_err());
    assert_eq!(stopped_res.unwrap_err().to_string(), "STOPPED_BY_USER");

    // 测试人机验证触发 PausedForUser 并可通过 resume 恢复
    stop_event.store(false, Ordering::SeqCst);
    let seq_capturer = Arc::new(SequenceCapturer {
        images: vec![
            RgbaImage::from_pixel(2560, 1440, Rgba([0, 0, 0, 255])),
            RgbaImage::from_pixel(2560, 1440, Rgba([1, 1, 1, 255])),
        ],
        idx: AtomicUsize::new(0),
    });
    let cap_call = Arc::new(AtomicUsize::new(0));
    let cap_call_c = Arc::clone(&cap_call);
    let captcha_vision = Arc::new(VisionEngine::with_mock_ocr(Arc::new(move |_img| {
        let n = cap_call_c.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            Ok(vec![OcrItem {
                text: "拖动下方滑块".into(),
                score: 0.99,
                box_px: [100, 100, 300, 130],
                center_px: [200, 115],
            }])
        } else {
            Ok(vec![OcrItem {
                text: "点击进入".into(),
                score: 0.99,
                box_px: [100, 100, 300, 130],
                center_px: [200, 115],
            }])
        }
    })));
    let statuses = Arc::new(std::sync::Mutex::new(Vec::<EngineStatus>::new()));
    let statuses_c = Arc::clone(&statuses);
    let gate_c = pause_gate.clone();
    let mut ctx2 = WorkflowContext {
        game_id: "genshin".into(),
        game_display_name: "原神".into(),
        module_version: "1.0.0".into(),
        process_name: "YuanShen.exe".into(),
        title_keywords: vec![],
        exe_path: String::new(),
        window_rect: Some(WindowRect {
            left: 0,
            top: 0,
            width: 2560,
            height: 1440,
            hwnd: 0,
            title: "原神".into(),
            pid: 0,
            is_elevated: false,
        }),
        stop_event: Arc::clone(&stop_event),
        pause_gate: pause_gate.clone(),
        dry_run: true,
        templates_dir: dir.join("templates"),
        diagnostics_dir: None,
        diagnostics_config: DiagnosticsConfig::default(),
        ocr_min_score: 0.55,
        template_threshold: 0.80,
        step_delay_ms: 0,
        log_fn: Arc::new(|_| {}),
        status_fn: Arc::new(move |st, _| {
            statuses_c.lock().unwrap().push(st);
            if st == EngineStatus::PausedForUser {
                gate_c.resume();
            }
        }),
    };
    let engine2 = WorkflowEngine::new(
        seq_capturer,
        Arc::new(DryRunInputDriver::new(None)),
        captcha_vision,
    );
    let wait_step = WorkflowTask {
        id: "captcha_test".into(),
        name: "验证码暂停测试".into(),
        description: String::new(),
        default_enabled: true,
        steps: vec![WorkflowStep {
            action: "wait_text".into(),
            seconds: None,
            timeout: Some(2.0),
            texts: vec!["点击进入".into()],
            roi: None,
            template: None,
            fallback_text: vec![],
            fallback_pos: None,
            pos: None,
            key: None,
            keys: vec![],
            optional: false,
            force: None,
            button: None,
            clicks: None,
            match_mode: None,
            threshold: None,
            then: vec![],
            else_steps: vec![],
            max_iterations: None,
            stop_texts: vec![],
            steps: vec![],
        }],
    };
    engine2.run_task(&mut ctx2, &wait_step).unwrap();
    assert!(statuses.lock().unwrap().contains(&EngineStatus::PausedForUser));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_orchestrator_dry_run_power_suppression_and_history() {
    assert!(!should_execute_power_action("shutdown", true));
    assert!(!should_execute_power_action("none", false));
    assert!(should_execute_power_action("lock", false));

    let dir = temp_project_dir("orch");
    let mut paths = ProjectPaths::from_root(&dir);
    paths.registry_dir = real_project_root().join("registry");

    install_from_catalog(&paths, "genshin", Some("local")).unwrap();
    let mut cfg = load_config(&paths).unwrap();
    cfg.general.dry_run = true;
    cfg.general.post_run_action = "shutdown".into();
    // 只启用 close_game（在 dry_run 下无需启动游戏窗口即可跑完）
    cfg.games.get_mut("genshin").unwrap().enabled_tasks = vec!["close_game".into()];

    let orch = DailyOrchestrator::new(paths.clone());
    let capturer: Arc<dyn CaptureBackend> = Arc::new(FakeCapturer {
        image: RgbaImage::from_pixel(2560, 1440, Rgba([0, 0, 0, 255])),
    });
    let vision = Arc::new(VisionEngine::with_mock_ocr(Arc::new(|_| Ok(vec![]))));

    let status = orch.run_blocking_with_backends(cfg, None, true, capturer, vision, false);
    assert_eq!(status, EngineStatus::Completed);

    let hist = load_history(&paths);
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].game_id, "genshin");
    assert_eq!(hist[0].status, "completed");

    let _ = std::fs::remove_dir_all(&dir);
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

fn build_test_zip(dest: &Path, entries: &[(&str, &[u8])]) {
    let mut buf: Vec<u8> = Vec::new();
    struct CentralDirRecord {
        name: Vec<u8>,
        crc: u32,
        size: u32,
        offset: u32,
    }
    let mut records = Vec::with_capacity(entries.len());

    for (raw_name, data) in entries {
        let name = raw_name.as_bytes().to_vec();
        let nlen = name.len() as u16;
        let crc = crc32_ieee(data);
        let size = data.len() as u32;
        let offset = buf.len() as u32;

        // Local file header (UTF-8 flag 0x0800, STORED compression 0)
        buf.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&0x0800u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&crc.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&nlen.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&name);
        buf.extend_from_slice(data);

        records.push(CentralDirRecord {
            name,
            crc,
            size,
            offset,
        });
    }

    let cd_offset = buf.len() as u32;
    for rec in &records {
        let nlen = rec.name.len() as u16;
        buf.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&0x0800u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&rec.crc.to_le_bytes());
        buf.extend_from_slice(&rec.size.to_le_bytes());
        buf.extend_from_slice(&rec.size.to_le_bytes());
        buf.extend_from_slice(&nlen.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&rec.offset.to_le_bytes());
        buf.extend_from_slice(&rec.name);
    }
    let cd_size = (buf.len() as u32) - cd_offset;
    let count = records.len() as u16;

    buf.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&count.to_le_bytes());
    buf.extend_from_slice(&count.to_le_bytes());
    buf.extend_from_slice(&cd_size.to_le_bytes());
    buf.extend_from_slice(&cd_offset.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());

    std::fs::write(dest, buf).unwrap();
}

fn build_malicious_zip_with_traversal(dest: &Path) {
    // 构造只含单一条目 "../evil.txt" (STORED, 0 bytes) 的最小合法 ZIP，用于测试 Zip Slip 拦截
    build_test_zip(dest, &[("../evil.txt", b"")]);
}

fn sample_module_yaml(id: &str) -> String {
    format!(
        "id: {id}\nname: 测试组件 ({id})\ndisplay_name: 测试组件\nversion: \"1.0.0\"\nprocess_name: TestGame.exe\nworkflow_file: workflow.yaml\n"
    )
}

fn sample_workflow_yaml(id: &str) -> String {
    format!(
        "game_id: {id}\ndisplay_name: 测试组件\nserver: cn_official\nprocess_name: TestGame.exe\nreference_resolution:\n  width: 2560\n  height: 1440\ntasks:\n  - id: daily\n    name: 每日测试\n    default_enabled: true\n    steps:\n      - action: wait\n        seconds: 0.1\n"
    )
}

#[test]
fn test_module_security_rejects_executables_and_scripts_and_cleans_temp() {
    let dir = temp_project_dir("module_whitelist");
    let paths = ProjectPaths::from_root(&dir);

    let mod_yaml = sample_module_yaml("safe_demo");
    let wf_yaml = sample_workflow_yaml("safe_demo");

    let disallowed_entries = [
        "evil.exe",
        "helper.dll",
        "run.bat",
        "run.cmd",
        "payload.ps1",
        "drop.vbs",
        "setup.msi",
        "hack.py",
        "inject.js",
        "workflow.yaml.exe",
        "no_extension",
    ];

    for bad_name in disallowed_entries {
        let zip_path = dir.join(format!("bad_{}.zip", bad_name.replace('.', "_")));
        build_test_zip(
            &zip_path,
            &[
                ("module.yaml", mod_yaml.as_bytes()),
                ("workflow.yaml", wf_yaml.as_bytes()),
                (bad_name, b"malicious payload"),
            ],
        );

        let err = install_from_zip(&paths, &zip_path)
            .expect_err(&format!("expected disallowed file '{}' to be rejected", bad_name));
        let msg = err.to_string();
        assert!(
            msg.contains("仅允许") || msg.contains("不允许"),
            "expected clear Chinese whitelist error for '{}', got: {}",
            bad_name,
            msg
        );

        assert!(
            !paths.modules_dir.join("safe_demo").exists(),
            "rejected package '{}' must not install module dir",
            bad_name
        );
        assert_no_module_temp_leftovers(&paths.modules_dir);
        let cfg = load_config(&paths).unwrap();
        assert!(
            !cfg.games.contains_key("safe_demo"),
            "rejected package '{}' must not register game in config",
            bad_name
        );
    }

    // 验证所有声明式白名单扩展名（含大写扩展名与模板图片）均可正常安装
    let good_zip = dir.join("good_all_allowed.zip");
    build_test_zip(
        &good_zip,
        &[
            ("module.yaml", mod_yaml.as_bytes()),
            ("workflow.yaml", wf_yaml.as_bytes()),
            ("extra.yml", b"note: ok\n"),
            ("meta.json", b"{}"),
            ("README.md", b"# Safe Demo"),
            ("notes.txt", b"hello"),
            ("preview.png", b"png-bytes"),
            ("banner.jpg", b"jpg-bytes"),
            ("cover.jpeg", b"jpeg-bytes"),
            ("templates/safe_demo/icon.PNG", b"png-upper"),
        ],
    );

    let installed = install_from_zip(&paths, &good_zip)
        .expect("package with only whitelisted declarative and image files should install");
    assert_eq!(installed.id, "safe_demo");
    assert!(paths.modules_dir.join("safe_demo").join("module.yaml").is_file());
    assert!(paths.modules_dir.join("safe_demo").join("extra.yml").is_file());
    assert!(paths.modules_dir.join("safe_demo").join("meta.json").is_file());
    assert!(paths.modules_dir.join("safe_demo").join("README.md").is_file());
    assert!(paths.modules_dir.join("safe_demo").join("notes.txt").is_file());
    assert!(paths.modules_dir.join("safe_demo").join("preview.png").is_file());
    assert!(paths.modules_dir.join("safe_demo").join("banner.jpg").is_file());
    assert!(paths.modules_dir.join("safe_demo").join("cover.jpeg").is_file());
    assert!(paths
        .templates_dir
        .join("safe_demo")
        .join("icon.PNG")
        .is_file());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_module_catalog_install_uninstall_and_security() {
    let dir = temp_project_dir("modules");
    let mut paths = ProjectPaths::from_root(&dir);
    paths.registry_dir = real_project_root().join("registry");

    // 1. 初始状态未预装任何组件
    assert!(list_installed_modules_info(&paths).is_empty());
    assert!(load_all_workflows(&paths).unwrap().is_empty());

    // 2. 读取本地预设组件源目录
    let catalog = get_catalog(&paths, Some("local")).expect("catalog should load");
    assert_eq!(catalog.modules.len(), 3);
    assert!(catalog.modules.iter().all(|m| !m.installed));

    // 3. 安装 starrail 组件并自动注册到 user_config.yaml
    let installed =
        install_from_catalog(&paths, "starrail", Some("local")).expect("install starrail");
    assert_eq!(installed.id, "starrail");
    assert!(paths.modules_dir.join("starrail").join("module.yaml").is_file());
    assert!(paths.modules_dir.join("starrail").join("workflow.yaml").is_file());

    let infos = list_installed_modules_info(&paths);
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].manifest.id, "starrail");
    assert!(infos[0].tasks_count >= 5);

    let cfg = load_config(&paths).unwrap();
    assert!(cfg.games.contains_key("starrail"));
    assert!(!cfg.games.contains_key("genshin"));

    let workflows = load_all_workflows(&paths).unwrap();
    assert_eq!(workflows.len(), 1);
    assert_eq!(workflows[0].game_id, "starrail");

    // 4. 卸载 starrail 组件并从配置清理
    let cfg_after = uninstall_module(&paths, "starrail", false).expect("uninstall starrail");
    assert!(!cfg_after.games.contains_key("starrail"));
    assert!(!paths.modules_dir.join("starrail").exists());
    assert!(list_installed_modules_info(&paths).is_empty());

    // 5. 安全校验：拒绝路径穿越 (Zip Slip) 恶意压缩包
    let bad_zip = dir.join("evil.zip");
    build_malicious_zip_with_traversal(&bad_zip);
    let err = install_from_zip(&paths, &bad_zip).unwrap_err();
    assert!(
        err.to_string().contains("不安全") || err.to_string().contains("校验"),
        "unexpected error: {}",
        err
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_data_layout_dev_mode_uses_repo_root() {
    let repo_root = real_project_root();
    let paths = ProjectPaths::resolve(Some(repo_root.clone()));
    assert!(paths.is_dev_mode);
    assert!(!paths.using_fallback_data_dir);
    assert_eq!(paths.install_dir, repo_root);
    assert_eq!(paths.data_dir, repo_root);
    assert_eq!(paths.root, repo_root);
    assert_eq!(paths.diagnostics_dir, repo_root.join("diagnostics"));
}

#[test]
fn test_data_layout_writable_install_dir_persists_in_place() {
    let base = std::env::temp_dir().join(format!(
        "mihoyo_runner_test_writable_install_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let install_dir = base.join("install");
    let fallback_dir = base.join("fallback");
    std::fs::create_dir_all(install_dir.join("config")).unwrap();
    std::fs::write(
        install_dir.join("config").join("default_config.yaml"),
        "server: cn_official\nbackend_port: 17409\nregistry_url: local\n",
    )
    .unwrap();

    let paths = ProjectPaths::resolve_for_install_dir(&install_dir, &fallback_dir);
    assert!(!paths.is_dev_mode);
    assert!(!paths.using_fallback_data_dir);
    assert_eq!(paths.install_dir, install_dir);
    assert_eq!(paths.data_dir, install_dir);
    assert_eq!(paths.diagnostics_dir, install_dir.join("diagnostics"));

    let mut cfg = load_config(&paths).expect("load_config should succeed in writable install dir");
    cfg.general.dry_run = false;
    save_config(&paths, &cfg).expect("save_config should succeed in writable install dir");

    append_history(
        &paths,
        HistoryRecord {
            date: "2026-12-15".into(),
            timestamp: "2026-12-15 17:00:00".into(),
            game_id: "starrail".into(),
            display_name: "崩坏：星穹铁道".into(),
            status: "completed".into(),
            dry_run: false,
            duration_secs: 2.0,
            completed_tasks: vec!["daily".into()],
            message: "ok".into(),
        },
    )
    .expect("append_history should succeed in writable install dir");

    assert!(install_dir.join("config").join("user_config.yaml").is_file());
    assert!(install_dir.join("config").join("history.json").is_file());
    assert!(!fallback_dir.exists(), "fallback dir must not be created when install dir is writable");

    for dir_to_check in [&install_dir, &install_dir.join("config")] {
        for entry in std::fs::read_dir(dir_to_check).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            assert!(
                !name.starts_with(".mdr_write_probe_"),
                "probe file should not remain: {}",
                name
            );
        }
    }

    let _ = std::fs::remove_dir_all(&base);
}

struct AclTestDir {
    base: PathBuf,
    install_dir: PathBuf,
    fallback_dir: PathBuf,
}

impl AclTestDir {
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "mihoyo_runner_test_{}_{}",
            name,
            std::process::id()
        ));
        // Clear any leftover deny ACL before removing a stale directory from a crashed run.
        let _ = std::process::Command::new("icacls.exe")
            .arg(&base)
            .args(["/remove:d", "*S-1-1-0", "/T"])
            .output();
        let _ = std::fs::remove_dir_all(&base);
        let install_dir = base.join("install");
        let fallback_dir = base.join("fallback");
        std::fs::create_dir_all(&install_dir).unwrap();
        Self {
            base,
            install_dir,
            fallback_dir,
        }
    }

    fn deny_write(&self, recursive: bool) {
        let perm = if recursive {
            "*S-1-1-0:(OI)(CI)(WD,AD)"
        } else {
            "*S-1-1-0:(WD,AD)"
        };
        let out = std::process::Command::new("icacls.exe")
            .arg(&self.install_dir)
            .args(["/deny", perm])
            .output()
            .expect("failed to execute icacls.exe");
        assert!(
            out.status.success(),
            "icacls /deny failed: stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

impl Drop for AclTestDir {
    fn drop(&mut self) {
        let _ = std::process::Command::new("icacls.exe")
            .arg(&self.base)
            .args(["/remove:d", "*S-1-1-0", "/T"])
            .output();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[test]
fn test_data_layout_readonly_install_dir_falls_back_safely() {
    let fixture = AclTestDir::new("readonly_fallback");
    std::fs::create_dir_all(fixture.install_dir.join("config")).unwrap();
    std::fs::write(
        fixture.install_dir.join("config").join("default_config.yaml"),
        "server: cn_official\nbackend_port: 18888\nregistry_url: local\n",
    )
    .unwrap();

    fixture.deny_write(true);

    let mut paths = ProjectPaths::resolve_for_install_dir(&fixture.install_dir, &fixture.fallback_dir);
    assert!(!paths.is_dev_mode);
    assert!(
        paths.using_fallback_data_dir,
        "read-only install dir must trigger fallback"
    );
    assert_eq!(paths.install_dir, fixture.install_dir);
    assert_eq!(paths.data_dir, fixture.fallback_dir);
    assert_eq!(
        paths.default_config_path,
        fixture.install_dir.join("config").join("default_config.yaml")
    );
    assert_eq!(
        paths.user_config_path,
        fixture.fallback_dir.join("config").join("user_config.yaml")
    );
    assert_eq!(
        paths.diagnostics_dir,
        fixture.fallback_dir.join("diagnostics")
    );

    let mut cfg = load_config(&paths).expect("load_config should copy default_config into fallback dir");
    assert_eq!(cfg.backend_port, 18888);
    cfg.general.dry_run = false;
    save_config(&paths, &cfg).expect("save_config should write into fallback dir");

    append_history(
        &paths,
        HistoryRecord {
            date: "2026-12-15".into(),
            timestamp: "2026-12-15 17:05:00".into(),
            game_id: "genshin".into(),
            display_name: "原神".into(),
            status: "completed".into(),
            dry_run: false,
            duration_secs: 1.0,
            completed_tasks: vec![],
            message: "ok".into(),
        },
    )
    .expect("append_history should write into fallback dir");

    paths.registry_dir = real_project_root().join("registry");
    let manifest = install_from_catalog(&paths, "genshin", None)
        .expect("install_from_catalog should install into fallback dir");
    assert_eq!(manifest.id, "genshin");

    assert!(fixture.fallback_dir.join("config").join("user_config.yaml").is_file());
    assert!(fixture.fallback_dir.join("config").join("history.json").is_file());
    assert!(fixture
        .fallback_dir
        .join("modules")
        .join("genshin")
        .join("module.yaml")
        .is_file());
    assert!(!fixture.install_dir.join("config").join("user_config.yaml").exists());
    assert!(!fixture.install_dir.join("modules").exists());
}

#[test]
fn test_data_layout_protected_root_with_writable_data_subdirs_stays_in_install_dir() {
    let fixture = AclTestDir::new("protected_root_writable_subdirs");
    for sub in ["config", "modules", "templates", "diagnostics"] {
        std::fs::create_dir_all(fixture.install_dir.join(sub)).unwrap();
    }
    std::fs::write(
        fixture.install_dir.join("config").join("default_config.yaml"),
        "server: cn_official\nbackend_port: 17409\nregistry_url: local\n",
    )
    .unwrap();

    // Deny write only on the root folder itself (mimics Program Files with writable data subdirs).
    fixture.deny_write(false);

    let paths = ProjectPaths::resolve_for_install_dir(&fixture.install_dir, &fixture.fallback_dir);
    assert!(!paths.is_dev_mode);
    assert!(
        !paths.using_fallback_data_dir,
        "protected root with writable data subdirs should stay in install dir"
    );
    assert_eq!(paths.data_dir, fixture.install_dir);

    let mut cfg = load_config(&paths).expect("load_config should succeed in writable config subdir");
    cfg.general.dry_run = false;
    save_config(&paths, &cfg).expect("save_config should succeed in writable config subdir");
    assert!(fixture.install_dir.join("config").join("user_config.yaml").is_file());
    assert!(!fixture.fallback_dir.exists());
}

#[tokio::test]
async fn test_env_endpoint_exposes_data_and_diagnostics_dirs() {
    let fixture = AclTestDir::new("env_endpoint");
    fixture.deny_write(true);

    let paths = ProjectPaths::resolve_for_install_dir(&fixture.install_dir, &fixture.fallback_dir);
    let expected_install = paths.install_dir.to_string_lossy().to_string();
    let expected_data = paths.data_dir.to_string_lossy().to_string();
    let expected_diag = paths.diagnostics_dir.to_string_lossy().to_string();

    let state = ApiState::new(
        paths.clone(),
        "test".into(),
        Arc::new(DailyOrchestrator::new(paths)),
    );
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /api/env HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    srv.abort();

    let text = String::from_utf8(raw).unwrap();
    let (headers, body) = text.split_once("\r\n\r\n").expect("valid HTTP response");
    assert!(headers.starts_with("HTTP/1.1 200 OK"), "headers: {}", headers);

    let json: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(json["project_root"].as_str(), Some(expected_install.as_str()));
    assert_eq!(json["install_dir"].as_str(), Some(expected_install.as_str()));
    assert_eq!(json["data_dir"].as_str(), Some(expected_data.as_str()));
    assert_eq!(json["diagnostics_dir"].as_str(), Some(expected_diag.as_str()));
    assert_eq!(json["is_dev_mode"].as_bool(), Some(false));
    assert_eq!(json["using_fallback_data_dir"].as_bool(), Some(true));
}

async fn send_http_json(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    json_body: Option<&serde_json::Value>,
) -> (u16, serde_json::Value) {
    let body_str = json_body
        .map(|v| serde_json::to_string(v).unwrap())
        .unwrap_or_default();
    let req = if json_body.is_some() {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body_str.len(),
            body_str
        )
    } else {
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
    };

    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();

    let text = String::from_utf8(raw).unwrap();
    let (headers, body) = text.split_once("\r\n\r\n").expect("valid HTTP response");
    let status_line = headers.lines().next().unwrap_or("");
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let parsed: serde_json::Value = serde_json::from_str(body)
        .unwrap_or_else(|e| panic!("invalid JSON response ({}): {} | body={}", status_code, e, body));
    (status_code, parsed)
}

fn assert_no_module_temp_leftovers(modules_dir: &Path) {
    if !modules_dir.is_dir() {
        return;
    }
    let leftovers: Vec<String> = std::fs::read_dir(modules_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with(".staging_") || name.starts_with(".download_"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "unexpected temp leftovers in modules_dir: {:?}",
        leftovers
    );
}

#[tokio::test]
async fn test_remote_registry_http_e2e_install_uninstall_and_security() {
    let dir = temp_project_dir("http_registry_e2e");
    let paths = ProjectPaths::from_root(&dir);

    let pkg_dir = dir.join("mock_packages");
    std::fs::create_dir_all(&pkg_dir).unwrap();

    let demo_zip_path = pkg_dir.join("demo_game.zip");
    let evil_script_zip_path = pkg_dir.join("evil_script.zip");
    let evil_slip_zip_path = pkg_dir.join("evil_slip.zip");

    let demo_mod_yaml = sample_module_yaml("demo_game");
    let demo_wf_yaml = sample_workflow_yaml("demo_game");
    build_test_zip(
        &demo_zip_path,
        &[
            ("module.yaml", demo_mod_yaml.as_bytes()),
            ("workflow.yaml", demo_wf_yaml.as_bytes()),
            ("README.md", b"# Demo Game"),
            ("templates/demo_game/icon.png", b"\x89PNG\r\n\x1a\n"),
        ],
    );

    let evil_mod_yaml = sample_module_yaml("evil_script");
    let evil_wf_yaml = sample_workflow_yaml("evil_script");
    build_test_zip(
        &evil_script_zip_path,
        &[
            ("module.yaml", evil_mod_yaml.as_bytes()),
            ("workflow.yaml", evil_wf_yaml.as_bytes()),
            ("tools/run.ps1", b"Write-Host 'evil'"),
        ],
    );

    build_test_zip(
        &evil_slip_zip_path,
        &[("../escaped.yaml", b"pwned: true\n")],
    );

    let demo_bytes = Arc::new(std::fs::read(&demo_zip_path).unwrap());
    let evil_script_bytes = Arc::new(std::fs::read(&evil_script_zip_path).unwrap());
    let evil_slip_bytes = Arc::new(std::fs::read(&evil_slip_zip_path).unwrap());

    let index_json = Arc::new(serde_json::json!({
        "schema_version": 1,
        "registry_name": "回环模拟组件源",
        "updated_at": "2026-12-15",
        "modules": [
            {
                "id": "demo_game",
                "name": "示例游戏",
                "display_name": "示例游戏",
                "version": "1.0.0",
                "process_name": "TestGame.exe",
                "download_url": "packages/demo_game.zip"
            },
            {
                "id": "evil_script",
                "name": "恶意脚本包",
                "display_name": "恶意脚本包",
                "version": "1.0.0",
                "process_name": "TestGame.exe",
                "download_url": "packages/evil_script.zip"
            },
            {
                "id": "evil_slip",
                "name": "路径穿越包",
                "display_name": "路径穿越包",
                "version": "1.0.0",
                "process_name": "TestGame.exe",
                "download_url": "packages/evil_slip.zip"
            }
        ]
    }));

    let mock_router = axum::Router::new()
        .route(
            "/registry/index.json",
            axum::routing::get({
                let idx = Arc::clone(&index_json);
                move || async move { axum::Json((*idx).clone()) }
            }),
        )
        .route(
            "/registry/packages/demo_game.zip",
            axum::routing::get({
                let data = Arc::clone(&demo_bytes);
                move || async move { (*data).clone() }
            }),
        )
        .route(
            "/registry/packages/evil_script.zip",
            axum::routing::get({
                let data = Arc::clone(&evil_script_bytes);
                move || async move { (*data).clone() }
            }),
        )
        .route(
            "/registry/packages/evil_slip.zip",
            axum::routing::get({
                let data = Arc::clone(&evil_slip_bytes);
                move || async move { (*data).clone() }
            }),
        );

    let mock_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    let mock_srv = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, mock_router).await;
    });

    let mock_registry_url = format!("http://{}/registry/index.json", mock_addr);
    let mut cfg = AppConfig::default();
    cfg.registry_url = mock_registry_url.clone();
    save_config(&paths, &cfg).unwrap();

    let state = ApiState::new(
        paths.clone(),
        "test".into(),
        Arc::new(DailyOrchestrator::new(paths.clone())),
    );
    let app = build_router(state);
    let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = api_listener.local_addr().unwrap();
    let api_srv = tokio::spawn(async move {
        let _ = axum::serve(api_listener, app).await;
    });

    // 1. 拉取远程目录索引
    let (status, catalog) = send_http_json(api_addr, "GET", "/api/modules/catalog", None).await;
    assert_eq!(status, 200, "catalog response: {:?}", catalog);
    assert_eq!(catalog["registry_url"].as_str(), Some(mock_registry_url.as_str()));
    let catalog_mods = catalog["modules"].as_array().unwrap();
    assert_eq!(catalog_mods.len(), 3);
    assert!(catalog_mods.iter().all(|m| m["installed"].as_bool() == Some(false)));

    // 2. 远程下载并安装合规组件 demo_game
    let (status, install_res) = send_http_json(
        api_addr,
        "POST",
        "/api/modules/install",
        Some(&serde_json::json!({ "module_id": "demo_game" })),
    )
    .await;
    assert_eq!(status, 200, "install demo_game failed: {:?}", install_res);
    assert!(paths.modules_dir.join("demo_game").join("module.yaml").is_file());
    assert!(paths.modules_dir.join("demo_game").join("workflow.yaml").is_file());
    assert!(paths.templates_dir.join("demo_game").join("icon.png").is_file());
    let cfg_after_install = load_config(&paths).unwrap();
    assert!(cfg_after_install.games.contains_key("demo_game"));
    assert_no_module_temp_leftovers(&paths.modules_dir);

    // 3. 查询已安装组件列表
    let (status, installed_res) =
        send_http_json(api_addr, "GET", "/api/modules/installed", None).await;
    assert_eq!(status, 200);
    let installed_mods = installed_res["modules"].as_array().unwrap();
    assert_eq!(installed_mods.len(), 1);
    assert_eq!(installed_mods[0]["id"].as_str(), Some("demo_game"));

    // 4. 拒绝夹带 .ps1 脚本的恶意远程组件并清理临时文件
    let (status, evil_script_res) = send_http_json(
        api_addr,
        "POST",
        "/api/modules/install",
        Some(&serde_json::json!({ "module_id": "evil_script" })),
    )
    .await;
    assert_eq!(status, 400, "expected 400 for evil_script: {:?}", evil_script_res);
    let err_msg = evil_script_res["error"].as_str().unwrap_or("");
    assert!(
        err_msg.contains("仅允许") || err_msg.contains("不允许"),
        "unexpected error message for evil_script: {}",
        err_msg
    );
    assert!(!paths.modules_dir.join("evil_script").exists());
    assert_no_module_temp_leftovers(&paths.modules_dir);

    // 5. 拒绝 Zip Slip 路径穿越包并清理临时文件
    let (status, evil_slip_res) = send_http_json(
        api_addr,
        "POST",
        "/api/modules/install",
        Some(&serde_json::json!({ "module_id": "evil_slip" })),
    )
    .await;
    assert_eq!(status, 400, "expected 400 for evil_slip: {:?}", evil_slip_res);
    let slip_msg = evil_slip_res["error"].as_str().unwrap_or("");
    assert!(
        slip_msg.contains("不安全"),
        "unexpected error message for evil_slip: {}",
        slip_msg
    );
    assert!(!dir.join("escaped.yaml").exists());
    assert!(!paths.modules_dir.join("escaped.yaml").exists());
    assert_no_module_temp_leftovers(&paths.modules_dir);

    // 6. 通过 /api/modules/import 拉取恶意远程 URL 同样被拦截并清理临时下载包
    let remote_evil_url = format!("http://{}/registry/packages/evil_script.zip", mock_addr);
    let (status, import_evil_res) = send_http_json(
        api_addr,
        "POST",
        "/api/modules/import",
        Some(&serde_json::json!({ "source": remote_evil_url })),
    )
    .await;
    assert_eq!(status, 400, "expected 400 for remote evil import: {:?}", import_evil_res);
    assert_no_module_temp_leftovers(&paths.modules_dir);

    // 7. 卸载 demo_game 并清理模板与配置
    let (status, uninstall_res) = send_http_json(
        api_addr,
        "POST",
        "/api/modules/uninstall",
        Some(&serde_json::json!({ "module_id": "demo_game", "remove_templates": true })),
    )
    .await;
    assert_eq!(status, 200, "uninstall failed: {:?}", uninstall_res);
    assert!(!paths.modules_dir.join("demo_game").exists());
    assert!(!paths.templates_dir.join("demo_game").exists());
    let cfg_after_uninstall = load_config(&paths).unwrap();
    assert!(!cfg_after_uninstall.games.contains_key("demo_game"));

    let (status, installed_after_uninstall) =
        send_http_json(api_addr, "GET", "/api/modules/installed", None).await;
    assert_eq!(status, 200);
    assert!(installed_after_uninstall["modules"].as_array().unwrap().is_empty());

    // 8. 本地 .zip 导入接口验证
    let (status, local_import_res) = send_http_json(
        api_addr,
        "POST",
        "/api/modules/import",
        Some(&serde_json::json!({ "source": demo_zip_path.to_string_lossy().to_string() })),
    )
    .await;
    assert_eq!(status, 200, "local zip import failed: {:?}", local_import_res);
    assert!(paths.modules_dir.join("demo_game").join("module.yaml").is_file());

    api_srv.abort();
    mock_srv.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_vision_uniform_template_scaling_16x9_and_16x10() {
    let dir = temp_project_dir("vision_uniform_16_10");
    let tpl_path = dir.join("templates").join("uniform_icon.png");

    // 构造 2560x1440 基准视觉模板 (80x40, 宽高比 2:1)
    let mut ref_2k = RgbaImage::from_pixel(2560, 1440, Rgba([22, 24, 30, 255]));
    draw_synthetic_pattern(&mut ref_2k, 1900, 1100, 80, 40);
    let tpl = image::imageops::crop_imm(&ref_2k, 1900, 1100, 80, 40).to_image();
    tpl.save(&tpl_path).unwrap();
    save_template_meta(
        &tpl_path,
        &TemplateMeta {
            ref_width: 2560,
            ref_height: 1440,
            roi: Some([0.62, 0.58, 0.98, 0.98]),
            threshold: 0.85,
        },
    )
    .unwrap();

    let vision = VisionEngine::new();

    // 1. 2560x1440 (16:9 基准)
    let res_2k = vision.find_template(&ref_2k, &tpl_path, None, None).unwrap();
    assert!(res_2k.found, "2560x1440 baseline should match, score={}", res_2k.score);
    assert!((res_2k.center_px[0] as i32 - 1940).abs() <= 2);
    assert!((res_2k.center_px[1] as i32 - 1120).abs() <= 2);

    // 2. 1920x1080 (16:9 等比 0.75x)
    let icon_075 = image::imageops::resize(&tpl, 60, 30, image::imageops::FilterType::Triangle);
    let mut img_1080 = RgbaImage::from_pixel(1920, 1080, Rgba([22, 24, 30, 255]));
    image::imageops::overlay(&mut img_1080, &icon_075, 1425, 825);
    let res_1080 = vision.find_template(&img_1080, &tpl_path, None, None).unwrap();
    assert!(
        res_1080.found && res_1080.score >= 0.90,
        "1920x1080 uniform match failed: found={}, score={}",
        res_1080.found,
        res_1080.score
    );
    assert!((res_1080.center_px[0] as i32 - 1455).abs() <= 2);
    assert!((res_1080.center_px[1] as i32 - 840).abs() <= 2);

    // 3. 2560x1600 (16:10 按宽度 1.0x 等比 UI，垂直位置微移)
    let mut img_2560_1600_w = RgbaImage::from_pixel(2560, 1600, Rgba([22, 24, 30, 255]));
    image::imageops::overlay(&mut img_2560_1600_w, &tpl, 1900, 1200);
    let res_2560_1600_w = vision
        .find_template(&img_2560_1600_w, &tpl_path, None, None)
        .unwrap();
    assert!(
        res_2560_1600_w.found && res_2560_1600_w.score >= 0.90,
        "2560x1600 width-matched uniform match failed: found={}, score={}",
        res_2560_1600_w.found,
        res_2560_1600_w.score
    );
    assert!((res_2560_1600_w.center_px[0] as i32 - 1940).abs() <= 2);
    assert!((res_2560_1600_w.center_px[1] as i32 - 1220).abs() <= 2);
    let box_w = res_2560_1600_w.box_px[2] - res_2560_1600_w.box_px[0];
    let box_h = res_2560_1600_w.box_px[3] - res_2560_1600_w.box_px[1];
    assert_eq!((box_w, box_h), (80, 40), "matched box must preserve 2:1 aspect ratio");

    // 4. 1920x1200 (16:10 按宽度 0.75x 等比 UI)
    let mut img_1920_1200 = RgbaImage::from_pixel(1920, 1200, Rgba([22, 24, 30, 255]));
    image::imageops::overlay(&mut img_1920_1200, &icon_075, 1425, 900);
    let res_1920_1200 = vision
        .find_template(&img_1920_1200, &tpl_path, None, None)
        .unwrap();
    assert!(
        res_1920_1200.found && res_1920_1200.score >= 0.90,
        "1920x1200 width-matched uniform match failed: found={}, score={}",
        res_1920_1200.found,
        res_1920_1200.score
    );
    assert!((res_1920_1200.center_px[0] as i32 - 1455).abs() <= 2);
    assert!((res_1920_1200.center_px[1] as i32 - 915).abs() <= 2);

    // 5. 2560x1600 (16:10 按高度 1600/1440 ≈ 1.111x 等比 UI -> 89x44)
    let icon_height_scaled =
        image::imageops::resize(&tpl, 89, 44, image::imageops::FilterType::Triangle);
    let mut img_2560_1600_h = RgbaImage::from_pixel(2560, 1600, Rgba([22, 24, 30, 255]));
    image::imageops::overlay(&mut img_2560_1600_h, &icon_height_scaled, 1880, 1180);
    let res_2560_1600_h = vision
        .find_template(&img_2560_1600_h, &tpl_path, None, None)
        .unwrap();
    assert!(
        res_2560_1600_h.found && res_2560_1600_h.score >= 0.88,
        "2560x1600 height-matched uniform match failed: found={}, score={}",
        res_2560_1600_h.found,
        res_2560_1600_h.score
    );
    assert!((res_2560_1600_h.center_px[0] as i32 - 1924).abs() <= 3);
    assert!((res_2560_1600_h.center_px[1] as i32 - 1202).abs() <= 3);

    // 6. 反向缩放：2560x1600 基准模板 -> 2560x1440 与 1920x1080 目标画面
    let tpl_16_10_path = dir.join("templates").join("uniform_icon_16_10.png");
    tpl.save(&tpl_16_10_path).unwrap();
    save_template_meta(
        &tpl_16_10_path,
        &TemplateMeta {
            ref_width: 2560,
            ref_height: 1600,
            roi: Some([0.62, 0.58, 0.98, 0.98]),
            threshold: 0.85,
        },
    )
    .unwrap();

    let res_rev_2k = vision
        .find_template(&ref_2k, &tpl_16_10_path, None, None)
        .unwrap();
    assert!(
        res_rev_2k.found && res_rev_2k.score >= 0.88,
        "reverse 2560x1600->2560x1440 match failed: found={}, score={}",
        res_rev_2k.found,
        res_rev_2k.score
    );
    let res_rev_1080 = vision
        .find_template(&img_1080, &tpl_16_10_path, None, None)
        .unwrap();
    assert!(
        res_rev_1080.found && res_rev_1080.score >= 0.88,
        "reverse 2560x1600->1920x1080 match failed: found={}, score={}",
        res_rev_1080.found,
        res_rev_1080.score
    );

    // 7. 负例：无图标画布应返回未命中
    let empty_canvas = RgbaImage::from_pixel(2560, 1600, Rgba([22, 24, 30, 255]));
    let res_empty = vision
        .find_template(&empty_canvas, &tpl_path, None, None)
        .unwrap();
    assert!(!res_empty.found, "empty canvas must not match");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_official_workflows_ocr_priority_16x10_roi_and_zip_sync() {
    let dir = temp_project_dir("official_wf_sync");
    let mut paths = ProjectPaths::from_root(&dir);
    let registry_root = real_project_root().join("registry");
    paths.registry_dir = registry_root.clone();

    let expected_templates = [
        ("genshin", vec![("genshin/claim_encounter.png", [0.62_f64, 0.58, 0.98, 0.98])]),
        ("starrail", vec![("starrail/daily_reward_chest.png", [0.12_f64, 0.12, 0.95, 0.50])]),
        ("zzz", vec![("zzz/cookie_box.png", [0.50_f64, 0.30, 0.94, 0.80])]),
    ];

    for (id, expected_tpls) in &expected_templates {
        let manifest = install_from_catalog(&paths, id, Some("local"))
            .unwrap_or_else(|e| panic!("install {} failed: {}", id, e));

        // 1. 验证 packages/<id>.zip 与 registry/sources/<id> 同步（归一化行尾避免 CI autocrlf 误报）
        for file_name in ["module.yaml", "workflow.yaml"] {
            let installed_text =
                std::fs::read_to_string(paths.modules_dir.join(id).join(file_name))
                    .unwrap()
                    .replace("\r\n", "\n");
            let source_text =
                std::fs::read_to_string(registry_root.join("sources").join(id).join(file_name))
                    .unwrap()
                    .replace("\r\n", "\n");
            assert_eq!(
                installed_text, source_text,
                "registry/packages/{}.zip ({}) is out of sync with registry/sources/{}/{}",
                id, file_name, id, file_name
            );
        }

        // 2. 验证推荐模板仅保留纯图标模板且 default_roi 一致
        let actual_tpls: Vec<(&str, [f64; 4])> = manifest
            .recommended_templates
            .iter()
            .map(|t| (t.relative_path.as_str(), t.default_roi))
            .collect();
        assert_eq!(
            actual_tpls, *expected_tpls,
            "recommended_templates mismatch for {}",
            id
        );
    }

    let workflows = load_all_workflows(&paths).unwrap();
    assert_eq!(workflows.len(), 3);

    let allowed_icon_templates = [
        "genshin/claim_encounter.png",
        "starrail/daily_reward_chest.png",
        "zzz/cookie_box.png",
    ];

    for wf in &workflows {
        let mut all_steps = Vec::new();
        for task in &wf.tasks {
            collect_workflow_steps(&task.steps, &mut all_steps);
        }

        for s in &all_steps {
            // 3. 验证所有非全屏 ROI 均预留 >= 0.25 垂直搜索余量以兼容 16:9 ↔ 16:10
            if let Some(roi) = s.roi {
                assert_valid_roi(roi, &wf.game_id);
                let is_fullscreen = roi == [0.0, 0.0, 1.0, 1.0];
                if !is_fullscreen {
                    assert!(
                        roi[3] - roi[1] >= 0.25 - 1e-9,
                        "ROI vertical span < 0.25 in {} (action={}): {:?}",
                        wf.game_id,
                        s.action,
                        roi
                    );
                }
            }

            // 4. 验证仅纯图标步骤使用模板匹配，文字按钮优先走 OCR
            if matches!(s.action.as_str(), "click_template" | "wait_template") {
                let tpl = s.template.as_deref().unwrap_or("");
                assert!(
                    allowed_icon_templates.contains(&tpl),
                    "unexpected non-icon template step in {}: {}",
                    wf.game_id,
                    tpl
                );
            }
        }
    }

    // 原神 claim_bp 优先使用 OCR 点击「一键领取」
    let genshin = workflows.iter().find(|w| w.game_id == "genshin").unwrap();
    let claim_bp = genshin.tasks.iter().find(|t| t.id == "claim_bp").unwrap();
    let mut bp_steps = Vec::new();
    collect_workflow_steps(&claim_bp.steps, &mut bp_steps);
    assert!(
        bp_steps.iter().any(|s| {
            s.action == "click_text" && s.texts.iter().any(|t| t == "一键领取")
        }),
        "genshin claim_bp must use click_text for 一键领取"
    );
    assert!(
        !bp_steps
            .iter()
            .any(|s| s.template.as_deref() == Some("genshin/claim_bp.png")),
        "genshin claim_bp must not depend on genshin/claim_bp.png"
    );

    // 星铁 assignments 优先使用 OCR 点击「一键领取」
    let starrail = workflows.iter().find(|w| w.game_id == "starrail").unwrap();
    let assignments = starrail.tasks.iter().find(|t| t.id == "assignments").unwrap();
    let mut assign_steps = Vec::new();
    collect_workflow_steps(&assignments.steps, &mut assign_steps);
    assert!(
        assign_steps.iter().any(|s| {
            s.action == "click_text" && s.texts.iter().any(|t| t == "一键领取")
        }),
        "starrail assignments must use click_text for 一键领取"
    );
    assert!(
        !assign_steps
            .iter()
            .any(|s| s.template.as_deref() == Some("starrail/assignments_claim_all.png")),
        "starrail assignments must not depend on starrail/assignments_claim_all.png"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn make_test_window(width: i32, height: i32, is_elevated: bool, title: &str) -> WindowRect {
    WindowRect {
        left: 0,
        top: 0,
        width,
        height,
        hwnd: 1001,
        title: title.to_string(),
        pid: 4242,
        is_elevated,
    }
}

#[test]
fn test_preflight_checks_uac_black_frame_and_aspect_ratio() {
    let dir = temp_project_dir("preflight_checks");
    let mut paths = ProjectPaths::from_root(&dir);
    paths.registry_dir = real_project_root().join("registry");

    install_from_catalog(&paths, "genshin", Some("local")).unwrap();
    install_from_catalog(&paths, "starrail", Some("local")).unwrap();

    // 1. 纯黑帧 (2560x1440) -> 阻断启动并给出无边框/窗口模式指引
    let black_cap = FakeCapturer {
        image: RgbaImage::from_pixel(2560, 1440, Rgba([0, 0, 0, 255])),
    };
    let report_black = run_preflight_with(&paths, None, true, &black_cap, |proc_name, _| {
        if proc_name.eq_ignore_ascii_case("YuanShen.exe") {
            Some(make_test_window(2560, 1440, false, "原神"))
        } else {
            None
        }
    })
    .unwrap();
    assert!(!report_black.can_start);
    assert!(report_black.warnings.is_empty());
    assert_eq!(report_black.blockers.len(), 1);
    assert_eq!(report_black.blockers[0].code, PreflightCode::BlackFrameDetected);
    assert!(
        report_black.blockers[0].suggestion.contains("无边框")
            || report_black.blockers[0].suggestion.contains("窗口模式"),
        "unexpected black frame suggestion: {}",
        report_black.blockers[0].suggestion
    );

    // 2. UAC 权限不匹配 (应用普通权限、游戏管理员权限) -> 阻断并允许一键提权重启；应用已提权时则放行
    let mut normal_2k = RgbaImage::from_pixel(2560, 1440, Rgba([22, 24, 30, 255]));
    draw_synthetic_pattern(&mut normal_2k, 400, 300, 200, 120);
    let normal_cap = FakeCapturer { image: normal_2k };

    let report_uac = run_preflight_with(&paths, None, false, &normal_cap, |proc_name, _| {
        if proc_name.eq_ignore_ascii_case("YuanShen.exe") {
            Some(make_test_window(2560, 1440, true, "原神"))
        } else {
            None
        }
    })
    .unwrap();
    assert!(!report_uac.can_start);
    assert_eq!(report_uac.blockers.len(), 1);
    assert_eq!(report_uac.blockers[0].code, PreflightCode::UacPrivilegeMismatch);
    assert!(report_uac.blockers[0].can_relaunch_admin);

    let report_uac_ok = run_preflight_with(&paths, None, true, &normal_cap, |proc_name, _| {
        if proc_name.eq_ignore_ascii_case("YuanShen.exe") {
            Some(make_test_window(2560, 1440, true, "原神"))
        } else {
            None
        }
    })
    .unwrap();
    assert!(report_uac_ok.can_start);
    assert!(report_uac_ok.blockers.is_empty());
    assert!(report_uac_ok.warnings.is_empty());

    // 3. 非 16:9 / 16:10 比例 (21:9 带鱼屏 3440x1440 与竖屏 1080x1920) -> 仅产生警告且可继续
    for (w, h) in [(3440, 1440), (1080, 1920)] {
        let mut img = RgbaImage::from_pixel(w as u32, h as u32, Rgba([22, 24, 30, 255]));
        draw_synthetic_pattern(&mut img, 120, 120, 160, 90);
        let cap = FakeCapturer { image: img };
        let report_ratio = run_preflight_with(&paths, None, false, &cap, |proc_name, _| {
            if proc_name.eq_ignore_ascii_case("YuanShen.exe") {
                Some(make_test_window(w, h, false, "原神"))
            } else {
                None
            }
        })
        .unwrap();
        assert!(report_ratio.can_start, "aspect warning should allow optional continuation for {}x{}", w, h);
        assert!(report_ratio.blockers.is_empty());
        assert_eq!(report_ratio.warnings.len(), 1);
        assert_eq!(report_ratio.warnings[0].code, PreflightCode::UnsupportedAspectRatio);
        assert_eq!(report_ratio.warnings[0].window_width, Some(w));
        assert_eq!(report_ratio.warnings[0].window_height, Some(h));
    }

    // 4. 支持的 16:9 (1920x1080, 2560x1440) 与 16:10 (2560x1600, 1920x1200) 含暗色非纯黑 UI -> 无阻断也无警告
    for (w, h) in [(1920, 1080), (2560, 1440), (2560, 1600), (1920, 1200)] {
        let mut dark_ui = RgbaImage::from_pixel(w as u32, h as u32, Rgba([10, 12, 16, 255]));
        draw_synthetic_pattern(&mut dark_ui, 300, 200, 180, 100);
        let cap = FakeCapturer { image: dark_ui };
        let report_ok = run_preflight_with(&paths, None, false, &cap, |proc_name, _| {
            if proc_name.eq_ignore_ascii_case("YuanShen.exe") {
                Some(make_test_window(w, h, false, "原神"))
            } else {
                None
            }
        })
        .unwrap();
        assert!(report_ok.can_start, "supported {}x{} should pass", w, h);
        assert!(report_ok.blockers.is_empty(), "unexpected blockers for {}x{}", w, h);
        assert!(report_ok.warnings.is_empty(), "unexpected warnings for {}x{}", w, h);
    }

    // 5. 指定单个游戏过滤时仅检查该游戏，忽略其他游戏的阻断问题
    let filter = vec!["starrail".to_string()];
    let report_single =
        run_preflight_with(&paths, Some(&filter), false, &black_cap, |proc_name, _| {
            if proc_name.eq_ignore_ascii_case("YuanShen.exe") {
                Some(make_test_window(2560, 1440, true, "原神"))
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(report_single.checked_games, vec!["starrail"]);
    assert!(report_single.can_start);
    assert!(report_single.blockers.is_empty());
    assert!(report_single.warnings.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_preflight_http_endpoint_returns_structured_report() {
    let dir = temp_project_dir("preflight_http");
    let paths = ProjectPaths::from_root(&dir);

    let zip_path = dir.join("demo_preflight.zip");
    let mod_yaml = "id: demo_preflight\nname: 体检测试组件\ndisplay_name: 体检测试\nversion: \"1.0.0\"\nprocess_name: NonExistentPreflightDummy_17409.exe\nworkflow_file: workflow.yaml\n";
    let wf_yaml = sample_workflow_yaml("demo_preflight");
    build_test_zip(
        &zip_path,
        &[
            ("module.yaml", mod_yaml.as_bytes()),
            ("workflow.yaml", wf_yaml.as_bytes()),
        ],
    );
    install_from_zip(&paths, &zip_path).unwrap();

    let state = ApiState::new(
        paths.clone(),
        "test".into(),
        Arc::new(DailyOrchestrator::new(paths.clone())),
    );
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let (status_all, body_all) = send_http_json(
        addr,
        "POST",
        "/api/run/preflight",
        Some(&serde_json::json!({})),
    )
    .await;
    assert_eq!(status_all, 200, "unexpected status: {:?}", body_all);
    assert_eq!(body_all["can_start"].as_bool(), Some(true));
    assert!(body_all["is_admin"].is_boolean());
    assert!(body_all["checked_games"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str() == Some("demo_preflight")));
    assert!(body_all["blockers"].is_array());
    assert!(body_all["warnings"].is_array());

    let (status_one, body_one) = send_http_json(
        addr,
        "POST",
        "/api/run/preflight",
        Some(&serde_json::json!({ "game_ids": ["demo_preflight"] })),
    )
    .await;
    assert_eq!(status_one, 200, "unexpected status: {:?}", body_one);
    assert_eq!(body_one["can_start"].as_bool(), Some(true));
    assert_eq!(
        body_one["checked_games"],
        serde_json::json!(["demo_preflight"])
    );

    srv.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

struct FakeWindowBackend {
    rect: Option<WindowRect>,
}

impl WindowBackend for FakeWindowBackend {
    fn find_game_window(
        &self,
        _process_name: &str,
        _title_keywords: &[String],
    ) -> Option<WindowRect> {
        self.rect.clone()
    }

    fn refresh_rect(&self, _hwnd_val: isize) -> Option<WindowRect> {
        self.rect.clone()
    }

    fn activate(&self, _hwnd_val: isize) -> bool {
        true
    }

    fn launch_game(&self, _exe_path: &str, _args: &[String]) -> Result<std::process::Child> {
        anyhow::bail!("unexpected launch_game in FakeWindowBackend")
    }

    fn close_game(&self, _process_name: &str, _timeout_secs: f64, _force: bool) -> bool {
        true
    }
}

fn make_ensure_and_wait_task() -> WorkflowTask {
    WorkflowTask {
        id: "attach_guard".into(),
        name: "附着检查测试".into(),
        description: String::new(),
        default_enabled: true,
        steps: vec![
            WorkflowStep {
                action: "ensure_game_running".into(),
                seconds: None,
                timeout: Some(30.0),
                texts: vec![],
                roi: None,
                template: None,
                fallback_text: vec![],
                fallback_pos: None,
                pos: None,
                key: None,
                keys: vec![],
                optional: false,
                force: None,
                button: None,
                clicks: None,
                match_mode: None,
                threshold: None,
                then: vec![],
                else_steps: vec![],
                max_iterations: None,
                stop_texts: vec![],
                steps: vec![],
            },
            WorkflowStep {
                action: "wait_text".into(),
                seconds: None,
                timeout: Some(30.0),
                texts: vec!["点击进入".into()],
                roi: None,
                template: None,
                fallback_text: vec![],
                fallback_pos: None,
                pos: None,
                key: None,
                keys: vec![],
                optional: false,
                force: None,
                button: None,
                clicks: None,
                match_mode: None,
                threshold: None,
                then: vec![],
                else_steps: vec![],
                max_iterations: None,
                stop_texts: vec![],
                steps: vec![],
            },
        ],
    }
}

fn make_attach_test_ctx(
    templates_dir: PathBuf,
    stop_event: &Arc<AtomicBool>,
    pause_gate: &PauseGate,
    log_fn: Arc<dyn Fn(&str) + Send + Sync>,
) -> WorkflowContext {
    WorkflowContext {
        game_id: "genshin".into(),
        game_display_name: "原神".into(),
        module_version: "1.0.0".into(),
        process_name: "YuanShen.exe".into(),
        title_keywords: vec!["原神".into()],
        exe_path: String::new(),
        window_rect: None,
        stop_event: Arc::clone(stop_event),
        pause_gate: pause_gate.clone(),
        dry_run: true,
        templates_dir,
        diagnostics_dir: None,
        diagnostics_config: DiagnosticsConfig::default(),
        ocr_min_score: 0.55,
        template_threshold: 0.80,
        step_delay_ms: 0,
        log_fn,
        status_fn: Arc::new(|_, _| {}),
    }
}

#[test]
fn test_runtime_first_attach_aborts_immediately_on_black_frame_or_uac_mismatch() {
    let dir = temp_project_dir("runtime_attach_guard");
    let task = make_ensure_and_wait_task();
    let stop_event = Arc::new(AtomicBool::new(false));
    let pause_gate = PauseGate::new();

    // 1. 首次附着游戏窗口检测到纯黑画面 -> 立刻中止（远小于 30s 超时）并给出无边框/窗口模式指引
    let black_cap = Arc::new(FakeCapturer {
        image: RgbaImage::from_pixel(2560, 1440, Rgba([0, 0, 0, 255])),
    });
    let empty_ocr = Arc::new(VisionEngine::with_mock_ocr(Arc::new(|_| Ok(vec![]))));
    let win_normal = Arc::new(FakeWindowBackend {
        rect: Some(make_test_window(2560, 1440, false, "原神")),
    });
    let engine_black = WorkflowEngine::with_window_backend(
        black_cap,
        Arc::new(DryRunInputDriver::new(None)),
        empty_ocr.clone(),
        win_normal,
        false,
    );
    let mut ctx_black = make_attach_test_ctx(
        dir.join("templates"),
        &stop_event,
        &pause_gate,
        Arc::new(|_| {}),
    );
    let t0 = std::time::Instant::now();
    let err_black = engine_black.run_task(&mut ctx_black, &task).unwrap_err();
    let elapsed_black = t0.elapsed();
    assert!(
        elapsed_black.as_secs_f64() < 2.0,
        "black frame abort took too long: {:?}",
        elapsed_black
    );
    let msg_black = err_black.to_string();
    assert!(
        msg_black.contains("黑屏") || msg_black.contains("无边框") || msg_black.contains("窗口模式"),
        "unexpected black frame runtime error: {}",
        msg_black
    );

    // 2. 首次附着检测到管理员权限不匹配 -> 立刻中止并给出管理员指引
    let mut normal_2k = RgbaImage::from_pixel(2560, 1440, Rgba([22, 24, 30, 255]));
    draw_synthetic_pattern(&mut normal_2k, 400, 300, 200, 120);
    let normal_cap = Arc::new(FakeCapturer { image: normal_2k });
    let win_elevated = Arc::new(FakeWindowBackend {
        rect: Some(make_test_window(2560, 1440, true, "原神")),
    });
    let engine_uac = WorkflowEngine::with_window_backend(
        normal_cap,
        Arc::new(DryRunInputDriver::new(None)),
        empty_ocr,
        win_elevated,
        false,
    );
    let mut ctx_uac = make_attach_test_ctx(
        dir.join("templates"),
        &stop_event,
        &pause_gate,
        Arc::new(|_| {}),
    );
    let t1 = std::time::Instant::now();
    let err_uac = engine_uac.run_task(&mut ctx_uac, &task).unwrap_err();
    let elapsed_uac = t1.elapsed();
    assert!(
        elapsed_uac.as_secs_f64() < 2.0,
        "uac abort took too long: {:?}",
        elapsed_uac
    );
    let msg_uac = err_uac.to_string();
    assert!(
        msg_uac.contains("管理员"),
        "unexpected uac runtime error: {}",
        msg_uac
    );

    // 3. 非 16:9 / 16:10 比例但帧正常且权限匹配 -> 记录警告并继续执行完流程
    let mut ultrawide = RgbaImage::from_pixel(3440, 1440, Rgba([22, 24, 30, 255]));
    draw_synthetic_pattern(&mut ultrawide, 200, 200, 180, 90);
    let uw_cap = Arc::new(FakeCapturer { image: ultrawide });
    let hit_ocr = Arc::new(VisionEngine::with_mock_ocr(Arc::new(|_| {
        Ok(vec![OcrItem {
            text: "点击进入".into(),
            score: 0.99,
            box_px: [1500, 1200, 1900, 1260],
            center_px: [1700, 1230],
        }])
    })));
    let win_uw = Arc::new(FakeWindowBackend {
        rect: Some(make_test_window(3440, 1440, false, "原神")),
    });
    let engine_uw = WorkflowEngine::with_window_backend(
        uw_cap,
        Arc::new(DryRunInputDriver::new(None)),
        hit_ocr,
        win_uw,
        false,
    );
    let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let logs_c = Arc::clone(&logs);
    let mut ctx_uw = make_attach_test_ctx(
        dir.join("templates"),
        &stop_event,
        &pause_gate,
        Arc::new(move |m| logs_c.lock().unwrap().push(m.to_string())),
    );
    engine_uw.run_task(&mut ctx_uw, &task).unwrap();
    let logged = logs.lock().unwrap().join("\n");
    assert!(
        logged.contains("3440×1440") && (logged.contains("16:9") || logged.contains("16:10")),
        "expected aspect ratio warning in logs, got:\n{}",
        logged
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_diagnostics_config_defaults_and_roundtrip() {
    let dir = temp_project_dir("diag_cfg");
    let paths = ProjectPaths::from_root(&dir);

    let cfg = load_config(&paths).expect("should create default config");
    assert!(cfg.diagnostics.enabled);
    assert!(cfg.diagnostics.save_screenshot);
    assert_eq!(cfg.diagnostics.max_reports, 20);

    let default_yaml_path = real_project_root().join("config").join("default_config.yaml");
    let default_raw = std::fs::read_to_string(&default_yaml_path).unwrap();
    let parsed_default: AppConfig = serde_yaml::from_str(&default_raw).unwrap();
    assert!(parsed_default.diagnostics.enabled);
    assert!(parsed_default.diagnostics.save_screenshot);
    assert_eq!(parsed_default.diagnostics.max_reports, 20);

    let legacy_yaml = "server: cn_official\nbackend_port: 17409\ngames: {}\n";
    let parsed_legacy: AppConfig = serde_yaml::from_str(legacy_yaml).unwrap();
    assert!(parsed_legacy.diagnostics.enabled);
    assert!(parsed_legacy.diagnostics.save_screenshot);
    assert_eq!(parsed_legacy.diagnostics.max_reports, 20);

    let state = ApiState::new(
        paths.clone(),
        "test".into(),
        Arc::new(DailyOrchestrator::new(paths.clone())),
    );
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let (status_get, body_get) = send_http_json(addr, "GET", "/api/config", None).await;
    assert_eq!(status_get, 200);
    assert_eq!(body_get["diagnostics"]["enabled"].as_bool(), Some(true));
    assert_eq!(body_get["diagnostics"]["save_screenshot"].as_bool(), Some(true));
    assert_eq!(body_get["diagnostics"]["max_reports"].as_u64(), Some(20));

    let mut updated_cfg = cfg.clone();
    updated_cfg.diagnostics.enabled = false;
    updated_cfg.diagnostics.save_screenshot = false;
    updated_cfg.diagnostics.max_reports = 10;
    let updated_json = serde_json::to_value(&updated_cfg).unwrap();

    let (status_put, body_put) =
        send_http_json(addr, "PUT", "/api/config", Some(&updated_json)).await;
    assert_eq!(status_put, 200, "PUT /api/config failed: {:?}", body_put);
    assert_eq!(body_put["diagnostics"]["enabled"].as_bool(), Some(false));
    assert_eq!(body_put["diagnostics"]["save_screenshot"].as_bool(), Some(false));
    assert_eq!(body_put["diagnostics"]["max_reports"].as_u64(), Some(10));

    let reloaded = load_config(&paths).unwrap();
    assert!(!reloaded.diagnostics.enabled);
    assert!(!reloaded.diagnostics.save_screenshot);
    assert_eq!(reloaded.diagnostics.max_reports, 10);

    srv.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

fn collect_files_with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.eq_ignore_ascii_case(ext))
                    .unwrap_or(false)
        })
        .collect();
    out.sort();
    out
}

fn make_diag_test_step(action: &str) -> WorkflowStep {
    WorkflowStep {
        action: action.into(),
        seconds: None,
        timeout: None,
        texts: vec![],
        roi: None,
        template: None,
        fallback_text: vec![],
        fallback_pos: None,
        pos: None,
        key: None,
        keys: vec![],
        optional: false,
        force: None,
        button: None,
        clicks: None,
        match_mode: None,
        threshold: None,
        then: vec![],
        else_steps: vec![],
        max_iterations: None,
        stop_texts: vec![],
        steps: vec![],
    }
}

fn make_diag_test_ctx(
    dir: &Path,
    game_id: &str,
    display_name: &str,
    resolution: (i32, i32),
    stop_event: &Arc<AtomicBool>,
    diagnostics_config: DiagnosticsConfig,
) -> WorkflowContext {
    WorkflowContext {
        game_id: game_id.into(),
        game_display_name: display_name.into(),
        module_version: "1.0.0".into(),
        process_name: format!("{game_id}.exe"),
        title_keywords: vec![display_name.into()],
        exe_path: String::new(),
        window_rect: Some(make_test_window(resolution.0, resolution.1, false, display_name)),
        stop_event: Arc::clone(stop_event),
        pause_gate: PauseGate::new(),
        dry_run: true,
        templates_dir: dir.join("templates"),
        diagnostics_dir: Some(dir.join("diagnostics")),
        diagnostics_config,
        ocr_min_score: 0.55,
        template_threshold: 0.80,
        step_delay_ms: 0,
        log_fn: Arc::new(|_| {}),
        status_fn: Arc::new(|_, _| {}),
    }
}

#[test]
fn test_diagnostic_report_on_required_step_timeout_and_non_triggers() {
    let dir = temp_project_dir("diag_timeout");
    let diag_dir = dir.join("diagnostics");

    let mut frame = RgbaImage::from_pixel(2560, 1440, Rgba([28, 32, 42, 255]));
    draw_synthetic_pattern(&mut frame, 300, 300, 240, 120);
    let capturer = Arc::new(FakeCapturer { image: frame });

    let ocr_calls = Arc::new(AtomicUsize::new(0));
    let ocr_calls_c = Arc::clone(&ocr_calls);
    let vision = Arc::new(VisionEngine::with_mock_ocr(Arc::new(move |_img| {
        ocr_calls_c.fetch_add(1, Ordering::SeqCst);
        Ok(vec![
            OcrItem {
                text: "活动公告".into(),
                score: 0.98,
                box_px: [100, 200, 300, 240],
                center_px: [200, 220],
            },
            OcrItem {
                text: "点击关闭".into(),
                score: 0.91,
                box_px: [1800, 120, 1960, 165],
                center_px: [1880, 142],
            },
        ])
    })));

    let engine = WorkflowEngine::new(capturer, Arc::new(DryRunInputDriver::new(None)), vision);
    let stop_event = Arc::new(AtomicBool::new(false));
    let mut ctx = make_diag_test_ctx(
        &dir,
        "genshin",
        "原神",
        (2560, 1440),
        &stop_event,
        DiagnosticsConfig::default(),
    );
    ctx.module_version = "1.2.3".into();
    ctx.process_name = "YuanShen.exe".into();

    let mut wait_step = make_diag_test_step("wait_text");
    wait_step.timeout = Some(0.5);
    wait_step.texts = vec!["永远不会出现的目标文字".into()];
    wait_step.roi = Some([0.3, 0.7, 0.7, 0.95]);

    let task = WorkflowTask {
        id: "claim_daily".into(),
        name: "领取每日奖励".into(),
        description: String::new(),
        default_enabled: true,
        steps: vec![wait_step],
    };

    let err = engine.run_task(&mut ctx, &task).unwrap_err();
    assert!(err.to_string().contains("等待文字超时"), "unexpected err: {}", err);

    let txt_files = collect_files_with_ext(&diag_dir, "txt");
    let png_files = collect_files_with_ext(&diag_dir, "png");
    assert_eq!(txt_files.len(), 1, "expected 1 txt diagnostic report");
    assert_eq!(png_files.len(), 1, "expected 1 png screenshot");
    assert_eq!(
        txt_files[0].file_stem(),
        png_files[0].file_stem(),
        "txt and png must share the same timestamp stem"
    );

    let saved_img = image::open(&png_files[0]).expect("saved PNG must be valid").to_rgba8();
    assert_eq!((saved_img.width(), saved_img.height()), (2560, 1440));

    let report = std::fs::read_to_string(&txt_files[0]).unwrap();
    for expected in [
        "原神",
        "genshin",
        "1.2.3",
        "claim_daily",
        "领取每日奖励",
        "wait_text",
        "永远不会出现的目标文字",
        "[0.300, 0.700, 0.700, 0.950]",
        "2560x1440",
        "DPI=",
        "助手=",
        "游戏窗口=",
        "活动公告",
        "点击关闭",
        "[100, 200, 300, 240]",
    ] {
        assert!(
            report.contains(expected),
            "diagnostic report missing '{}':\n{}",
            expected,
            report
        );
    }

    // 非触发条件 1：optional 步骤失败不生成诊断记录
    let mut opt_step = make_diag_test_step("wait_text");
    opt_step.timeout = Some(0.5);
    opt_step.texts = vec!["不存在可选文字".into()];
    opt_step.optional = true;
    let opt_task = WorkflowTask {
        id: "optional_only".into(),
        name: "可选步骤".into(),
        description: String::new(),
        default_enabled: true,
        steps: vec![opt_step],
    };
    engine.run_task(&mut ctx, &opt_task).unwrap();
    assert_eq!(collect_files_with_ext(&diag_dir, "txt").len(), 1);
    assert_eq!(collect_files_with_ext(&diag_dir, "png").len(), 1);

    // 非触发条件 2：用户中断 (STOPPED_BY_USER) 不生成诊断记录
    stop_event.store(true, Ordering::SeqCst);
    let stopped_err = engine.run_task(&mut ctx, &task).unwrap_err();
    assert_eq!(stopped_err.to_string(), "STOPPED_BY_USER");
    assert_eq!(collect_files_with_ext(&diag_dir, "txt").len(), 1);
    assert_eq!(collect_files_with_ext(&diag_dir, "png").len(), 1);

    // 非触发条件 3：关闭失败自动诊断开关 (enabled = false) 不生成诊断记录
    stop_event.store(false, Ordering::SeqCst);
    ctx.diagnostics_config.enabled = false;
    let err_disabled = engine.run_task(&mut ctx, &task).unwrap_err();
    assert!(err_disabled.to_string().contains("等待文字超时"));
    assert_eq!(collect_files_with_ext(&diag_dir, "txt").len(), 1);
    assert_eq!(collect_files_with_ext(&diag_dir, "png").len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_diagnostic_report_text_only_never_writes_png() {
    let dir = temp_project_dir("diag_text_only");
    let diag_dir = dir.join("diagnostics");

    let mut frame = RgbaImage::from_pixel(1920, 1200, Rgba([30, 35, 45, 255]));
    draw_synthetic_pattern(&mut frame, 200, 200, 120, 80);
    let capturer = Arc::new(FakeCapturer { image: frame });

    let vision = Arc::new(VisionEngine::with_mock_ocr(Arc::new(|_img| {
        Ok(vec![OcrItem {
            text: "仅文本模式识别结果".into(),
            score: 0.94,
            box_px: [50, 60, 260, 96],
            center_px: [155, 78],
        }])
    })));

    let engine = WorkflowEngine::new(capturer, Arc::new(DryRunInputDriver::new(None)), vision);
    let stop_event = Arc::new(AtomicBool::new(false));
    let mut ctx = make_diag_test_ctx(
        &dir,
        "starrail",
        "崩坏：星穹铁道",
        (1920, 1200),
        &stop_event,
        DiagnosticsConfig {
            enabled: true,
            save_screenshot: false,
            max_reports: 20,
        },
    );
    ctx.module_version = "2.1.0".into();
    ctx.process_name = "StarRail.exe".into();

    let mut wait_step = make_diag_test_step("wait_text");
    wait_step.timeout = Some(0.5);
    wait_step.texts = vec!["缺失按钮".into()];

    let task = WorkflowTask {
        id: "text_only_task".into(),
        name: "纯文本诊断测试".into(),
        description: String::new(),
        default_enabled: true,
        steps: vec![wait_step],
    };

    assert!(engine.run_task(&mut ctx, &task).is_err());

    let txt_files = collect_files_with_ext(&diag_dir, "txt");
    let png_files = collect_files_with_ext(&diag_dir, "png");
    let jpg_files = collect_files_with_ext(&diag_dir, "jpg");
    assert_eq!(txt_files.len(), 1);
    assert!(png_files.is_empty(), "must not save any PNG when save_screenshot=false");
    assert!(jpg_files.is_empty());

    let report = std::fs::read_to_string(&txt_files[0]).unwrap();
    assert!(report.contains("仅文本模式识别结果"));
    assert!(report.contains("仅保存纯文本"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_diagnostic_report_rolling_retention_limit_20() {
    let dir = temp_project_dir("diag_retention");
    let diag_dir = dir.join("diagnostics");

    let mut frame = RgbaImage::from_pixel(1280, 720, Rgba([24, 28, 36, 255]));
    draw_synthetic_pattern(&mut frame, 100, 100, 100, 60);
    let capturer = Arc::new(FakeCapturer { image: frame });

    let failure_seq = Arc::new(AtomicUsize::new(0));
    let failure_seq_c = Arc::clone(&failure_seq);
    let vision = Arc::new(VisionEngine::with_mock_ocr(Arc::new(move |_img| {
        let n = failure_seq_c.load(Ordering::SeqCst);
        Ok(vec![OcrItem {
            text: format!("第{}次失败画面", n),
            score: 0.92,
            box_px: [20, 20, 200, 50],
            center_px: [110, 35],
        }])
    })));

    let engine = WorkflowEngine::new(capturer, Arc::new(DryRunInputDriver::new(None)), vision);
    let stop_event = Arc::new(AtomicBool::new(false));
    let mut ctx = make_diag_test_ctx(
        &dir,
        "zzz",
        "绝区零",
        (1280, 720),
        &stop_event,
        DiagnosticsConfig {
            enabled: true,
            save_screenshot: true,
            max_reports: 20,
        },
    );
    ctx.process_name = "ZenlessZoneZero.exe".into();

    let mut inner_wait = make_diag_test_step("wait");
    inner_wait.seconds = Some(0.0);
    let mut loop_step = make_diag_test_step("loop_until_text");
    loop_step.max_iterations = Some(1);
    loop_step.stop_texts = vec!["绝不会出现的结束文字".into()];
    loop_step.steps = vec![inner_wait];

    let task = WorkflowTask {
        id: "retention_task".into(),
        name: "滚动清理测试".into(),
        description: String::new(),
        default_enabled: true,
        steps: vec![loop_step],
    };

    for idx in 1..=25usize {
        failure_seq.store(idx, Ordering::SeqCst);
        assert!(engine.run_task(&mut ctx, &task).is_err());
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    let txt_files = collect_files_with_ext(&diag_dir, "txt");
    let png_files = collect_files_with_ext(&diag_dir, "png");
    assert_eq!(txt_files.len(), 20, "expected max 20 txt reports");
    assert_eq!(png_files.len(), 20, "expected max 20 png screenshots");

    let txt_stems: Vec<_> = txt_files.iter().map(|p| p.file_stem().unwrap().to_os_string()).collect();
    let png_stems: Vec<_> = png_files.iter().map(|p| p.file_stem().unwrap().to_os_string()).collect();
    assert_eq!(txt_stems, png_stems, "each txt report must pair with its png");

    let all_contents: Vec<String> = txt_files
        .iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    let joined = all_contents.join("\n");
    for old_idx in 1..=5 {
        assert!(
            !joined.contains(&format!("第{}次失败画面\"", old_idx)),
            "old report #{} should have been pruned",
            old_idx
        );
    }
    for kept_idx in 6..=25 {
        assert!(
            joined.contains(&format!("第{}次失败画面\"", kept_idx)),
            "recent report #{} should be retained",
            kept_idx
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_orchestrator_writes_diagnostic_report_on_task_failure() {
    let dir = temp_project_dir("orch_diag");
    let paths = ProjectPaths::from_root(&dir);

    let zip_path = dir.join("diag_demo.zip");
    let mod_yaml = "id: diag_demo\nname: 诊断测试组件\ndisplay_name: 诊断测试游戏\nversion: \"3.4.5\"\nprocess_name: NonExistentDiagDummy_17409.exe\nworkflow_file: workflow.yaml\n";
    let wf_yaml = "\
game_id: diag_demo
display_name: 诊断测试游戏
server: cn_official
process_name: NonExistentDiagDummy_17409.exe
reference_resolution:
  width: 2560
  height: 1440
tasks:
  - id: fail_task
    name: 必定失败任务
    default_enabled: true
    steps:
      - action: loop_until_text
        max_iterations: 1
        stop_texts:
          - 绝不会出现的编排结束标志
        steps:
          - action: wait
            seconds: 0.0
";
    build_test_zip(
        &zip_path,
        &[
            ("module.yaml", mod_yaml.as_bytes()),
            ("workflow.yaml", wf_yaml.as_bytes()),
        ],
    );
    install_from_zip(&paths, &zip_path).unwrap();

    let mut cfg = load_config(&paths).unwrap();
    cfg.general.dry_run = true;
    cfg.games.get_mut("diag_demo").unwrap().enabled_tasks = vec!["fail_task".into()];
    cfg.diagnostics = DiagnosticsConfig {
        enabled: true,
        save_screenshot: true,
        max_reports: 20,
    };

    let orch = DailyOrchestrator::new(paths.clone());
    let mut frame = RgbaImage::from_pixel(2560, 1440, Rgba([20, 24, 32, 255]));
    draw_synthetic_pattern(&mut frame, 100, 100, 80, 40);
    let capturer: Arc<dyn CaptureBackend> = Arc::new(FakeCapturer { image: frame });
    let vision = Arc::new(VisionEngine::with_mock_ocr(Arc::new(|_img| {
        Ok(vec![OcrItem {
            text: "编排模拟画面文本".into(),
            score: 0.97,
            box_px: [300, 400, 520, 440],
            center_px: [410, 420],
        }])
    })));

    let status = orch.run_blocking_with_backends(cfg.clone(), None, true, capturer.clone(), vision.clone(), false);
    assert_eq!(status, EngineStatus::Failed);

    let txt_files = collect_files_with_ext(&paths.diagnostics_dir, "txt");
    let png_files = collect_files_with_ext(&paths.diagnostics_dir, "png");
    assert_eq!(txt_files.len(), 1);
    assert_eq!(png_files.len(), 1);

    let report = std::fs::read_to_string(&txt_files[0]).unwrap();
    assert!(report.contains("3.4.5"), "missing module version:\n{}", report);
    assert!(report.contains("编排模拟画面文本"), "missing mock OCR:\n{}", report);
    assert!(report.contains("诊断测试游戏"), "missing display name:\n{}", report);

    // 切换为仅纯文本日志（save_screenshot = false）后再失败一次，不新增 PNG
    let mut cfg_text_only = cfg;
    cfg_text_only.diagnostics.save_screenshot = false;
    let status2 = orch.run_blocking_with_backends(cfg_text_only, None, true, capturer, vision, false);
    assert_eq!(status2, EngineStatus::Failed);
    assert_eq!(collect_files_with_ext(&paths.diagnostics_dir, "txt").len(), 2);
    assert_eq!(collect_files_with_ext(&paths.diagnostics_dir, "png").len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

fn encode_query_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

#[tokio::test]
async fn test_updater_check_new_version_up_to_date_and_silent_degradation() {
    let dir = temp_project_dir("updater_check");
    let paths = ProjectPaths::from_root(&dir);

    let mock_router = axum::Router::new()
        .route(
            "/releases/new",
            axum::routing::get(|| async {
                axum::Json(serde_json::json!({
                    "tag_name": "v9.9.9",
                    "name": "v9.9.9 正式版",
                    "body": "新增功能与修复",
                    "html_url": "https://github.com/HBmoxiu/mihoyo-daily-runner/releases/tag/v9.9.9",
                    "published_at": "2026-12-15T12:00:00Z",
                    "assets": [
                        {
                            "name": "MihoyoDailyRunner-Setup-v9.9.9.exe",
                            "browser_download_url": "http://127.0.0.1:1/assets/MihoyoDailyRunner-Setup-v9.9.9.exe",
                            "size": 1024
                        },
                        {
                            "name": "MihoyoDailyRunner-Setup-v9.9.9.exe.sha256",
                            "browser_download_url": "http://127.0.0.1:1/assets/MihoyoDailyRunner-Setup-v9.9.9.exe.sha256",
                            "size": 100
                        }
                    ]
                }))
            }),
        )
        .route(
            "/releases/same",
            axum::routing::get(|| async {
                axum::Json(serde_json::json!({
                    "tag_name": format!("v{}", env!("CARGO_PKG_VERSION")),
                    "name": "当前版本",
                    "body": "无更新",
                    "html_url": "https://github.com/HBmoxiu/mihoyo-daily-runner/releases/latest",
                    "published_at": "2026-12-15T00:00:00Z",
                    "assets": []
                }))
            }),
        )
        .route(
            "/releases/older",
            axum::routing::get(|| async {
                axum::Json(serde_json::json!({
                    "tag_name": "v0.0.1",
                    "name": "旧版本",
                    "body": "旧版本",
                    "assets": []
                }))
            }),
        )
        .route(
            "/releases/error",
            axum::routing::get(|| async {
                (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "upstream down")
            }),
        )
        .route(
            "/releases/slow",
            axum::routing::get(|| async {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                axum::Json(serde_json::json!({ "tag_name": "v9.9.9" }))
            }),
        );

    let mock_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    let mock_srv = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, mock_router).await;
    });

    let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = dead_listener.local_addr().unwrap();
    drop(dead_listener);

    let state = ApiState::new(
        paths.clone(),
        "test".into(),
        Arc::new(DailyOrchestrator::new(paths)),
    );
    let app = build_router(state);
    let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = api_listener.local_addr().unwrap();
    let api_srv = tokio::spawn(async move {
        let _ = axum::serve(api_listener, app).await;
    });

    // 1. 有新版
    let new_url = encode_query_component(&format!("http://{}/releases/new", mock_addr));
    let (status, body) = send_http_json(
        api_addr,
        "GET",
        &format!("/api/update/check?release_url={}", new_url),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["status"].as_str(), Some("update_available"));
    assert_eq!(body["update_available"].as_bool(), Some(true));
    assert_eq!(body["degraded"].as_bool(), Some(false));
    assert_eq!(body["current_version"].as_str(), Some(env!("CARGO_PKG_VERSION")));
    assert_eq!(body["latest_version"].as_str(), Some("9.9.9"));
    assert_eq!(body["release_notes"].as_str(), Some("新增功能与修复"));
    assert_eq!(
        body["installer_name"].as_str(),
        Some("MihoyoDailyRunner-Setup-v9.9.9.exe")
    );
    assert_eq!(
        body["installer_url"].as_str(),
        Some("http://127.0.0.1:1/assets/MihoyoDailyRunner-Setup-v9.9.9.exe")
    );
    assert_eq!(
        body["sha256_url"].as_str(),
        Some("http://127.0.0.1:1/assets/MihoyoDailyRunner-Setup-v9.9.9.exe.sha256")
    );

    // /api/update/status 应反映 current_version 与 last_check
    let (st_code, st_body) = send_http_json(api_addr, "GET", "/api/update/status", None).await;
    assert_eq!(st_code, 200);
    assert_eq!(st_body["current_version"].as_str(), Some(env!("CARGO_PKG_VERSION")));
    assert_eq!(st_body["last_check"]["latest_version"].as_str(), Some("9.9.9"));

    // 2. 已是最新（同版本与更旧版本）
    for endpoint in ["/releases/same", "/releases/older"] {
        let u = encode_query_component(&format!("http://{}{}", mock_addr, endpoint));
        let (code, res) = send_http_json(
            api_addr,
            "GET",
            &format!("/api/update/check?release_url={}", u),
            None,
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(res["status"].as_str(), Some("up_to_date"));
        assert_eq!(res["update_available"].as_bool(), Some(false));
        assert_eq!(res["degraded"].as_bool(), Some(false));
    }

    // 3. 断网、服务端 500、超时均应静默降级为 HTTP 200 + degraded=true
    let dead_url = encode_query_component(&format!("http://{}/releases/latest", dead_addr));
    let err_url = encode_query_component(&format!("http://{}/releases/error", mock_addr));
    let slow_url = encode_query_component(&format!("http://{}/releases/slow", mock_addr));

    for query in [
        format!("/api/update/check?release_url={}", dead_url),
        format!("/api/update/check?release_url={}", err_url),
        format!("/api/update/check?release_url={}&timeout_secs=1", slow_url),
    ] {
        let (code, res) = send_http_json(api_addr, "GET", &query, None).await;
        assert_eq!(code, 200, "degraded check must still return 200: {:?}", res);
        assert_eq!(res["status"].as_str(), Some("degraded"));
        assert_eq!(res["update_available"].as_bool(), Some(false));
        assert_eq!(res["degraded"].as_bool(), Some(true));
        assert!(
            res["error"].as_str().is_some_and(|s| !s.trim().is_empty()),
            "degraded result must explain error: {:?}",
            res
        );
    }

    api_srv.abort();
    mock_srv.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_updater_download_sha256_verify_and_tamper_cleanup() {
    let dir = temp_project_dir("updater_download");
    let paths = ProjectPaths::from_root(&dir);
    let staging_dir = dir.join("update_staging");

    // NIST FIPS 180-4 2-block test vector:
    // SHA-256("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")
    // = 248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1
    let valid_payload: Vec<u8> = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".to_vec();
    let expected_sha256 = "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1";
    let tampered_payload: Vec<u8> = b"tampered-installer-payload-corrupted".to_vec();

    let mock_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    let base = format!("http://{}", mock_addr);

    let sha256_body = format!(
        "{}  MihoyoDailyRunner-Setup-v9.9.9.exe\n",
        expected_sha256
    );
    let valid_bytes = Arc::new(valid_payload.clone());
    let tampered_bytes = Arc::new(tampered_payload);

    let mock_router = axum::Router::new()
        .route(
            "/releases/valid",
            axum::routing::get({
                let base = base.clone();
                let len = valid_payload.len() as u64;
                move || async move {
                    axum::Json(serde_json::json!({
                        "tag_name": "v9.9.9",
                        "name": "v9.9.9",
                        "body": "ok",
                        "assets": [
                            {
                                "name": "MihoyoDailyRunner-Setup-v9.9.9.exe",
                                "browser_download_url": format!("{}/assets/MihoyoDailyRunner-Setup-v9.9.9.exe", base),
                                "size": len
                            },
                            {
                                "name": "MihoyoDailyRunner-Setup-v9.9.9.exe.sha256",
                                "browser_download_url": format!("{}/assets/MihoyoDailyRunner-Setup-v9.9.9.exe.sha256", base),
                                "size": 100
                            }
                        ]
                    }))
                }
            }),
        )
        .route(
            "/releases/tampered",
            axum::routing::get({
                let base = base.clone();
                move || async move {
                    axum::Json(serde_json::json!({
                        "tag_name": "v9.9.9",
                        "name": "v9.9.9",
                        "body": "tampered",
                        "assets": [
                            {
                                "name": "MihoyoDailyRunner-Setup-v9.9.9.exe",
                                "browser_download_url": format!("{}/assets/tampered.exe", base),
                                "size": 36
                            },
                            {
                                "name": "MihoyoDailyRunner-Setup-v9.9.9.exe.sha256",
                                "browser_download_url": format!("{}/assets/MihoyoDailyRunner-Setup-v9.9.9.exe.sha256", base),
                                "size": 100
                            }
                        ]
                    }))
                }
            }),
        )
        .route(
            "/assets/MihoyoDailyRunner-Setup-v9.9.9.exe",
            axum::routing::get({
                let data = Arc::clone(&valid_bytes);
                move || async move { (*data).clone() }
            }),
        )
        .route(
            "/assets/tampered.exe",
            axum::routing::get({
                let data = Arc::clone(&tampered_bytes);
                move || async move { (*data).clone() }
            }),
        )
        .route(
            "/assets/MihoyoDailyRunner-Setup-v9.9.9.exe.sha256",
            axum::routing::get(move || async move { sha256_body.clone() }),
        );

    let mock_srv = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, mock_router).await;
    });

    let mut state = ApiState::new(
        paths.clone(),
        "test".into(),
        Arc::new(DailyOrchestrator::new(paths)),
    );
    state.updater = Arc::new(UpdateManager::with_staging(
        state.paths.clone(),
        &staging_dir,
    ));
    let app = build_router(state);
    let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = api_listener.local_addr().unwrap();
    let api_srv = tokio::spawn(async move {
        let _ = axum::serve(api_listener, app).await;
    });

    // 1. 篡改包：SHA256 校验失败，必须立即删除临时文件并报错
    let (tamper_code, tamper_body) = send_http_json(
        api_addr,
        "POST",
        "/api/update/download",
        Some(&serde_json::json!({
            "release_url": format!("{}/releases/tampered", base)
        })),
    )
    .await;
    assert_eq!(tamper_code, 422, "expected 422 for tampered installer: {:?}", tamper_body);
    let tamper_err = tamper_body["error"].as_str().unwrap_or("");
    assert!(
        tamper_err.contains("SHA256"),
        "error should mention SHA256 mismatch: {}",
        tamper_err
    );
    if staging_dir.exists() {
        let leftovers: Vec<_> = std::fs::read_dir(&staging_dir)
            .unwrap()
            .flatten()
            .collect();
        assert!(
            leftovers.is_empty(),
            "staging dir must have zero leftover files after failed verification: {:?}",
            leftovers
        );
    }
    let (_, fail_status) = send_http_json(api_addr, "GET", "/api/update/status", None).await;
    assert_eq!(fail_status["stage"].as_str(), Some("failed"));
    assert!(fail_status["error"].as_str().is_some_and(|s| !s.is_empty()));

    // 2. 合法包：SHA256 校验通过并落盘
    let (ok_code, ok_body) = send_http_json(
        api_addr,
        "POST",
        "/api/update/download",
        Some(&serde_json::json!({
            "release_url": format!("{}/releases/valid", base)
        })),
    )
    .await;
    assert_eq!(ok_code, 200, "expected 200 for valid installer: {:?}", ok_body);
    assert_eq!(ok_body["ok"].as_bool(), Some(true));
    assert_eq!(ok_body["sha256"].as_str(), Some(expected_sha256));
    let installer_path = PathBuf::from(ok_body["installer_path"].as_str().unwrap());
    assert!(installer_path.starts_with(&staging_dir));
    assert!(installer_path.is_file());
    assert_eq!(std::fs::read(&installer_path).unwrap(), valid_payload);

    let (_, ready_status) = send_http_json(api_addr, "GET", "/api/update/status", None).await;
    assert_eq!(ready_status["stage"].as_str(), Some("ready"));
    assert_eq!(ready_status["progress"].as_f64(), Some(1.0));
    assert_eq!(ready_status["verified_sha256"].as_str(), Some(expected_sha256));

    api_srv.abort();
    mock_srv.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

struct RecordingInstallerLauncher {
    calls: std::sync::Mutex<Vec<(PathBuf, Vec<String>)>>,
}

impl RecordingInstallerLauncher {
    fn new() -> Self {
        Self {
            calls: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn take_calls(&self) -> Vec<(PathBuf, Vec<String>)> {
        self.calls.lock().unwrap().clone()
    }
}

impl InstallerLauncher for RecordingInstallerLauncher {
    fn launch(&self, installer_path: &Path, args: &[String]) -> Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push((installer_path.to_path_buf(), args.to_vec()));
        Ok(())
    }
}

#[tokio::test]
async fn test_updater_apply_launches_installer_with_install_dir_and_triggers_shutdown() {
    let dir = temp_project_dir("updater_apply");
    let install_dir = dir.join("Install Location With Spaces");
    std::fs::create_dir_all(&install_dir).unwrap();
    let paths = ProjectPaths::resolve_for_install_dir(&install_dir, &dir.join("fallback"));
    let staging_dir = dir.join("update_staging");

    let valid_payload: Vec<u8> = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".to_vec();
    let expected_sha256 = "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1";
    let sha256_body = format!(
        "{}  MihoyoDailyRunner-Setup-v9.9.9.exe\n",
        expected_sha256
    );

    let mock_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    let base = format!("http://{}", mock_addr);
    let valid_bytes = Arc::new(valid_payload);

    let mock_router = axum::Router::new()
        .route(
            "/releases/valid",
            axum::routing::get({
                let base = base.clone();
                let len = valid_bytes.len() as u64;
                move || async move {
                    axum::Json(serde_json::json!({
                        "tag_name": "v9.9.9",
                        "name": "v9.9.9",
                        "body": "ok",
                        "assets": [
                            {
                                "name": "MihoyoDailyRunner-Setup-v9.9.9.exe",
                                "browser_download_url": format!("{}/assets/MihoyoDailyRunner-Setup-v9.9.9.exe", base),
                                "size": len
                            },
                            {
                                "name": "MihoyoDailyRunner-Setup-v9.9.9.exe.sha256",
                                "browser_download_url": format!("{}/assets/MihoyoDailyRunner-Setup-v9.9.9.exe.sha256", base),
                                "size": 100
                            }
                        ]
                    }))
                }
            }),
        )
        .route(
            "/assets/MihoyoDailyRunner-Setup-v9.9.9.exe",
            axum::routing::get({
                let data = Arc::clone(&valid_bytes);
                move || async move { (*data).clone() }
            }),
        )
        .route(
            "/assets/MihoyoDailyRunner-Setup-v9.9.9.exe.sha256",
            axum::routing::get(move || async move { sha256_body.clone() }),
        );

    let mock_srv = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, mock_router).await;
    });

    let launcher = Arc::new(RecordingInstallerLauncher::new());
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);

    let mut state = ApiState::new(
        paths.clone(),
        "test".into(),
        Arc::new(DailyOrchestrator::new(paths)),
    );
    state.updater = Arc::new(UpdateManager::with_staging_and_launcher(
        state.paths.clone(),
        &staging_dir,
        launcher.clone(),
    ));
    state.shutdown_tx = Some(shutdown_tx);

    let app = build_router(state);
    let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = api_listener.local_addr().unwrap();
    let api_srv = tokio::spawn(async move {
        let _ = axum::serve(api_listener, app).await;
    });

    // 1. 未下载前直接 apply 必须被拒绝
    let (early_code, _) = send_http_json(api_addr, "POST", "/api/update/apply", None).await;
    assert_eq!(early_code, 400);
    assert!(launcher.take_calls().is_empty());
    assert!(!*shutdown_rx.borrow());

    // 2. 下载校验通过后，模拟落盘文件被篡改 (TOCTOU) 再 apply 必须拦截并删除文件且不触发退出
    let (dl_code, dl_body) = send_http_json(
        api_addr,
        "POST",
        "/api/update/download",
        Some(&serde_json::json!({
            "release_url": format!("{}/releases/valid", base)
        })),
    )
    .await;
    assert_eq!(dl_code, 200);
    let verified_path = PathBuf::from(dl_body["installer_path"].as_str().unwrap());
    std::fs::write(&verified_path, b"evil-modified-after-verify").unwrap();

    let (toctou_code, toctou_body) =
        send_http_json(api_addr, "POST", "/api/update/apply", None).await;
    assert_eq!(
        toctou_code, 422,
        "TOCTOU modified installer must be rejected: {:?}",
        toctou_body
    );
    assert!(!verified_path.exists(), "tampered file must be removed");
    assert!(launcher.take_calls().is_empty());
    assert!(!*shutdown_rx.borrow());

    // 3. 重新下载合法安装包并触发覆盖升级
    let (dl_code2, _) = send_http_json(
        api_addr,
        "POST",
        "/api/update/download",
        Some(&serde_json::json!({
            "release_url": format!("{}/releases/valid", base)
        })),
    )
    .await;
    assert_eq!(dl_code2, 200);

    let (apply_code, apply_body) =
        send_http_json(api_addr, "POST", "/api/update/apply", None).await;
    assert_eq!(apply_code, 200, "apply failed: {:?}", apply_body);
    assert_eq!(apply_body["ok"].as_bool(), Some(true));
    assert_eq!(apply_body["launched"].as_bool(), Some(true));

    let calls = launcher.take_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, verified_path);
    let args = &calls[0].1;
    for required in [
        "/SILENT",
        "/SP-",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/CLOSEAPPLICATIONS",
        "/RESTARTAPPLICATIONS",
    ] {
        assert!(args.contains(&required.to_string()), "missing arg {}: {:?}", required, args);
    }
    let expected_dir_arg = format!("/DIR={}", install_dir.to_string_lossy());
    assert!(
        args.contains(&expected_dir_arg),
        "missing {} in {:?}",
        expected_dir_arg,
        args
    );

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !*shutdown_rx.borrow() {
            shutdown_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("apply must trigger graceful backend shutdown signal");

    api_srv.abort();
    mock_srv.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_disclaimer_accepted_defaults_false_and_persists_via_config_api() {
    let dir = temp_project_dir("disclaimer_api");
    let paths = ProjectPaths::from_root(&dir);

    // 1. Legacy YAML without `disclaimer_accepted` must deserialize with `false`
    let legacy_yaml = "server: cn_official\nbackend_port: 17409\n";
    let legacy_cfg: AppConfig = serde_yaml::from_str(legacy_yaml).unwrap();
    assert!(!legacy_cfg.disclaimer_accepted);

    let state = ApiState::new(
        paths.clone(),
        "test".into(),
        Arc::new(DailyOrchestrator::new(paths.clone())),
    );
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 2. GET /api/config returns disclaimer_accepted == false by default
    let (get_code, mut cfg_json) = send_http_json(addr, "GET", "/api/config", None).await;
    assert_eq!(get_code, 200);
    assert_eq!(cfg_json["disclaimer_accepted"].as_bool(), Some(false));

    // 3. PUT /api/config persists disclaimer_accepted == true
    cfg_json["disclaimer_accepted"] = serde_json::json!(true);
    let (put_code, put_resp) = send_http_json(addr, "PUT", "/api/config", Some(&cfg_json)).await;
    assert_eq!(put_code, 200);
    assert_eq!(put_resp["disclaimer_accepted"].as_bool(), Some(true));

    // 4. Subsequent GET /api/config and load_config(&paths) both reflect persisted true
    let (get_code2, cfg_json2) = send_http_json(addr, "GET", "/api/config", None).await;
    assert_eq!(get_code2, 200);
    assert_eq!(cfg_json2["disclaimer_accepted"].as_bool(), Some(true));

    let reloaded = load_config(&paths).unwrap();
    assert!(reloaded.disclaimer_accepted);

    srv.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_repo_default_config_has_disclaimer_unaccepted() {
    let root = real_project_root();
    let raw = std::fs::read_to_string(root.join("config").join("default_config.yaml")).unwrap();
    let cfg: AppConfig = serde_yaml::from_str(&raw).unwrap();
    assert!(!cfg.disclaimer_accepted);
    assert_eq!(cfg.server, "cn_official");
    assert_eq!(cfg.registry_url, OFFICIAL_REGISTRY_URL);
}

#[tokio::test]
async fn test_studio_save_template_accepts_large_payload_over_2mb() {
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    use image::ImageFormat;
    use std::io::Cursor;

    let dir = temp_project_dir("studio_large_save");
    let paths = ProjectPaths::from_root(&dir);
    let state = ApiState::new(
        paths.clone(),
        "test".into(),
        Arc::new(DailyOrchestrator::new(paths.clone())),
    );
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Generate incompressible pseudo-random 1600x900 RGBA image so Base64 PNG > 2 MB
    let mut seed: u32 = 0x1234_5678;
    let img = RgbaImage::from_fn(1600, 900, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let r = (seed & 0xFF) as u8;
        let g = ((seed >> 8) & 0xFF) as u8;
        let b = ((seed >> 16) & 0xFF) as u8;
        Rgba([r, g, b, 255])
    });
    let mut png_bytes = Cursor::new(Vec::new());
    img.write_to(&mut png_bytes, ImageFormat::Png).unwrap();
    let b64 = B64.encode(png_bytes.into_inner());
    assert!(
        b64.len() > 2 * 1024 * 1024,
        "expected Base64 PNG > 2MB, got {} bytes",
        b64.len()
    );

    let payload = serde_json::json!({
        "image_base64": b64,
        "relative_path": "zzz/cookie_box.png",
        "roi": [0.55, 0.36, 0.67, 0.55],
        "threshold": 0.80
    });
    let (status, resp) = send_http_json(addr, "POST", "/api/studio/save-template", Some(&payload)).await;
    assert_eq!(status, 200, "unexpected status {}: {:?}", status, resp);
    assert_eq!(resp["ok"].as_bool(), Some(true));
    assert!(paths.templates_dir.join("zzz/cookie_box.png").is_file());
    assert!(paths.templates_dir.join("zzz/cookie_box.json").is_file());

    srv.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
