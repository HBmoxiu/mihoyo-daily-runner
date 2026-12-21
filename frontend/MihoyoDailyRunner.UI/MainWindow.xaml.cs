using System.ComponentModel;
using System.Diagnostics;
using Microsoft.UI;
using Microsoft.UI.Text;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MihoyoDailyRunner.UI.Models;
using MihoyoDailyRunner.UI.Views;

namespace MihoyoDailyRunner.UI;

public sealed partial class MainWindow : Window
{
    private bool _xamlRootHooked;
    private bool _disclaimerAcceptedInSession;

    public MainWindow()
    {
        this.InitializeComponent();
        AppWindow.Resize(new Windows.Graphics.SizeInt32(1260, 820));
        ConfigureTitleBar();
        this.Activated += MainWindow_Activated;
        NavView.SelectedItem = NavView.MenuItems[0];
        ContentFrame.Navigate(typeof(DashboardPage));
    }

    private void ConfigureTitleBar()
    {
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(TitleBarDragArea);

        if (AppWindowTitleBar.IsCustomizationSupported())
        {
            AppWindow.TitleBar.PreferredHeightOption = TitleBarHeightOption.Tall;
            AppWindow.TitleBar.ButtonBackgroundColor = Colors.Transparent;
            AppWindow.TitleBar.ButtonInactiveBackgroundColor = Colors.Transparent;
        }

        AppTitleBar.Loaded += (_, _) =>
        {
            if (!_xamlRootHooked && AppTitleBar.XamlRoot != null)
            {
                _xamlRootHooked = true;
                AppTitleBar.XamlRoot.Changed += (_, _) => UpdateTitleBarPadding();
            }
            UpdateTitleBarPadding();
        };
        AppTitleBar.SizeChanged += (_, _) => UpdateTitleBarPadding();
    }

    private void UpdateTitleBarPadding()
    {
        double scale = AppTitleBar.XamlRoot?.RasterizationScale ?? 1.0;
        if (scale <= 0)
        {
            scale = 1.0;
        }

        LeftPaddingColumn.Width = new GridLength(AppWindow.TitleBar.LeftInset / scale);
        RightPaddingColumn.Width = new GridLength(AppWindow.TitleBar.RightInset / scale);
    }

    private void MainWindow_Activated(object sender, WindowActivatedEventArgs args)
    {
        AppTitleText.Opacity = args.WindowActivationState == WindowActivationState.Deactivated ? 0.5 : 1.0;
    }

    public async Task OnBackendReadyAsync()
    {
        if (!await EnsureDisclaimerAcceptedAsync())
        {
            return;
        }
        await LoadEnvStatusAsync();
        if (ContentFrame.Content is DashboardPage dp)
        {
            await dp.RefreshAllAsync();
        }
        _ = CheckForUpdateSilentlyAsync();
    }

    private async Task<XamlRoot?> WaitForXamlRootAsync()
    {
        if (RootGrid.XamlRoot != null)
        {
            return RootGrid.XamlRoot;
        }

        var tcs = new TaskCompletionSource<XamlRoot?>(TaskCreationOptions.RunContinuationsAsynchronously);
        void OnLoaded(object sender, RoutedEventArgs e)
        {
            RootGrid.Loaded -= OnLoaded;
            tcs.TrySetResult(RootGrid.XamlRoot);
        }

        RootGrid.Loaded += OnLoaded;
        if (RootGrid.XamlRoot != null)
        {
            RootGrid.Loaded -= OnLoaded;
            return RootGrid.XamlRoot;
        }

        var completed = await Task.WhenAny(tcs.Task, Task.Delay(5000));
        if (completed != tcs.Task)
        {
            RootGrid.Loaded -= OnLoaded;
            return RootGrid.XamlRoot;
        }

        return await tcs.Task;
    }

    private async Task<bool> EnsureDisclaimerAcceptedAsync()
    {
        if (_disclaimerAcceptedInSession)
        {
            return true;
        }

        AppConfig? cfg = null;
        try
        {
            cfg = await App.Backend.GetConfigAsync();
        }
        catch
        {
            // 后端配置读取失败时仍需展示免责声明，不得静默跳过确认
        }

        if (cfg is { DisclaimerAccepted: true })
        {
            _disclaimerAcceptedInSession = true;
            return true;
        }

        var xamlRoot = await WaitForXamlRootAsync();
        if (xamlRoot == null)
        {
            App.Backend.StopBackendProcess();
            Application.Current.Exit();
            return false;
        }

        var dialog = new ContentDialog
        {
            Title = "合规与免责声明（首次启动确认）",
            Content = BuildDisclaimerDialogContent(),
            PrimaryButtonText = "我已了解并同意，继续使用",
            CloseButtonText = "不同意并退出",
            DefaultButton = ContentDialogButton.Primary,
            XamlRoot = xamlRoot,
        };

        var result = await dialog.ShowAsync();
        if (result != ContentDialogResult.Primary)
        {
            App.Backend.StopBackendProcess();
            Application.Current.Exit();
            return false;
        }

        if (cfg != null)
        {
            cfg.DisclaimerAccepted = true;
            try
            {
                await App.Backend.SaveConfigAsync(cfg);
            }
            catch
            {
                // 保存失败不阻断本次进入，下次启动仍会再次确认
            }
        }

        _disclaimerAcceptedInSession = true;
        return true;
    }

    private static ScrollViewer BuildDisclaimerDialogContent()
    {
        var panel = new StackPanel { Spacing = 10, MinWidth = 460 };

        panel.Children.Add(new TextBlock
        {
            Text = "欢迎使用「米哈游日常助手」（Mihoyo Daily Runner）。在开始使用前，请仔细阅读并确认以下技术边界与开源免责条款：",
            TextWrapping = TextWrapping.Wrap,
            Opacity = 0.9,
        });

        var items = new (string Title, string Body)[]
        {
            (
                "1. 纯视觉与系统级输入边界",
                "本软件仅通过 Windows GDI 桌面画面捕获、Windows 原生 OCR（WinRT）、纯 Rust 视觉模板匹配及 SendInput 硬件扫描码模拟运行，绝不读取或修改游戏内存、不注入游戏进程、不拦截或篡改网络通信。"
            ),
            (
                "2. 绝不绕过人机安全验证",
                "若游戏登录或运行过程中出现滑块、拼图等人机安全验证，引擎会立即进入「人工验证暂停（Human Verification Pause）」，等待玩家手动完成验证后再恢复，绝不尝试自动绕过或替代人工完成人机验证。"
            ),
            (
                "3. 声明式游戏组件安全校验",
                "所有游戏组件仅允许包含声明式日常流程配置与静态图片资源，软件安装前会严格拦截路径穿越与任何可执行程序/脚本；若您导入第三方组件源或本地包，仍需自行核验来源可信度。"
            ),
            (
                "4. MIT 开源协议与风险自担",
                "本软件依据 MIT 协议按「现状（AS IS）」免费开源提供，与米哈游（miHoYo / HoYoverse）没有任何官方关联。建议首次试跑保持「演练模式（Dry-Run）」开启，并随时可通过 F12 紧急中断运行；因使用本软件产生的一切风险由使用者自行承担。"
            ),
        };

        foreach (var (title, body) in items)
        {
            var cardStack = new StackPanel { Spacing = 4 };
            cardStack.Children.Add(new TextBlock
            {
                Text = title,
                FontWeight = FontWeights.SemiBold,
                TextWrapping = TextWrapping.Wrap,
            });
            cardStack.Children.Add(new TextBlock
            {
                Text = body,
                TextWrapping = TextWrapping.Wrap,
                FontSize = 12,
                Opacity = 0.85,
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

        return new ScrollViewer
        {
            MaxHeight = 420,
            Content = panel,
        };
    }

    private async Task CheckForUpdateSilentlyAsync()
    {
        try
        {
            var check = await App.Backend.CheckForUpdateAsync();
            UpdateBannerFromCheck(check);
            if (check != null && ContentFrame.Content is SettingsPage sp)
            {
                sp.OnStartupCheckCompleted(check);
            }
        }
        catch
        {
            // 启动阶段版本检测失败静默降级，不阻塞正常使用
        }
    }

    public void UpdateBannerFromCheck(UpdateCheckResult? check)
    {
        if (check is { UpdateAvailable: true, Degraded: false })
        {
            var latest = string.IsNullOrWhiteSpace(check.LatestVersion) ? "新版本" : $"v{check.LatestVersion}";
            var summary = string.IsNullOrWhiteSpace(check.ReleaseNotes)
                ? $"检测到新版本 {latest}（当前 v{check.CurrentVersion}），可前往设置页下载并校验 SHA256 后覆盖升级。"
                : $"检测到新版本 {latest}（当前 v{check.CurrentVersion}）：{FirstLineSummary(check.ReleaseNotes)}";
            UpdateBanner.Title = $"发现新版本 {latest}";
            UpdateBanner.Message = summary;
            UpdateBanner.IsOpen = true;
        }
        else if (check is { UpdateAvailable: false, Degraded: false })
        {
            UpdateBanner.IsOpen = false;
        }
    }

    private static string FirstLineSummary(string notes)
    {
        var line = notes
            .Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
            .FirstOrDefault() ?? string.Empty;
        return line.Length > 90 ? line[..90] + "..." : line;
    }

    private void UpdateBannerAction_Click(object sender, RoutedEventArgs e)
    {
        NavigateToPage("settings");
    }

    public async Task ExitForUpgradeAsync()
    {
        await App.Backend.StopBackendProcessGracefullyAsync();
        Application.Current.Exit();
    }

    private async Task LoadEnvStatusAsync()
    {
        try
        {
            var env = await App.Backend.GetEnvAsync();
            if (env == null) return;

            DpiBadgeText.Text = $"{env.Dpi.Width}×{env.Dpi.Height} | {env.Dpi.ScalePercent}% DPI | OCR:{(env.WinrtOcrAvailable ? "✓" : "✗")}";
            if (env.IsAdmin)
            {
                AdminBadgeText.Text = "管理员模式 ✓";
                ElevateButton.Visibility = Visibility.Collapsed;
            }
            else
            {
                AdminBadgeText.Text = "普通权限 (游戏若提权需重启)";
                ElevateButton.Visibility = Visibility.Visible;
            }
        }
        catch
        {
            DpiBadgeText.Text = "后端连接中...";
        }
    }

    private async void ElevateButton_Click(object sender, RoutedEventArgs e)
    {
        await RelaunchAsAdminAsync();
    }

    public async Task RelaunchAsAdminAsync()
    {
        var exePath = Environment.ProcessPath;
        if (string.IsNullOrWhiteSpace(exePath)) return;

        App.Backend.StopBackendProcess();
        try
        {
            Process.Start(new ProcessStartInfo
            {
                FileName = exePath,
                UseShellExecute = true,
                Verb = "runas",
                WorkingDirectory = App.Backend.ProjectRoot,
            });
            Application.Current.Exit();
        }
        catch (Win32Exception)
        {
            // 用户取消 UAC，恢复本进程后端服务
            await App.Backend.EnsureStartedAsync();
            await OnBackendReadyAsync();
        }
    }

    public void NavigateToPage(string tag)
    {
        foreach (var obj in NavView.MenuItems)
        {
            if (obj is NavigationViewItem item && item.Tag as string == tag)
            {
                NavView.SelectedItem = item;
                break;
            }
        }
        NavigateByTag(tag);
    }

    private void NavigateByTag(string tag)
    {
        Type pageType = tag switch
        {
            "dashboard" => typeof(DashboardPage),
            "modules" => typeof(ModulesPage),
            "studio" => typeof(TemplateStudioPage),
            "workflows" => typeof(WorkflowsPage),
            "settings" => typeof(SettingsPage),
            _ => typeof(DashboardPage),
        };
        if (ContentFrame.CurrentSourcePageType != pageType)
        {
            ContentFrame.Navigate(pageType);
        }
    }

    private void NavView_SelectionChanged(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        if (args.SelectedItem is not NavigationViewItem item || item.Tag is not string tag) return;
        NavigateByTag(tag);
    }
}
