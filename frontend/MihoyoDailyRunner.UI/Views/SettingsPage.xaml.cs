using System.Diagnostics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using MihoyoDailyRunner.UI.Models;

namespace MihoyoDailyRunner.UI.Views;

public sealed partial class SettingsPage : Page
{
    private AppConfig? _config;
    private string _dataDir = string.Empty;
    private string _diagnosticsDir = string.Empty;
    private bool _isLoading;
    private bool _isUpdating;
    private UpdateCheckResult? _latestCheck;
    private UpdateProgressSnapshot? _updateSnapshot;
    private CancellationTokenSource? _updatePollCts;

    public SettingsPage()
    {
        this.InitializeComponent();
        Loaded += SettingsPage_Loaded;
        Unloaded += SettingsPage_Unloaded;
    }

    private async void SettingsPage_Loaded(object sender, RoutedEventArgs e)
    {
        await LoadAllAsync();
    }

    private void SettingsPage_Unloaded(object sender, RoutedEventArgs e)
    {
        _updatePollCts?.Cancel();
        _updatePollCts?.Dispose();
        _updatePollCts = null;
    }

    private async Task LoadAllAsync()
    {
        try
        {
            _isLoading = true;
            _config = await App.Backend.GetConfigAsync();
            if (_config != null)
            {
                WidthBox.Value = _config.General.TargetWidth;
                HeightBox.Value = _config.General.TargetHeight;
                OcrScoreBox.Value = _config.Vision.OcrMinScore;
                TplThresholdBox.Value = _config.Vision.TemplateThreshold;
                ClickHoldBox.Value = _config.General.ClickHoldMs;
                StepDelayBox.Value = _config.General.StepDelayMs;
                DiagnosticsEnabledToggle.IsOn = _config.Diagnostics.Enabled;
                DiagnosticsTextOnlyToggle.IsOn = !_config.Diagnostics.SaveScreenshot;
                DiagnosticsMaxReportsBox.Value = Math.Clamp(_config.Diagnostics.MaxReports, 1u, 100u);
                UpdateDiagnosticsControlsState();
            }
            var env = await App.Backend.GetEnvAsync();
            if (env != null)
            {
                _dataDir = string.IsNullOrWhiteSpace(env.DataDir) ? env.ProjectRoot : env.DataDir;
                DataDirPathBox.Text = _dataDir;
                OpenDataDirButton.IsEnabled = !string.IsNullOrWhiteSpace(_dataDir);
                DataDirStatusText.Text = env.IsDevMode
                    ? "开发模式：运行数据存放在仓库根目录。"
                    : env.UsingFallbackDataDir
                        ? "安装目录不可写，已自动回退至用户本地应用数据目录。"
                        : "安装目录优先模式：配置、游戏组件、视觉模板与历史记录均存放在安装目录内。";

                _diagnosticsDir = !string.IsNullOrWhiteSpace(env.DiagnosticsDir)
                    ? env.DiagnosticsDir
                    : string.IsNullOrWhiteSpace(_dataDir)
                        ? string.Empty
                        : Path.Combine(_dataDir, "diagnostics");
                DiagnosticsDirPathBox.Text = _diagnosticsDir;
                OpenDiagnosticsDirButton.IsEnabled = !string.IsNullOrWhiteSpace(_diagnosticsDir);
            }
            await RefreshUpdateStateAsync();
            await RefreshHistoryAsync();
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "读取设置失败", ex.Message);
        }
        finally
        {
            _isLoading = false;
        }
    }

    private void UpdateDiagnosticsControlsState()
    {
        bool enabled = DiagnosticsEnabledToggle.IsOn;
        DiagnosticsTextOnlyToggle.IsEnabled = enabled;
        DiagnosticsMaxReportsBox.IsEnabled = enabled;
    }

    private void ApplyDiagnosticsFromUi()
    {
        if (_config == null) return;
        _config.Diagnostics.Enabled = DiagnosticsEnabledToggle.IsOn;
        _config.Diagnostics.SaveScreenshot = !DiagnosticsTextOnlyToggle.IsOn;
        double maxReportsVal = DiagnosticsMaxReportsBox.Value;
        uint clampedMax = double.IsNaN(maxReportsVal)
            ? 20u
            : (uint)Math.Clamp(Math.Round(maxReportsVal), 1, 100);
        _config.Diagnostics.MaxReports = clampedMax;
    }

    private async Task RefreshHistoryAsync()
    {
        var list = await App.Backend.GetHistoryAsync();
        HistoryListView.ItemsSource = list
            .Select(r =>
                $"{r.Timestamp} | {r.DisplayName} | {(r.DryRun ? "[演练]" : "[实跑]")} | 状态={r.Status} | 耗时={r.DurationSecs:F1}s | {r.Message}")
            .ToList();
    }

    private async void SaveSettingsButton_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            _config ??= await App.Backend.GetConfigAsync();
            if (_config == null) return;

            _config.General.TargetWidth = (uint)Math.Max(1280, WidthBox.Value);
            _config.General.TargetHeight = (uint)Math.Max(720, HeightBox.Value);
            _config.Vision.OcrMinScore = OcrScoreBox.Value;
            _config.Vision.TemplateThreshold = TplThresholdBox.Value;
            _config.General.ClickHoldMs = (ulong)Math.Max(15, ClickHoldBox.Value);
            _config.General.StepDelayMs = (ulong)Math.Max(0, StepDelayBox.Value);
            ApplyDiagnosticsFromUi();

            await App.Backend.SaveConfigAsync(_config);
            ShowBar(InfoBarSeverity.Success, "设置已保存", "参数将应用于下一次运行。");
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "保存设置失败", ex.Message);
        }
    }

    private async void DiagnosticsToggle_Toggled(object sender, RoutedEventArgs e)
    {
        if (_isLoading || _config == null)
        {
            return;
        }
        UpdateDiagnosticsControlsState();
        await SaveDiagnosticsSettingsAsync();
    }

    private async void DiagnosticsMaxReportsBox_ValueChanged(NumberBox sender, NumberBoxValueChangedEventArgs args)
    {
        if (_isLoading || _config == null || double.IsNaN(args.NewValue))
        {
            return;
        }
        await SaveDiagnosticsSettingsAsync();
    }

    private async Task SaveDiagnosticsSettingsAsync()
    {
        if (_config == null)
        {
            return;
        }
        ApplyDiagnosticsFromUi();
        try
        {
            await App.Backend.SaveConfigAsync(_config);
            string summary = !_config.Diagnostics.Enabled
                ? "已关闭失败自动诊断。"
                : _config.Diagnostics.SaveScreenshot
                    ? $"已开启失败自动诊断（保留最近 {_config.Diagnostics.MaxReports} 份文本日志与截图）。"
                    : $"已切换为仅保存纯文本 OCR 诊断日志（不存截图，保留最近 {_config.Diagnostics.MaxReports} 份）。";
            ShowBar(InfoBarSeverity.Success, "诊断设置已更新", summary);
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "保存诊断设置失败", ex.Message);
        }
    }

    private async void RefreshHistoryButton_Click(object sender, RoutedEventArgs e)
    {
        await RefreshHistoryAsync();
    }

    private void OpenDataDirButton_Click(object sender, RoutedEventArgs e)
    {
        OpenDirectoryInExplorer(_dataDir, "数据目录");
    }

    private void OpenDiagnosticsDirButton_Click(object sender, RoutedEventArgs e)
    {
        OpenDirectoryInExplorer(_diagnosticsDir, "诊断目录");
    }

    private void OpenDirectoryInExplorer(string dirPath, string label)
    {
        if (string.IsNullOrWhiteSpace(dirPath))
        {
            return;
        }
        try
        {
            Directory.CreateDirectory(dirPath);
            Process.Start(new ProcessStartInfo
            {
                FileName = "explorer.exe",
                Arguments = $"\"{dirPath}\"",
                UseShellExecute = true,
            });
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, $"打开{label}失败", ex.Message);
        }
    }

    private void ShowBar(InfoBarSeverity severity, string title, string msg)
    {
        SettingsInfoBar.Severity = severity;
        SettingsInfoBar.Title = title;
        SettingsInfoBar.Message = msg;
        SettingsInfoBar.IsOpen = true;
    }

    private void ShowUpdateBar(InfoBarSeverity severity, string title, string msg)
    {
        UpdateInfoBar.Severity = severity;
        UpdateInfoBar.Title = title;
        UpdateInfoBar.Message = msg;
        UpdateInfoBar.IsOpen = true;
    }

    private async Task RefreshUpdateStateAsync()
    {
        try
        {
            var snap = await App.Backend.GetUpdateStatusAsync();
            if (snap != null)
            {
                ApplyUpdateSnapshotToUi(snap);
            }
        }
        catch
        {
            UpdateStatusText.Text = "暂时无法连接后端获取版本状态。";
        }
    }

    private void ApplyUpdateSnapshotToUi(UpdateProgressSnapshot snap)
    {
        _updateSnapshot = snap;
        if (!string.IsNullOrWhiteSpace(snap.CurrentVersion))
        {
            CurrentVersionText.Text = $"当前版本：v{snap.CurrentVersion}";
        }
        if (snap.LastCheck != null)
        {
            ApplyUpdateCheckToUi(snap.LastCheck);
        }
        else if (!string.IsNullOrWhiteSpace(snap.Message))
        {
            UpdateStatusText.Text = snap.Message;
        }

        bool showProgress = snap.Stage is "downloading" or "verifying" or "ready" or "applying";
        UpdateProgressPanel.Visibility = showProgress ? Visibility.Visible : Visibility.Collapsed;
        if (showProgress)
        {
            bool indeterminate = snap.Stage == "verifying" || (snap.Stage == "downloading" && (!snap.TotalBytes.HasValue || snap.TotalBytes.Value == 0));
            UpdateProgressBar.IsIndeterminate = indeterminate;
            if (!indeterminate)
            {
                UpdateProgressBar.Value = Math.Clamp(snap.Progress * 100.0, 0.0, 100.0);
            }

            if (snap.Stage == "downloading" && snap.TotalBytes is ulong total && total > 0)
            {
                double dlMb = snap.DownloadedBytes / (1024.0 * 1024.0);
                double totalMb = total / (1024.0 * 1024.0);
                UpdateProgressText.Text = $"{snap.Message} ({dlMb:F1} / {totalMb:F1} MB)";
            }
            else
            {
                UpdateProgressText.Text = snap.Message;
            }
        }

        if (snap.Stage == "ready")
        {
            DownloadAndUpdateButton.Content = "启动安装程序覆盖升级";
            DownloadAndUpdateButton.Visibility = Visibility.Visible;
        }
        else if (_latestCheck is { UpdateAvailable: true, Degraded: false })
        {
            DownloadAndUpdateButton.Content = "立即下载并更新";
        }
    }

    private void ApplyUpdateCheckToUi(UpdateCheckResult check)
    {
        _latestCheck = check;
        if (!string.IsNullOrWhiteSpace(check.CurrentVersion))
        {
            CurrentVersionText.Text = $"当前版本：v{check.CurrentVersion}";
        }

        if (check.Degraded)
        {
            UpdateStatusText.Text = "检查更新失败（网络不可达或超时，已静默降级）。可稍后点击「手动检查更新」重试。";
            ReleaseNotesBorder.Visibility = Visibility.Collapsed;
            DownloadAndUpdateButton.Visibility = Visibility.Collapsed;
        }
        else if (check.UpdateAvailable)
        {
            var latest = string.IsNullOrWhiteSpace(check.LatestVersion) ? "新版本" : $"v{check.LatestVersion}";
            var title = string.IsNullOrWhiteSpace(check.ReleaseName) ? latest : check.ReleaseName;
            UpdateStatusText.Text = $"发现新版本 {title}（当前 v{check.CurrentVersion}）。";
            if (!string.IsNullOrWhiteSpace(check.ReleaseNotes))
            {
                ReleaseNotesText.Text = check.ReleaseNotes;
                ReleaseNotesBorder.Visibility = Visibility.Visible;
            }
            else
            {
                ReleaseNotesBorder.Visibility = Visibility.Collapsed;
            }

            bool hasAssets = !string.IsNullOrWhiteSpace(check.InstallerUrl) && !string.IsNullOrWhiteSpace(check.Sha256Url);
            DownloadAndUpdateButton.Visibility = hasAssets ? Visibility.Visible : Visibility.Collapsed;
        }
        else
        {
            UpdateStatusText.Text = $"当前已是最新版本 v{check.CurrentVersion}。";
            ReleaseNotesBorder.Visibility = Visibility.Collapsed;
            DownloadAndUpdateButton.Visibility = Visibility.Collapsed;
        }

        App.MainWindowInstance?.UpdateBannerFromCheck(check);
    }

    public void OnStartupCheckCompleted(UpdateCheckResult check)
    {
        if (!_isUpdating)
        {
            ApplyUpdateCheckToUi(check);
        }
    }

    private async void CheckUpdateButton_Click(object sender, RoutedEventArgs e)
    {
        if (_isUpdating) return;
        CheckUpdateButton.IsEnabled = false;
        UpdateInfoBar.IsOpen = false;
        UpdateStatusText.Text = "正在从 GitHub Releases 检查最新版本...";
        try
        {
            var check = await App.Backend.CheckForUpdateAsync();
            if (check != null)
            {
                ApplyUpdateCheckToUi(check);
                if (check.Degraded)
                {
                    ShowUpdateBar(InfoBarSeverity.Warning, "检查更新未能完成", check.Error ?? "网络不可达或请求超时，已静默降级。");
                }
                else if (check.UpdateAvailable)
                {
                    var latest = string.IsNullOrWhiteSpace(check.LatestVersion) ? "" : $"v{check.LatestVersion}";
                    ShowUpdateBar(InfoBarSeverity.Informational, $"发现新版本 {latest}", "可点击「立即下载并更新」，系统将自动核对 SHA256 后覆盖升级。");
                }
                else
                {
                    ShowUpdateBar(InfoBarSeverity.Success, "已是最新版本", $"当前版本 v{check.CurrentVersion} 已是最新。");
                }
            }
        }
        catch (Exception ex)
        {
            ShowUpdateBar(InfoBarSeverity.Error, "检查更新失败", ex.Message);
        }
        finally
        {
            CheckUpdateButton.IsEnabled = true;
        }
    }

    private async void DownloadAndUpdateButton_Click(object sender, RoutedEventArgs e)
    {
        if (_isUpdating) return;
        _isUpdating = true;
        CheckUpdateButton.IsEnabled = false;
        DownloadAndUpdateButton.IsEnabled = false;
        UpdateInfoBar.IsOpen = false;

        _updatePollCts?.Cancel();
        _updatePollCts?.Dispose();
        _updatePollCts = new CancellationTokenSource();
        var pollCt = _updatePollCts.Token;

        _ = Task.Run(async () =>
        {
            while (!pollCt.IsCancellationRequested)
            {
                try
                {
                    var snap = await App.Backend.GetUpdateStatusAsync(pollCt);
                    if (snap != null)
                    {
                        DispatcherQueue.TryEnqueue(() => ApplyUpdateSnapshotToUi(snap));
                    }
                }
                catch
                {
                    // ignore transient poll errors
                }
                try
                {
                    await Task.Delay(250, pollCt);
                }
                catch
                {
                    break;
                }
            }
        }, pollCt);

        try
        {
            if (_updateSnapshot?.Stage != "ready")
            {
                var dl = await App.Backend.DownloadUpdateAsync(_latestCheck);
                if (dl == null)
                {
                    throw new InvalidOperationException("下载接口未返回有效结果");
                }
            }

            var finalSnap = await App.Backend.GetUpdateStatusAsync();
            if (finalSnap != null)
            {
                ApplyUpdateSnapshotToUi(finalSnap);
            }

            var apply = await App.Backend.ApplyUpdateAsync();
            _updatePollCts.Cancel();

            if (apply is { Launched: true })
            {
                ShowUpdateBar(InfoBarSeverity.Success, "正在启动安装向导", apply.Message);
                await (App.MainWindowInstance?.ExitForUpgradeAsync()
                    ?? App.Backend.StopBackendProcessGracefullyAsync());
            }
        }
        catch (Exception ex)
        {
            _updatePollCts.Cancel();
            var snap = await SafeGetUpdateStatusAsync();
            if (snap != null)
            {
                ApplyUpdateSnapshotToUi(snap);
            }
            ShowUpdateBar(InfoBarSeverity.Error, "更新失败", ex.Message);
        }
        finally
        {
            _isUpdating = false;
            CheckUpdateButton.IsEnabled = true;
            DownloadAndUpdateButton.IsEnabled = true;
        }
    }

    private static async Task<UpdateProgressSnapshot?> SafeGetUpdateStatusAsync()
    {
        try
        {
            return await App.Backend.GetUpdateStatusAsync();
        }
        catch
        {
            return null;
        }
    }
}
