using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using MihoyoDailyRunner.UI.Models;
using MihoyoDailyRunner.UI.Services;

namespace MihoyoDailyRunner.UI.Views;

public sealed partial class WorkflowsPage : Page
{
    private AppConfig? _config;
    private List<InstalledModuleInfo> _installed = new();
    private readonly Dictionary<string, TextBox> _pathBoxes = new(StringComparer.OrdinalIgnoreCase);

    public WorkflowsPage()
    {
        this.InitializeComponent();
        Loaded += WorkflowsPage_Loaded;
    }

    private async void WorkflowsPage_Loaded(object sender, RoutedEventArgs e)
    {
        await RefreshAsync();
    }

    private async Task RefreshAsync()
    {
        try
        {
            _config = await App.Backend.GetConfigAsync();
            _installed = await App.Backend.GetInstalledModulesAsync();

            RenderDynamicPathRows();

            var tpls = await App.Backend.GetTemplatesStatusAsync();
            TemplatesListView.ItemsSource = tpls
                .Select(t => $"{(t.Exists ? "✓ 已就绪" : "○ 未采集")} | [{t.GameId}] {t.DisplayName} ({t.RelativePath})")
                .ToList();

            var wfs = await App.Backend.GetWorkflowsAsync();
            var lines = new List<string>();
            foreach (var wf in wfs)
            {
                lines.Add($"【{wf.DisplayName}】进程: {wf.ProcessName} | 参考分辨率: {wf.ReferenceResolution.Width}×{wf.ReferenceResolution.Height}");
                foreach (var task in wf.Tasks)
                {
                    var actions = string.Join(" -> ", task.Steps.Select(s => s.Action));
                    lines.Add($"    • {task.Name} ({task.Id}): {actions}");
                }
            }
            WorkflowListView.ItemsSource = lines;
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "加载配置失败", ex.Message);
        }
    }

    private void RenderDynamicPathRows()
    {
        GamePathsPanel.Children.Clear();
        _pathBoxes.Clear();

        if (_installed.Count == 0)
        {
            EmptyPathsHint.Visibility = Visibility.Visible;
            DiscoverButton.IsEnabled = false;
            SavePathsButton.IsEnabled = false;
            return;
        }

        EmptyPathsHint.Visibility = Visibility.Collapsed;
        DiscoverButton.IsEnabled = true;
        SavePathsButton.IsEnabled = true;

        foreach (var mod in _installed)
        {
            var row = new Grid { ColumnSpacing = 8 };
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(190) });
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            var label = new TextBlock
            {
                Text = $"{mod.DisplayName} ({mod.ProcessName})",
                VerticalAlignment = VerticalAlignment.Center,
                TextTrimming = TextTrimming.CharacterEllipsis,
            };
            Grid.SetColumn(label, 0);
            row.Children.Add(label);

            var box = new TextBox
            {
                PlaceholderText = $"请选择 {mod.ProcessName}",
                Text = _config != null && _config.Games.TryGetValue(mod.Id, out var gc) ? gc.ExePath : "",
            };
            Grid.SetColumn(box, 1);
            row.Children.Add(box);
            _pathBoxes[mod.Id] = box;

            var browseBtn = new Button
            {
                Content = "浏览...",
                Tag = mod.Id,
            };
            browseBtn.Click += BrowseGamePath_Click;
            Grid.SetColumn(browseBtn, 2);
            row.Children.Add(browseBtn);

            GamePathsPanel.Children.Add(row);
        }
    }

    private async void DiscoverButton_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            var res = await App.Backend.DiscoverGamesAsync();
            if (res == null) return;
            _config = res.Config;
            foreach (var (gid, box) in _pathBoxes)
            {
                if (_config.Games.TryGetValue(gid, out var g))
                {
                    box.Text = g.ExePath;
                }
            }
            ShowBar(InfoBarSeverity.Success, "自动扫描完成", $"共发现 {res.Discovered.Count} 款已安装组件的客户端路径。");
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "扫描失败", ex.Message);
        }
    }

    private void BrowseGamePath_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button btn || btn.Tag is not string gid) return;
        try
        {
            var hwnd = App.MainWindowInstance != null
                ? WinRT.Interop.WindowNative.GetWindowHandle(App.MainWindowInstance)
                : IntPtr.Zero;
            var filePath = Win32FileDialog.PickSingleFile(
                hwnd,
                "选择游戏客户端程序 (.exe)",
                "可执行程序 (*.exe)\0*.exe\0所有文件 (*.*)\0*.*\0\0");
            if (string.IsNullOrEmpty(filePath)) return;

            if (_pathBoxes.TryGetValue(gid, out var box))
            {
                box.Text = filePath;
            }
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "选择程序失败", ex.Message);
        }
    }

    private async void SavePathsButton_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            _config ??= await App.Backend.GetConfigAsync();
            if (_config == null) return;
            foreach (var (gid, box) in _pathBoxes)
            {
                if (_config.Games.TryGetValue(gid, out var g))
                {
                    g.ExePath = box.Text.Trim();
                }
            }
            await App.Backend.SaveConfigAsync(_config);
            ShowBar(InfoBarSeverity.Success, "已保存路径", "配置已写入 config/user_config.yaml");
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "保存失败", ex.Message);
        }
    }

    private void GoToModulesButton_Click(object sender, RoutedEventArgs e)
    {
        App.MainWindowInstance?.NavigateToPage("modules");
    }

    private void ShowBar(InfoBarSeverity severity, string title, string msg)
    {
        PathsInfoBar.Severity = severity;
        PathsInfoBar.Title = title;
        PathsInfoBar.Message = msg;
        PathsInfoBar.IsOpen = true;
    }
}
