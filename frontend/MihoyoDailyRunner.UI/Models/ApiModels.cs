using System.Text.Json.Serialization;

namespace MihoyoDailyRunner.UI.Models;

public sealed class DpiInfo
{
    [JsonPropertyName("width")] public int Width { get; set; }
    [JsonPropertyName("height")] public int Height { get; set; }
    [JsonPropertyName("dpi")] public uint Dpi { get; set; }
    [JsonPropertyName("scale_percent")] public uint ScalePercent { get; set; }
    [JsonPropertyName("awareness_mode")] public string AwarenessMode { get; set; } = string.Empty;
}

public sealed class EnvInfoResponse
{
    [JsonPropertyName("is_admin")] public bool IsAdmin { get; set; }
    [JsonPropertyName("dpi")] public DpiInfo Dpi { get; set; } = new();
    [JsonPropertyName("winrt_ocr_available")] public bool WinrtOcrAvailable { get; set; }
    [JsonPropertyName("project_root")] public string ProjectRoot { get; set; } = string.Empty;
    [JsonPropertyName("install_dir")] public string InstallDir { get; set; } = string.Empty;
    [JsonPropertyName("data_dir")] public string DataDir { get; set; } = string.Empty;
    [JsonPropertyName("diagnostics_dir")] public string DiagnosticsDir { get; set; } = string.Empty;
    [JsonPropertyName("is_dev_mode")] public bool IsDevMode { get; set; }
    [JsonPropertyName("using_fallback_data_dir")] public bool UsingFallbackDataDir { get; set; }
    [JsonPropertyName("discovered_games")] public Dictionary<string, string> DiscoveredGames { get; set; } = new();
}

public sealed class GeneralConfig
{
    [JsonPropertyName("target_width")] public uint TargetWidth { get; set; } = 2560;
    [JsonPropertyName("target_height")] public uint TargetHeight { get; set; } = 1440;
    [JsonPropertyName("dry_run")] public bool DryRun { get; set; } = true;
    [JsonPropertyName("post_run_action")] public string PostRunAction { get; set; } = "none";
    [JsonPropertyName("click_hold_ms")] public ulong ClickHoldMs { get; set; } = 45;
    [JsonPropertyName("step_delay_ms")] public ulong StepDelayMs { get; set; } = 350;
}

public sealed class VisionConfig
{
    [JsonPropertyName("ocr_min_score")] public double OcrMinScore { get; set; } = 0.55;
    [JsonPropertyName("template_threshold")] public double TemplateThreshold { get; set; } = 0.80;
}

public sealed class DiagnosticsConfig
{
    [JsonPropertyName("enabled")] public bool Enabled { get; set; } = true;
    [JsonPropertyName("save_screenshot")] public bool SaveScreenshot { get; set; } = true;
    [JsonPropertyName("max_reports")] public uint MaxReports { get; set; } = 20;
}

public sealed class GameConfig
{
    [JsonPropertyName("enabled")] public bool Enabled { get; set; } = true;
    [JsonPropertyName("order")] public uint Order { get; set; } = 1;
    [JsonPropertyName("exe_path")] public string ExePath { get; set; } = string.Empty;
    [JsonPropertyName("close_after_done")] public bool CloseAfterDone { get; set; } = true;
    [JsonPropertyName("enabled_tasks")] public List<string> EnabledTasks { get; set; } = new();
}

public sealed class AppConfig
{
    public const string OfficialRegistryUrl = "https://raw.githubusercontent.com/HBmoxiu/mihoyo-daily-runner/registry/index.json";

    [JsonPropertyName("server")] public string Server { get; set; } = "cn_official";
    [JsonPropertyName("backend_port")] public ushort BackendPort { get; set; } = 17409;
    [JsonPropertyName("registry_url")] public string RegistryUrl { get; set; } = OfficialRegistryUrl;
    [JsonPropertyName("disclaimer_accepted")] public bool DisclaimerAccepted { get; set; }
    [JsonPropertyName("general")] public GeneralConfig General { get; set; } = new();
    [JsonPropertyName("vision")] public VisionConfig Vision { get; set; } = new();
    [JsonPropertyName("diagnostics")] public DiagnosticsConfig Diagnostics { get; set; } = new();
    [JsonPropertyName("games")] public Dictionary<string, GameConfig> Games { get; set; } = new();
}

public sealed class ResolutionRef
{
    [JsonPropertyName("width")] public uint Width { get; set; }
    [JsonPropertyName("height")] public uint Height { get; set; }
}

public sealed class WorkflowStep
{
    [JsonPropertyName("action")] public string Action { get; set; } = string.Empty;
    [JsonPropertyName("seconds")] public double? Seconds { get; set; }
    [JsonPropertyName("timeout")] public double? Timeout { get; set; }
    [JsonPropertyName("texts")] public List<string>? Texts { get; set; }
    [JsonPropertyName("template")] public string? Template { get; set; }
    [JsonPropertyName("key")] public string? Key { get; set; }
    [JsonPropertyName("optional")] public bool Optional { get; set; }
}

public sealed class WorkflowTask
{
    [JsonPropertyName("id")] public string Id { get; set; } = string.Empty;
    [JsonPropertyName("name")] public string Name { get; set; } = string.Empty;
    [JsonPropertyName("description")] public string Description { get; set; } = string.Empty;
    [JsonPropertyName("default_enabled")] public bool DefaultEnabled { get; set; }
    [JsonPropertyName("steps")] public List<WorkflowStep> Steps { get; set; } = new();
}

public sealed class WorkflowDefinition
{
    [JsonPropertyName("game_id")] public string GameId { get; set; } = string.Empty;
    [JsonPropertyName("display_name")] public string DisplayName { get; set; } = string.Empty;
    [JsonPropertyName("server")] public string Server { get; set; } = string.Empty;
    [JsonPropertyName("process_name")] public string ProcessName { get; set; } = string.Empty;
    [JsonPropertyName("reference_resolution")] public ResolutionRef ReferenceResolution { get; set; } = new();
    [JsonPropertyName("tasks")] public List<WorkflowTask> Tasks { get; set; } = new();
}

public sealed class WorkflowsResponse
{
    [JsonPropertyName("workflows")] public List<WorkflowDefinition> Workflows { get; set; } = new();
}

public sealed class TemplateStatusItem
{
    [JsonPropertyName("game_id")] public string GameId { get; set; } = string.Empty;
    [JsonPropertyName("relative_path")] public string RelativePath { get; set; } = string.Empty;
    [JsonPropertyName("display_name")] public string DisplayName { get; set; } = string.Empty;
    [JsonPropertyName("description")] public string Description { get; set; } = string.Empty;
    [JsonPropertyName("default_roi")] public double[] DefaultRoi { get; set; } = new double[4];
    [JsonPropertyName("exists")] public bool Exists { get; set; }
    [JsonPropertyName("ref_width")] public uint RefWidth { get; set; }
    [JsonPropertyName("ref_height")] public uint RefHeight { get; set; }
}

public sealed class TemplatesStatusResponse
{
    [JsonPropertyName("templates")] public List<TemplateStatusItem> Templates { get; set; } = new();
}

public sealed class RunStatusSnapshot
{
    [JsonPropertyName("status")] public string Status { get; set; } = "idle";
    [JsonPropertyName("dry_run")] public bool DryRun { get; set; } = true;
    [JsonPropertyName("current_game")] public string? CurrentGame { get; set; }
    [JsonPropertyName("current_task")] public string? CurrentTask { get; set; }
    [JsonPropertyName("progress")] public double Progress { get; set; }
    [JsonPropertyName("pause_reason")] public string PauseReason { get; set; } = string.Empty;
    [JsonPropertyName("recent_logs")] public List<string> RecentLogs { get; set; } = new();
}

public sealed class RunEvent
{
    [JsonPropertyName("kind")] public string Kind { get; set; } = string.Empty;
    [JsonPropertyName("timestamp")] public string Timestamp { get; set; } = string.Empty;
    [JsonPropertyName("status")] public string Status { get; set; } = "idle";
    [JsonPropertyName("game_id")] public string? GameId { get; set; }
    [JsonPropertyName("task_id")] public string? TaskId { get; set; }
    [JsonPropertyName("progress")] public double Progress { get; set; }
    [JsonPropertyName("message")] public string Message { get; set; } = string.Empty;
    [JsonPropertyName("snapshot")] public RunStatusSnapshot? Snapshot { get; set; }
}

public sealed class HistoryRecord
{
    [JsonPropertyName("date")] public string Date { get; set; } = string.Empty;
    [JsonPropertyName("timestamp")] public string Timestamp { get; set; } = string.Empty;
    [JsonPropertyName("game_id")] public string GameId { get; set; } = string.Empty;
    [JsonPropertyName("display_name")] public string DisplayName { get; set; } = string.Empty;
    [JsonPropertyName("status")] public string Status { get; set; } = string.Empty;
    [JsonPropertyName("dry_run")] public bool DryRun { get; set; }
    [JsonPropertyName("duration_secs")] public double DurationSecs { get; set; }
    [JsonPropertyName("completed_tasks")] public List<string> CompletedTasks { get; set; } = new();
    [JsonPropertyName("message")] public string Message { get; set; } = string.Empty;
}

public sealed class HistoryResponse
{
    [JsonPropertyName("records")] public List<HistoryRecord> Records { get; set; } = new();
}

public sealed class DiscoverResponse
{
    [JsonPropertyName("discovered")] public Dictionary<string, string> Discovered { get; set; } = new();
    [JsonPropertyName("config")] public AppConfig Config { get; set; } = new();
}

public sealed class StudioCaptureResponse
{
    [JsonPropertyName("image_base64")] public string ImageBase64 { get; set; } = string.Empty;
    [JsonPropertyName("width")] public uint Width { get; set; }
    [JsonPropertyName("height")] public uint Height { get; set; }
    [JsonPropertyName("source_title")] public string SourceTitle { get; set; } = string.Empty;
}

public sealed class OcrItem
{
    [JsonPropertyName("text")] public string Text { get; set; } = string.Empty;
    [JsonPropertyName("score")] public double Score { get; set; }
    [JsonPropertyName("box_px")] public uint[] BoxPx { get; set; } = new uint[4];
    [JsonPropertyName("center_px")] public uint[] CenterPx { get; set; } = new uint[2];
}

public sealed class MatchResult
{
    [JsonPropertyName("found")] public bool Found { get; set; }
    [JsonPropertyName("score")] public double Score { get; set; }
    [JsonPropertyName("box_px")] public uint[] BoxPx { get; set; } = new uint[4];
    [JsonPropertyName("center_px")] public uint[] CenterPx { get; set; } = new uint[2];
    [JsonPropertyName("center_norm")] public double[] CenterNorm { get; set; } = new double[2];
    [JsonPropertyName("text")] public string Text { get; set; } = string.Empty;
}

public sealed class InstalledModuleInfo
{
    [JsonPropertyName("id")] public string Id { get; set; } = string.Empty;
    [JsonPropertyName("name")] public string Name { get; set; } = string.Empty;
    [JsonPropertyName("display_name")] public string DisplayName { get; set; } = string.Empty;
    [JsonPropertyName("version")] public string Version { get; set; } = string.Empty;
    [JsonPropertyName("author")] public string Author { get; set; } = string.Empty;
    [JsonPropertyName("server")] public string Server { get; set; } = string.Empty;
    [JsonPropertyName("description")] public string Description { get; set; } = string.Empty;
    [JsonPropertyName("tags")] public List<string> Tags { get; set; } = new();
    [JsonPropertyName("process_name")] public string ProcessName { get; set; } = string.Empty;
    [JsonPropertyName("tasks_count")] public int TasksCount { get; set; }
    [JsonPropertyName("templates_ready")] public int TemplatesReady { get; set; }
    [JsonPropertyName("templates_total")] public int TemplatesTotal { get; set; }
}

public sealed class InstalledModulesResponse
{
    [JsonPropertyName("modules")] public List<InstalledModuleInfo> Modules { get; set; } = new();
}

public sealed class CatalogModuleItem
{
    [JsonPropertyName("id")] public string Id { get; set; } = string.Empty;
    [JsonPropertyName("name")] public string Name { get; set; } = string.Empty;
    [JsonPropertyName("display_name")] public string DisplayName { get; set; } = string.Empty;
    [JsonPropertyName("version")] public string Version { get; set; } = string.Empty;
    [JsonPropertyName("author")] public string Author { get; set; } = string.Empty;
    [JsonPropertyName("server")] public string Server { get; set; } = string.Empty;
    [JsonPropertyName("process_name")] public string ProcessName { get; set; } = string.Empty;
    [JsonPropertyName("description")] public string Description { get; set; } = string.Empty;
    [JsonPropertyName("tags")] public List<string> Tags { get; set; } = new();
    [JsonPropertyName("tasks_preview")] public List<string> TasksPreview { get; set; } = new();
    [JsonPropertyName("download_url")] public string DownloadUrl { get; set; } = string.Empty;
    [JsonPropertyName("installed")] public bool Installed { get; set; }
    [JsonPropertyName("installed_version")] public string? InstalledVersion { get; set; }
    [JsonPropertyName("update_available")] public bool UpdateAvailable { get; set; }
}

public sealed class CatalogResponse
{
    [JsonPropertyName("registry_name")] public string RegistryName { get; set; } = string.Empty;
    [JsonPropertyName("registry_url")] public string RegistryUrl { get; set; } = string.Empty;
    [JsonPropertyName("updated_at")] public string UpdatedAt { get; set; } = string.Empty;
    [JsonPropertyName("modules")] public List<CatalogModuleItem> Modules { get; set; } = new();
}

public sealed class ModuleActionResponse
{
    [JsonPropertyName("ok")] public bool Ok { get; set; }
    [JsonPropertyName("module")] public InstalledModuleInfo? Module { get; set; }
    [JsonPropertyName("config")] public AppConfig? Config { get; set; }
}

public sealed class PreflightIssue
{
    [JsonPropertyName("code")] public string Code { get; set; } = string.Empty;
    [JsonPropertyName("severity")] public string Severity { get; set; } = string.Empty;
    [JsonPropertyName("game_id")] public string GameId { get; set; } = string.Empty;
    [JsonPropertyName("display_name")] public string DisplayName { get; set; } = string.Empty;
    [JsonPropertyName("title")] public string Title { get; set; } = string.Empty;
    [JsonPropertyName("message")] public string Message { get; set; } = string.Empty;
    [JsonPropertyName("suggestion")] public string Suggestion { get; set; } = string.Empty;
    [JsonPropertyName("window_width")] public int? WindowWidth { get; set; }
    [JsonPropertyName("window_height")] public int? WindowHeight { get; set; }
    [JsonPropertyName("aspect_ratio")] public double? AspectRatio { get; set; }
    [JsonPropertyName("can_relaunch_admin")] public bool CanRelaunchAdmin { get; set; }
}

public sealed class PreflightReport
{
    [JsonPropertyName("can_start")] public bool CanStart { get; set; } = true;
    [JsonPropertyName("is_admin")] public bool IsAdmin { get; set; }
    [JsonPropertyName("checked_games")] public List<string> CheckedGames { get; set; } = new();
    [JsonPropertyName("blockers")] public List<PreflightIssue> Blockers { get; set; } = new();
    [JsonPropertyName("warnings")] public List<PreflightIssue> Warnings { get; set; } = new();
}

public sealed class ApiErrorResponse
{
    [JsonPropertyName("error")] public string Error { get; set; } = string.Empty;
}

public sealed class UpdateCheckResult
{
    [JsonPropertyName("status")] public string Status { get; set; } = string.Empty;
    [JsonPropertyName("current_version")] public string CurrentVersion { get; set; } = string.Empty;
    [JsonPropertyName("latest_version")] public string? LatestVersion { get; set; }
    [JsonPropertyName("update_available")] public bool UpdateAvailable { get; set; }
    [JsonPropertyName("release_name")] public string ReleaseName { get; set; } = string.Empty;
    [JsonPropertyName("release_notes")] public string ReleaseNotes { get; set; } = string.Empty;
    [JsonPropertyName("release_url")] public string ReleaseUrl { get; set; } = string.Empty;
    [JsonPropertyName("published_at")] public string PublishedAt { get; set; } = string.Empty;
    [JsonPropertyName("installer_name")] public string? InstallerName { get; set; }
    [JsonPropertyName("installer_url")] public string? InstallerUrl { get; set; }
    [JsonPropertyName("installer_size")] public ulong? InstallerSize { get; set; }
    [JsonPropertyName("sha256_url")] public string? Sha256Url { get; set; }
    [JsonPropertyName("degraded")] public bool Degraded { get; set; }
    [JsonPropertyName("error")] public string? Error { get; set; }
}

public sealed class UpdateProgressSnapshot
{
    [JsonPropertyName("stage")] public string Stage { get; set; } = "idle";
    [JsonPropertyName("current_version")] public string CurrentVersion { get; set; } = string.Empty;
    [JsonPropertyName("target_version")] public string? TargetVersion { get; set; }
    [JsonPropertyName("downloaded_bytes")] public ulong DownloadedBytes { get; set; }
    [JsonPropertyName("total_bytes")] public ulong? TotalBytes { get; set; }
    [JsonPropertyName("progress")] public double Progress { get; set; }
    [JsonPropertyName("message")] public string Message { get; set; } = string.Empty;
    [JsonPropertyName("verified_sha256")] public string? VerifiedSha256 { get; set; }
    [JsonPropertyName("installer_path")] public string? InstallerPath { get; set; }
    [JsonPropertyName("error")] public string? Error { get; set; }
    [JsonPropertyName("last_check")] public UpdateCheckResult? LastCheck { get; set; }
}

public sealed class UpdateDownloadResult
{
    [JsonPropertyName("ok")] public bool Ok { get; set; }
    [JsonPropertyName("version")] public string Version { get; set; } = string.Empty;
    [JsonPropertyName("installer_name")] public string InstallerName { get; set; } = string.Empty;
    [JsonPropertyName("installer_path")] public string InstallerPath { get; set; } = string.Empty;
    [JsonPropertyName("sha256")] public string Sha256 { get; set; } = string.Empty;
    [JsonPropertyName("bytes")] public ulong Bytes { get; set; }
}

public sealed class UpdateApplyResult
{
    [JsonPropertyName("ok")] public bool Ok { get; set; }
    [JsonPropertyName("launched")] public bool Launched { get; set; }
    [JsonPropertyName("version")] public string Version { get; set; } = string.Empty;
    [JsonPropertyName("installer_path")] public string InstallerPath { get; set; } = string.Empty;
    [JsonPropertyName("install_dir")] public string InstallDir { get; set; } = string.Empty;
    [JsonPropertyName("message")] public string Message { get; set; } = string.Empty;
}
