use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        DefaultBodyLimit, Query, State,
    },
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use image::{ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use tower_http::cors::CorsLayer;

use crate::config::{load_config, load_history, save_config, AppConfig, ProjectPaths};
use crate::core::capture::{CaptureBackend, Win32GdiCapturer};
use crate::core::preflight::{run_preflight, PreflightReport};
use crate::core::vision::{
    save_template_meta, MatchResult, OcrItem, TemplateMeta, VisionEngine,
};
use crate::core::win32_env::{
    discover_game_paths, get_dpi_info, is_admin, relaunch_as_admin, DpiInfo,
};
use crate::core::window::WindowController;
use crate::games::{all_game_specs, get_game_spec, get_templates_status, load_all_workflows};
use crate::modules::{
    get_catalog, import_module_source, install_from_catalog, list_installed_modules_info,
    uninstall_module,
};
use crate::runner::DailyOrchestrator;
use crate::updater::{
    DownloadRequest, UpdateActionError, UpdateApplyResult, UpdateCheckResult, UpdateDownloadResult,
    UpdateManager, UpdateProgressSnapshot,
};

#[derive(Clone)]
pub struct ApiState {
    pub paths: ProjectPaths,
    pub awareness_mode: String,
    pub orchestrator: Arc<DailyOrchestrator>,
    pub updater: Arc<UpdateManager>,
    pub shutdown_tx: Option<tokio::sync::watch::Sender<bool>>,
}

impl ApiState {
    pub fn new(
        paths: ProjectPaths,
        awareness_mode: String,
        orchestrator: Arc<DailyOrchestrator>,
    ) -> Self {
        let updater = Arc::new(UpdateManager::new(paths.clone()));
        Self {
            paths,
            awareness_mode,
            orchestrator,
            updater,
            shutdown_tx: None,
        }
    }
}

#[derive(Serialize)]
struct HealthResp {
    ok: bool,
    service: &'static str,
    version: &'static str,
}

#[derive(Serialize)]
struct EnvResp {
    is_admin: bool,
    dpi: DpiInfo,
    winrt_ocr_available: bool,
    project_root: String,
    install_dir: String,
    data_dir: String,
    diagnostics_dir: String,
    is_dev_mode: bool,
    using_fallback_data_dir: bool,
    discovered_games: std::collections::HashMap<String, String>,
}

#[derive(Deserialize)]
struct RelaunchAdminReq {
    #[serde(default)]
    exe_path: Option<String>,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Deserialize)]
struct StartRunReq {
    #[serde(default)]
    game_ids: Option<Vec<String>>,
    #[serde(default)]
    dry_run: Option<bool>,
}

#[derive(Deserialize, Default)]
struct PreflightReq {
    #[serde(default)]
    game_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct StudioCaptureReq {
    #[serde(default)]
    game_id: Option<String>,
}

#[derive(Serialize)]
struct StudioCaptureResp {
    image_base64: String,
    width: u32,
    height: u32,
    source_title: String,
}

#[derive(Deserialize)]
struct StudioSaveTemplateReq {
    image_base64: String,
    relative_path: String,
    roi: [f64; 4],
    #[serde(default = "default_thr")]
    threshold: f64,
}

fn default_thr() -> f64 {
    0.80
}

#[derive(Deserialize)]
struct StudioTestOcrReq {
    image_base64: String,
    #[serde(default)]
    roi: Option<[f64; 4]>,
}

#[derive(Deserialize)]
struct StudioTestTemplateReq {
    image_base64: String,
    relative_path: String,
    #[serde(default)]
    roi: Option<[f64; 4]>,
    #[serde(default)]
    threshold: Option<f64>,
}

#[derive(Deserialize)]
struct CatalogQuery {
    #[serde(default)]
    registry_url: Option<String>,
}

#[derive(Deserialize)]
struct InstallModuleReq {
    module_id: String,
    #[serde(default)]
    registry_url: Option<String>,
}

#[derive(Deserialize)]
struct ImportModuleReq {
    source: String,
}

#[derive(Deserialize)]
struct UninstallModuleReq {
    module_id: String,
    #[serde(default)]
    remove_templates: bool,
}

#[derive(Deserialize)]
struct UpdateCheckQuery {
    #[serde(default)]
    release_url: Option<String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

#[derive(Serialize)]
struct ApiError {
    error: String,
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<ApiError>) {
    (status, Json(ApiError { error: msg.into() }))
}

fn decode_base64_rgba(b64: &str) -> anyhow::Result<RgbaImage> {
    let raw_b64 = b64
        .split_once(',')
        .map(|(_, rhs)| rhs)
        .unwrap_or(b64)
        .trim();
    let bytes = B64.decode(raw_b64)?;
    let img = image::load_from_memory(&bytes)?;
    Ok(img.to_rgba8())
}

fn encode_rgba_base64(img: &RgbaImage) -> anyhow::Result<String> {
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png)?;
    Ok(B64.encode(buf.into_inner()))
}

pub fn build_router(state: ApiState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/env", get(env_info))
        .route("/api/env/relaunch-admin", post(relaunch_admin_handler))
        .route("/api/config", get(get_config_handler).put(put_config_handler))
        .route("/api/games/discover", post(discover_games_handler))
        .route("/api/workflows", get(workflows_handler))
        .route("/api/templates/status", get(templates_status_handler))
        .route("/api/modules/installed", get(modules_installed_handler))
        .route("/api/modules/catalog", get(modules_catalog_handler))
        .route("/api/modules/install", post(modules_install_handler))
        .route("/api/modules/import", post(modules_import_handler))
        .route("/api/modules/uninstall", post(modules_uninstall_handler))
        .route("/api/run/preflight", post(run_preflight_handler))
        .route("/api/run/start", post(run_start_handler))
        .route("/api/run/stop", post(run_stop_handler))
        .route("/api/run/resume", post(run_resume_handler))
        .route("/api/run/status", get(run_status_handler))
        .route("/api/history", get(history_handler))
        .route("/api/update/check", get(update_check_handler))
        .route("/api/update/status", get(update_status_handler))
        .route("/api/update/download", post(update_download_handler))
        .route("/api/update/apply", post(update_apply_handler))
        .route("/api/studio/capture", post(studio_capture_handler))
        .route("/api/studio/save-template", post(studio_save_template_handler))
        .route("/api/studio/test-ocr", post(studio_test_ocr_handler))
        .route("/api/studio/test-template", post(studio_test_template_handler))
        .route("/ws/events", get(ws_events_handler))
        .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn health() -> Json<HealthResp> {
    Json(HealthResp {
        ok: true,
        service: "mihoyo-runner-backend",
        version: env!("CARGO_PKG_VERSION"),
    })
}

async fn env_info(State(st): State<ApiState>) -> Json<EnvResp> {
    let dpi = get_dpi_info(&st.awareness_mode);
    let ocr_ok = VisionEngine::is_winrt_ocr_available();
    let specs = all_game_specs(&st.paths);
    let discovered = discover_game_paths(&specs);
    let install_dir = st.paths.install_dir.to_string_lossy().to_string();
    Json(EnvResp {
        is_admin: is_admin(),
        dpi,
        winrt_ocr_available: ocr_ok,
        project_root: install_dir.clone(),
        install_dir,
        data_dir: st.paths.data_dir.to_string_lossy().to_string(),
        diagnostics_dir: st.paths.diagnostics_dir.to_string_lossy().to_string(),
        is_dev_mode: st.paths.is_dev_mode,
        using_fallback_data_dir: st.paths.using_fallback_data_dir,
        discovered_games: discovered,
    })
}

async fn relaunch_admin_handler(
    Json(req): Json<RelaunchAdminReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    relaunch_as_admin(req.exe_path.as_deref(), &req.args)
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn get_config_handler(
    State(st): State<ApiState>,
) -> Result<Json<AppConfig>, (StatusCode, Json<ApiError>)> {
    let cfg = load_config(&st.paths)
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(cfg))
}

async fn put_config_handler(
    State(st): State<ApiState>,
    Json(cfg): Json<AppConfig>,
) -> Result<Json<AppConfig>, (StatusCode, Json<ApiError>)> {
    save_config(&st.paths, &cfg)
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(cfg))
}

async fn discover_games_handler(
    State(st): State<ApiState>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    let specs = all_game_specs(&st.paths);
    let discovered = discover_game_paths(&specs);
    let mut cfg = load_config(&st.paths)
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    for (gid, path) in &discovered {
        if let Some(g) = cfg.games.get_mut(gid) {
            if g.exe_path.trim().is_empty() {
                g.exe_path = path.clone();
            }
        }
    }
    let _ = save_config(&st.paths, &cfg);
    Ok(Json(serde_json::json!({
        "discovered": discovered,
        "config": cfg
    })))
}

async fn workflows_handler(
    State(st): State<ApiState>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    let workflows = load_all_workflows(&st.paths)
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "workflows": workflows })))
}

async fn templates_status_handler(State(st): State<ApiState>) -> Json<serde_json::Value> {
    let items = get_templates_status(&st.paths);
    Json(serde_json::json!({ "templates": items }))
}

async fn modules_installed_handler(State(st): State<ApiState>) -> Json<serde_json::Value> {
    let modules = list_installed_modules_info(&st.paths);
    Json(serde_json::json!({ "modules": modules }))
}

async fn modules_catalog_handler(
    State(st): State<ApiState>,
    Query(q): Query<CatalogQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    let paths = st.paths.clone();
    let reg_url = q.registry_url;
    let catalog = tokio::task::spawn_blocking(move || get_catalog(&paths, reg_url.as_deref()))
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| err_resp(StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(serde_json::to_value(catalog).unwrap()))
}

async fn modules_install_handler(
    State(st): State<ApiState>,
    Json(req): Json<InstallModuleReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    if st.orchestrator.is_running() {
        return Err(err_resp(
            StatusCode::CONFLICT,
            "一条龙任务正在运行中，请先停止后再安装组件",
        ));
    }
    let paths = st.paths.clone();
    let module_id = req.module_id;
    let reg_url = req.registry_url;
    let manifest = tokio::task::spawn_blocking(move || {
        install_from_catalog(&paths, &module_id, reg_url.as_deref())
    })
    .await
    .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;

    let cfg = load_config(&st.paths)
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "module": manifest,
        "config": cfg
    })))
}

async fn modules_import_handler(
    State(st): State<ApiState>,
    Json(req): Json<ImportModuleReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    if st.orchestrator.is_running() {
        return Err(err_resp(
            StatusCode::CONFLICT,
            "一条龙任务正在运行中，请先停止后再导入组件",
        ));
    }
    let paths = st.paths.clone();
    let source = req.source;
    let manifest = tokio::task::spawn_blocking(move || import_module_source(&paths, &source))
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;

    let cfg = load_config(&st.paths)
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "module": manifest,
        "config": cfg
    })))
}

async fn modules_uninstall_handler(
    State(st): State<ApiState>,
    Json(req): Json<UninstallModuleReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    if st.orchestrator.is_running() {
        return Err(err_resp(
            StatusCode::CONFLICT,
            "一条龙任务正在运行中，请先停止后再卸载组件",
        ));
    }
    let cfg = uninstall_module(&st.paths, &req.module_id, req.remove_templates)
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "config": cfg
    })))
}

async fn run_preflight_handler(
    State(st): State<ApiState>,
    Json(req): Json<PreflightReq>,
) -> Result<Json<PreflightReport>, (StatusCode, Json<ApiError>)> {
    let paths = st.paths.clone();
    let game_ids = req.game_ids;
    let report = tokio::task::spawn_blocking(move || run_preflight(&paths, game_ids.as_deref()))
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(report))
}

async fn run_start_handler(
    State(st): State<ApiState>,
    Json(req): Json<StartRunReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    st.orchestrator
        .start_async(req.game_ids, req.dry_run)
        .map_err(|e| err_resp(StatusCode::CONFLICT, e.to_string()))?;
    Ok(Json(serde_json::json!({ "started": true })))
}

async fn run_stop_handler(State(st): State<ApiState>) -> Json<serde_json::Value> {
    st.orchestrator.request_stop();
    Json(serde_json::json!({ "stopping": true }))
}

async fn run_resume_handler(State(st): State<ApiState>) -> Json<serde_json::Value> {
    st.orchestrator.request_resume();
    Json(serde_json::json!({ "resumed": true }))
}

async fn run_status_handler(State(st): State<ApiState>) -> Json<crate::runner::RunStatusSnapshot> {
    Json(st.orchestrator.snapshot())
}

async fn history_handler(State(st): State<ApiState>) -> Json<serde_json::Value> {
    let records = load_history(&st.paths);
    Json(serde_json::json!({ "records": records }))
}

async fn update_check_handler(
    State(st): State<ApiState>,
    Query(q): Query<UpdateCheckQuery>,
) -> Result<Json<UpdateCheckResult>, (StatusCode, Json<ApiError>)> {
    let updater = Arc::clone(&st.updater);
    let res = tokio::task::spawn_blocking(move || {
        updater.check_for_update(q.release_url.as_deref(), q.timeout_secs)
    })
    .await
    .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(res))
}

async fn update_status_handler(State(st): State<ApiState>) -> Json<UpdateProgressSnapshot> {
    Json(st.updater.snapshot())
}

fn map_update_action_err(err: UpdateActionError) -> (StatusCode, Json<ApiError>) {
    match err {
        UpdateActionError::Busy(msg) => err_resp(StatusCode::CONFLICT, msg),
        UpdateActionError::Sha256Mismatch(msg) => {
            err_resp(StatusCode::UNPROCESSABLE_ENTITY, msg)
        }
        UpdateActionError::Other(msg) => err_resp(StatusCode::BAD_REQUEST, msg),
    }
}

async fn update_download_handler(
    State(st): State<ApiState>,
    Json(req): Json<DownloadRequest>,
) -> Result<Json<UpdateDownloadResult>, (StatusCode, Json<ApiError>)> {
    let updater = Arc::clone(&st.updater);
    let res = tokio::task::spawn_blocking(move || updater.download_and_verify(req))
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    res.map(Json).map_err(map_update_action_err)
}

async fn update_apply_handler(
    State(st): State<ApiState>,
) -> Result<Json<UpdateApplyResult>, (StatusCode, Json<ApiError>)> {
    if st.orchestrator.is_running() {
        return Err(err_resp(
            StatusCode::CONFLICT,
            "一条龙任务正在运行中，请先停止后再应用更新",
        ));
    }
    let updater = Arc::clone(&st.updater);
    let res = tokio::task::spawn_blocking(move || updater.apply_verified_update())
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let apply_ok = res.map_err(map_update_action_err)?;

    if let Some(tx) = st.shutdown_tx.clone() {
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            let _ = tx.send(true);
        });
    }

    Ok(Json(apply_ok))
}

async fn studio_capture_handler(
    State(st): State<ApiState>,
    Json(req): Json<StudioCaptureReq>,
) -> Result<Json<StudioCaptureResp>, (StatusCode, Json<ApiError>)> {
    let ctrl = WindowController;
    let mut rect_opt = None;
    let mut source_title = "主显示器全屏".to_string();

    if let Some(gid) = req.game_id.as_deref() {
        if let Some(spec) = get_game_spec(&st.paths, gid) {
            if let Some(r) = ctrl.find_game_window(&spec.process_name, &spec.title_keywords) {
                source_title = format!("{} ({}x{})", r.title, r.width, r.height);
                rect_opt = Some(r);
            }
        }
    }

    let capturer = Win32GdiCapturer;
    let img = capturer
        .capture(rect_opt.as_ref())
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let b64 = encode_rgba_base64(&img)
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(StudioCaptureResp {
        image_base64: b64,
        width: img.width(),
        height: img.height(),
        source_title,
    }))
}

fn sanitize_rel_template_path(rel: &str) -> Result<PathBuf, String> {
    let cleaned = rel.trim().replace('\\', "/");
    if cleaned.is_empty() || cleaned.starts_with('/') || cleaned.contains("..") {
        return Err("非法的模板相对路径".into());
    }
    let with_ext = if cleaned.to_ascii_lowercase().ends_with(".png") {
        cleaned
    } else {
        format!("{}.png", cleaned)
    };
    Ok(PathBuf::from(with_ext))
}

async fn studio_save_template_handler(
    State(st): State<ApiState>,
    Json(req): Json<StudioSaveTemplateReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    let rel_path = sanitize_rel_template_path(&req.relative_path)
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e))?;
    let full_path = st.paths.templates_dir.join(&rel_path);
    if let Some(parent) = full_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    let img = decode_base64_rgba(&req.image_base64)
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, format!("解码截图失败: {}", e)))?;
    let (cropped, _) = crate::core::capture::crop_normalized_roi(&img, Some(req.roi));
    cropped
        .save(&full_path)
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // 保存时记录参考分辨率与微扩充检索区域（或直接存全图可选），这里保留规范化 ROI 略作安全边距
    let pad = 0.04;
    let search_roi = [
        (req.roi[0] - pad).clamp(0.0, 1.0),
        (req.roi[1] - pad).clamp(0.0, 1.0),
        (req.roi[2] + pad).clamp(0.0, 1.0),
        (req.roi[3] + pad).clamp(0.0, 1.0),
    ];
    let meta = TemplateMeta {
        ref_width: img.width(),
        ref_height: img.height(),
        roi: Some(search_roi),
        threshold: req.threshold,
    };
    save_template_meta(&full_path, &meta)
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({
        "ok": true,
        "saved_path": full_path.to_string_lossy(),
        "template_width": cropped.width(),
        "template_height": cropped.height(),
        "ref_width": img.width(),
        "ref_height": img.height()
    })))
}

async fn studio_test_ocr_handler(
    Json(req): Json<StudioTestOcrReq>,
) -> Result<Json<Vec<OcrItem>>, (StatusCode, Json<ApiError>)> {
    let img = decode_base64_rgba(&req.image_base64)
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, format!("解码截图失败: {}", e)))?;
    let items = tokio::task::spawn_blocking(move || VisionEngine::new().ocr(&img, req.roi))
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(items))
}

async fn studio_test_template_handler(
    State(st): State<ApiState>,
    Json(req): Json<StudioTestTemplateReq>,
) -> Result<Json<MatchResult>, (StatusCode, Json<ApiError>)> {
    let rel_path = sanitize_rel_template_path(&req.relative_path)
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e))?;
    let full_path = st.paths.templates_dir.join(&rel_path);
    let img = decode_base64_rgba(&req.image_base64)
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, format!("解码截图失败: {}", e)))?;

    let res = tokio::task::spawn_blocking(move || {
        VisionEngine::new().find_template(&img, &full_path, req.roi, req.threshold)
    })
    .await
    .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(res))
}

async fn ws_events_handler(
    ws: WebSocketUpgrade,
    State(st): State<ApiState>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws(socket, st))
}

async fn handle_ws(mut socket: WebSocket, st: ApiState) {
    let mut rx = st.orchestrator.events_tx.subscribe();
    let init_snap = st.orchestrator.snapshot();
    if let Ok(text) = serde_json::to_string(&serde_json::json!({
        "kind": "snapshot",
        "snapshot": init_snap
    })) {
        let _ = socket.send(Message::Text(text)).await;
    }

    while let Ok(ev) = rx.recv().await {
        let Ok(json) = serde_json::to_string(&ev) else {
            continue;
        };
        if socket.send(Message::Text(json)).await.is_err() {
            break;
        }
    }
}
