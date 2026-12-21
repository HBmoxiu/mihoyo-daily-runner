using System.Collections.ObjectModel;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MihoyoDailyRunner.UI.Models;

namespace MihoyoDailyRunner.UI.Views;

public sealed partial class DashboardPage : Page
{
    private readonly ObservableCollection<string> _logs = new();
    private AppConfig? _config;
    private List<InstalledModuleInfo> _installedModules = new();
    private bool _suppressSave;
    private bool _isStarting;

    public DashboardPage()
    {
        this.InitializeComponent();
        LogListView.ItemsSource = _logs;
        Loaded += DashboardPage_Loaded;
        Unloaded += DashboardPage_Unloaded;
    }

    private async void DashboardPage_Loaded(object sender, RoutedEventArgs e)
    {
        App.Backend.EventReceived -= OnBackendEvent;
        App.Backend.EventReceived += OnBackendEvent;
        await RefreshAllAsync();
    }

    private void DashboardPage_Unloaded(object sender, RoutedEventArgs e)
    {
        App.Backend.EventReceived -= OnBackendEvent;
    }

    public async Task RefreshAllAsync()
    {
        try
        {
            _suppressSave = true;
            _config = await App.Backend.GetConfigAsync();
            _installedModules = await App.Backend.GetInstalledModulesAsync();
            var workflows = await App.Backend.GetWorkflowsAsync();
            var history = await App.Backend.GetHistoryAsync();
            var snap = await App.Backend.GetRunStatusAsync();

            if (_config != null)
            {
                DryRunToggle.IsOn = _config.General.DryRun;
                SelectPostRunCombo(_config.General.post_run_action_safe());
            }

            RenderGameCards(workflows, history);

            if (snap != null)
            {
                ApplySnapshot(snap);
            }
            else
            {
                SetRunningButtons(false);
            }
        }
        catch (Exception ex)
        {
            AddLog($"[前端提示] 加载数据失败: {ex.Message}");
        }
        finally
        {
            _suppressSave = false;
        }
    }

    private void RenderGameCards(List<WorkflowDefinition> workflows, List<HistoryRecord> history)
    {
        GamesGrid.Children.Clear();
        GamesGrid.ColumnDefinitions.Clear();
        GamesGrid.RowDefinitions.Clear();

        if (_installedModules.Count == 0)
        {
            EmptyStateCard.Visibility = Visibility.Visible;
            GamesGrid.Visibility = Visibility.Collapsed;
            return;
        }

        EmptyStateCard.Visibility = Visibility.Collapsed;
        GamesGrid.Visibility = Visibility.Visible;

        var ordered = _installedModules
            .OrderBy(m => _config != null && _config.Games.TryGetValue(m.Id, out var gc) ? gc.Order : uint.MaxValue)
            .ThenBy(m => m.Id, StringComparer.OrdinalIgnoreCase)
            .ToList();

        int colCount = Math.Min(3, ordered.Count);
        for (int c = 0; c < colCount; c++)
        {
            GamesGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        }
        int rowCount = (ordered.Count + colCount - 1) / colCount;
        for (int r = 0; r < rowCount; r++)
        {
            GamesGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        }

        var today = DateTime.Now.ToString("yyyy-MM-dd");
        for (int i = 0; i < ordered.Count; i++)
        {
            var mod = ordered[i];
            var card = BuildGameCard(mod, workflows.FirstOrDefault(w => w.GameId == mod.Id), history, today);
            Grid.SetRow(card, i / colCount);
            Grid.SetColumn(card, i % colCount);
            GamesGrid.Children.Add(card);
        }
    }

    private Border BuildGameCard(
        InstalledModuleInfo mod,
        WorkflowDefinition? wf,
        List<HistoryRecord> history,
        string today)
    {
        GameConfig? gcfg = null;
        _config?.Games.TryGetValue(mod.Id, out gcfg);

        var rootStack = new StackPanel { Spacing = 10 };

        var headerGrid = new Grid();
        var enabledBox = new CheckBox
        {
            Content = mod.Name,
            Tag = mod.Id,
            FontWeight = FontWeights.SemiBold,
            FontSize = 16,
            IsChecked = gcfg?.Enabled ?? true,
        };
        enabledBox.Checked += GameConfigChanged;
        enabledBox.Unchecked += GameConfigChanged;
        headerGrid.Children.Add(enabledBox);

        var badgeText = new TextBlock
        {
            Text = GetTodayBadgeText(mod.Id, history, today),
            HorizontalAlignment = HorizontalAlignment.Right,
            VerticalAlignment = VerticalAlignment.Center,
            Opacity = 0.7,
            FontSize = 12,
        };
        headerGrid.Children.Add(badgeText);
        rootStack.Children.Add(headerGrid);

        var pathHint = new TextBlock
        {
            Text = gcfg == null || string.IsNullOrWhiteSpace(gcfg.ExePath)
                ? "未配置路径（可在「路径与流程」页自动扫描）"
                : gcfg.ExePath,
            FontSize = 12,
            Opacity = 0.7,
            TextTrimming = TextTrimming.CharacterEllipsis,
        };
        rootStack.Children.Add(pathHint);

        var tasksPanel = new StackPanel { Spacing = 4 };
        if (wf != null)
        {
            foreach (var task in wf.Tasks)
            {
                var isChecked = gcfg == null || gcfg.EnabledTasks.Count == 0
                    ? task.DefaultEnabled
                    : gcfg.EnabledTasks.Contains(task.Id);
                var cb = new CheckBox
                {
                    Content = task.Name,
                    Tag = $"{mod.Id}:{task.Id}",
                    IsChecked = isChecked,
                };
                cb.Checked += TaskCheck_Changed;
                cb.Unchecked += TaskCheck_Changed;
                tasksPanel.Children.Add(cb);
            }
        }
        rootStack.Children.Add(tasksPanel);

        var runBtn = new Button
        {
            Content = $"仅运行{mod.DisplayName}",
            Tag = mod.Id,
            HorizontalAlignment = HorizontalAlignment.Stretch,
        };
        runBtn.Click += RunSingleGame_Click;
        rootStack.Children.Add(runBtn);

        return new Border
        {
            Background = (Brush)Application.Current.Resources["CardBackgroundFillColorDefaultBrush"],
            BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(16),
            Child = rootStack,
        };
    }

    private static string GetTodayBadgeText(string gameId, List<HistoryRecord> history, string today)
    {
        var hit = history.FirstOrDefault(h => h.Date == today && h.GameId == gameId && !h.DryRun && h.Status == "completed");
        if (hit != null) return "今日已完成 ✓";
        var dryHit = history.FirstOrDefault(h => h.Date == today && h.GameId == gameId && h.DryRun && h.Status == "completed");
        return dryHit != null ? "今日已演练" : "今日未跑";
    }

    private void SelectPostRunCombo(string tag)
    {
        foreach (var item in PostRunCombo.Items.OfType<ComboBoxItem>())
        {
            if (item.Tag as string == tag)
            {
                PostRunCombo.SelectedItem = item;
                return;
            }
        }
        PostRunCombo.SelectedIndex = 0;
    }

    private async void TaskCheck_Changed(object sender, RoutedEventArgs e)
    {
        if (_suppressSave || _config == null) return;
        if (sender is CheckBox cb && cb.Tag is string tag && tag.Split(':') is [var gid, var tid])
        {
            if (!_config.Games.TryGetValue(gid, out var gcfg)) return;
            if (cb.IsChecked == true)
            {
                if (!gcfg.EnabledTasks.Contains(tid)) gcfg.EnabledTasks.Add(tid);
            }
            else
            {
                gcfg.EnabledTasks.Remove(tid);
            }
            await App.Backend.SaveConfigAsync(_config);
        }
    }

    private async void GameConfigChanged(object sender, RoutedEventArgs e)
    {
        if (_suppressSave || _config == null) return;
        if (sender is CheckBox cb && cb.Tag is string gid && _config.Games.TryGetValue(gid, out var gcfg))
        {
            gcfg.Enabled = cb.IsChecked == true;
            await App.Backend.SaveConfigAsync(_config);
        }
    }

    private async void DryRunToggle_Toggled(object sender, RoutedEventArgs e)
    {
        if (_suppressSave || _config == null) return;
        _config.General.DryRun = DryRunToggle.IsOn;
        await App.Backend.SaveConfigAsync(_config);
    }

    private async void PostRunCombo_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_suppressSave || _config == null) return;
        if (PostRunCombo.SelectedItem is ComboBoxItem item && item.Tag is string tag)
        {
            _config.General.PostRunAction = tag;
            await App.Backend.SaveConfigAsync(_config);
        }
    }

    private async void StartAllButton_Click(object sender, RoutedEventArgs e)
    {
        await StartRunInternalAsync(null);
    }

    private async void RunSingleGame_Click(object sender, RoutedEventArgs e)
    {
        if (sender is Button btn && btn.Tag is string gid)
        {
            await StartRunInternalAsync(new List<string> { gid });
        }
    }

    private async Task StartRunInternalAsync(List<string>? gameIds)
    {
        if (_isStarting) return;
        _isStarting = true;
        try
        {
            var preflight = await App.Backend.RunPreflightAsync(gameIds);
            if (preflight == null)
            {
                AddLog("[启动失败] 运行前防呆体检返回空结果，已中止启动。");
                return;
            }
            bool ignoredWarnings = false;

            if (!preflight.CanStart || preflight.Blockers.Count > 0)
            {
                foreach (var b in preflight.Blockers)
                {
                    AddLog($"[防呆体检阻断] {b.DisplayName}：{b.Title} - {b.Suggestion}");
                }

                bool hasAdminRelaunch = preflight.Blockers.Any(b => b.CanRelaunchAdmin);
                var dialog = new ContentDialog
                {
                    Title = "运行前防呆体检未通过",
                    Content = BuildPreflightDialogContent(preflight.Blockers, preflight.Warnings),
                    CloseButtonText = hasAdminRelaunch ? "取消" : "知道了，去调整",
                    DefaultButton = hasAdminRelaunch ? ContentDialogButton.Primary : ContentDialogButton.Close,
                    XamlRoot = this.XamlRoot,
                };
                if (hasAdminRelaunch)
                {
                    dialog.PrimaryButtonText = "以管理员身份重启";
                }

                var result = await dialog.ShowAsync();
                if (result == ContentDialogResult.Primary && hasAdminRelaunch)
                {
                    AddLog("[防呆体检] 正在请求以管理员身份重启助手...");
                    if (App.MainWindowInstance != null)
                    {
                        await App.MainWindowInstance.RelaunchAsAdminAsync();
                    }
                }
                return;
            }

            if (preflight.Warnings.Count > 0)
            {
                var warnDialog = new ContentDialog
                {
                    Title = "运行前防呆体检提醒",
                    Content = BuildPreflightDialogContent(new List<PreflightIssue>(), preflight.Warnings),
                    PrimaryButtonText = "忽略警告，继续运行",
                    CloseButtonText = "中止并去调整",
                    DefaultButton = ContentDialogButton.Close,
                    XamlRoot = this.XamlRoot,
                };

                var result = await warnDialog.ShowAsync();
                if (result != ContentDialogResult.Primary)
                {
                    AddLog("[防呆体检] 已中止启动，请调整游戏窗口分辨率后重试。");
                    return;
                }
                ignoredWarnings = true;
            }

            _logs.Clear();
            if (ignoredWarnings)
            {
                AddLog("[防呆体检] 用户已确认忽略窗口比例警告，继续启动。");
            }
            await App.Backend.StartRunAsync(gameIds, DryRunToggle.IsOn);
            SetRunningButtons(true);
        }
        catch (Exception ex)
        {
            AddLog($"[启动失败] {ex.Message}");
        }
        finally
        {
            _isStarting = false;
        }
    }

    private static ScrollViewer BuildPreflightDialogContent(List<PreflightIssue> blockers, List<PreflightIssue> warnings)
    {
        var panel = new StackPanel { Spacing = 10, MinWidth = 440 };

        void AppendIssues(string sectionTitle, List<PreflightIssue> issues)
        {
            if (issues.Count == 0) return;
            panel.Children.Add(new TextBlock
            {
                Text = sectionTitle,
                FontWeight = FontWeights.SemiBold,
                Opacity = 0.88,
            });
            foreach (var issue in issues)
            {
                var cardStack = new StackPanel { Spacing = 4 };
                var titleLine = issue.WindowWidth is int w && issue.WindowHeight is int h
                    ? $"[{issue.DisplayName}] {issue.Title}（{w}×{h}）"
                    : $"[{issue.DisplayName}] {issue.Title}";
                cardStack.Children.Add(new TextBlock
                {
                    Text = titleLine,
                    FontWeight = FontWeights.SemiBold,
                    TextWrapping = TextWrapping.Wrap,
                });
                cardStack.Children.Add(new TextBlock
                {
                    Text = issue.Message,
                    TextWrapping = TextWrapping.Wrap,
                    FontSize = 12,
                    Opacity = 0.85,
                });
                cardStack.Children.Add(new TextBlock
                {
                    Text = $"建议：{issue.Suggestion}",
                    TextWrapping = TextWrapping.Wrap,
                    FontSize = 12,
                    Opacity = 0.72,
                });

                panel.Children.Add(new Border
                {
                    Background = (Brush)Application.Current.Resources["CardBackgroundFillColorDefaultBrush"],
                    BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
                    BorderThickness = new Thickness(1),
                    CornerRadius = new CornerRadius(6),
                    Padding = new Thickness(12, 8, 12, 8),
                    Child = cardStack,
                });
            }
        }

        AppendIssues("阻断项（需处理后才能启动）：", blockers);
        AppendIssues("警告项（可能影响识别精度）：", warnings);

        return new ScrollViewer
        {
            MaxHeight = 420,
            Content = panel,
        };
    }

    private async void StopButton_Click(object sender, RoutedEventArgs e)
    {
        await App.Backend.StopRunAsync();
    }

    private async void ResumeButton_Click(object sender, RoutedEventArgs e)
    {
        await App.Backend.ResumeRunAsync();
        PauseBanner.IsOpen = false;
    }

    private void ClearLogsButton_Click(object sender, RoutedEventArgs e)
    {
        _logs.Clear();
    }

    private void OpenModuleStoreButton_Click(object sender, RoutedEventArgs e)
    {
        App.MainWindowInstance?.NavigateToPage("modules");
    }

    private async void DownloadModulesButton_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            var catalog = await App.Backend.GetModuleCatalogAsync();
            if (catalog == null || catalog.Modules.Count == 0)
            {
                AddLog("[组件下载] 当前组件源中没有可用组件，请前往「组件商店」检查源地址或导入本地包。");
                App.MainWindowInstance?.NavigateToPage("modules");
                return;
            }

            var panel = new StackPanel { Spacing = 10, MinWidth = 440 };
            panel.Children.Add(new TextBlock
            {
                Text = $"组件源：{catalog.RegistryName}（请勾选需要下载并添加的游戏一条龙组件）",
                TextWrapping = TextWrapping.Wrap,
                Opacity = 0.85,
            });

            var checkBoxes = new List<CheckBox>();
            foreach (var item in catalog.Modules)
            {
                var row = new Border
                {
                    Background = (Brush)Application.Current.Resources["CardBackgroundFillColorDefaultBrush"],
                    BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
                    BorderThickness = new Thickness(1),
                    CornerRadius = new CornerRadius(6),
                    Padding = new Thickness(12, 8, 12, 8),
                };

                var rowStack = new StackPanel { Spacing = 4 };
                var cb = new CheckBox
                {
                    Content = item.Installed
                        ? $"{item.Name} v{item.Version}（已安装）"
                        : $"{item.Name} v{item.Version}",
                    Tag = item.Id,
                    IsChecked = item.Installed,
                    IsEnabled = !item.Installed,
                    FontWeight = FontWeights.SemiBold,
                };
                checkBoxes.Add(cb);
                rowStack.Children.Add(cb);

                rowStack.Children.Add(new TextBlock
                {
                    Text = item.Description,
                    TextWrapping = TextWrapping.Wrap,
                    FontSize = 12,
                    Opacity = 0.78,
                });

                if (item.TasksPreview.Count > 0)
                {
                    rowStack.Children.Add(new TextBlock
                    {
                        Text = "任务：" + string.Join(" · ", item.TasksPreview),
                        TextWrapping = TextWrapping.Wrap,
                        FontSize = 11,
                        Opacity = 0.62,
                    });
                }

                row.Child = rowStack;
                panel.Children.Add(row);
            }

            var scroll = new ScrollViewer
            {
                MaxHeight = 420,
                Content = panel,
            };

            var dialog = new ContentDialog
            {
                Title = "下载游戏日常组件",
                Content = scroll,
                PrimaryButtonText = "下载并添加所选组件",
                SecondaryButtonText = "前往组件商店",
                CloseButtonText = "取消",
                DefaultButton = ContentDialogButton.Primary,
                XamlRoot = this.XamlRoot,
            };

            var result = await dialog.ShowAsync();
            if (result == ContentDialogResult.Secondary)
            {
                App.MainWindowInstance?.NavigateToPage("modules");
                return;
            }
            if (result != ContentDialogResult.Primary)
            {
                return;
            }

            var toInstall = checkBoxes
                .Where(c => c.IsEnabled && c.IsChecked == true && c.Tag is string)
                .Select(c => (string)c.Tag)
                .ToList();

            if (toInstall.Count == 0)
            {
                AddLog("[组件下载] 未勾选新的待安装组件。");
                return;
            }

            foreach (var mid in toInstall)
            {
                AddLog($"[组件下载] 正在下载并安装组件: {mid} ...");
                var res = await App.Backend.InstallModuleAsync(mid, catalog.RegistryUrl);
                var exe = res?.Config?.Games.TryGetValue(mid, out var g) == true ? g.ExePath : "";
                if (!string.IsNullOrWhiteSpace(exe))
                {
                    AddLog($"[组件下载] ✓ {res?.Module?.DisplayName ?? mid} 安装成功，已自动匹配路径: {exe}");
                }
                else
                {
                    AddLog($"[组件下载] ✓ {res?.Module?.DisplayName ?? mid} 安装成功。");
                }
            }

            await RefreshAllAsync();
        }
        catch (Exception ex)
        {
            AddLog($"[组件下载失败] {ex.Message}");
        }
    }

    private void OnBackendEvent(RunEvent ev)
    {
        DispatcherQueue.TryEnqueue(() =>
        {
            if (ev.Kind == "snapshot" && ev.Snapshot != null)
            {
                ApplySnapshot(ev.Snapshot);
                return;
            }

            if (ev.Kind == "log" && !string.IsNullOrEmpty(ev.Message))
            {
                AddLog(ev.Message);
            }

            UpdateStatusUI(ev.Status, ev.GameId, ev.TaskId, ev.Progress, ev.Message);
        });
    }

    private void ApplySnapshot(RunStatusSnapshot snap)
    {
        _logs.Clear();
        foreach (var l in snap.RecentLogs)
        {
            _logs.Add(l);
        }
        UpdateStatusUI(snap.Status, snap.current_game_safe(), snap.current_task_safe(), snap.Progress, snap.PauseReason);
    }

    private void UpdateStatusUI(string status, string? gameId, string? taskId, double progress, string message)
    {
        RunProgressBar.Value = Math.Clamp(progress * 100.0, 0, 100);
        var active = status is "running" or "paused_for_user";
        SetRunningButtons(active);

        StatusText.Text = status switch
        {
            "running" => "状态：正在运行",
            "paused_for_user" => "状态：等待人工处理",
            "stopped" => "状态：已手动停止",
            "completed" => "状态：全部完成 ✓",
            "failed" => "状态：运行出错",
            _ => "状态：空闲待命",
        };
        CurrentTaskText.Text = string.IsNullOrEmpty(gameId)
            ? "当前任务：—"
            : $"当前：{gameId} / {taskId ?? "—"}";

        if (status == "paused_for_user")
        {
            PauseBanner.Message = string.IsNullOrEmpty(message)
                ? "检测到登录或人机安全验证，请手动完成后点击「继续运行」。"
                : message;
            PauseBanner.IsOpen = true;
        }
        else
        {
            PauseBanner.IsOpen = false;
        }
    }

    private void SetRunningButtons(bool running)
    {
        StartAllButton.IsEnabled = !running && _installedModules.Count > 0;
        StopButton.IsEnabled = running;
        DownloadModulesButton.IsEnabled = !running;
    }

    private void AddLog(string line)
    {
        _logs.Add(line);
        while (_logs.Count > 300)
        {
            _logs.RemoveAt(0);
        }
        if (_logs.Count > 0)
        {
            LogListView.ScrollIntoView(_logs[^1]);
        }
    }
}

internal static class ModelCompatExtensions
{
    public static string post_run_action_safe(this GeneralConfig g) =>
        string.IsNullOrEmpty(g.PostRunAction) ? "none" : g.PostRunAction;

    public static string? current_game_safe(this RunStatusSnapshot s) => s.CurrentGame;
    public static string? current_task_safe(this RunStatusSnapshot s) => s.CurrentTask;
}
