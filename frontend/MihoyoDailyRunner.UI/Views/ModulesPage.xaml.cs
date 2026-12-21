using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MihoyoDailyRunner.UI.Models;
using MihoyoDailyRunner.UI.Services;

namespace MihoyoDailyRunner.UI.Views;

public sealed partial class ModulesPage : Page
{
    private AppConfig? _config;
    private CatalogResponse? _catalog;
    private List<InstalledModuleInfo> _installed = new();
    private bool _busy;

    public ModulesPage()
    {
        this.InitializeComponent();
        Loaded += ModulesPage_Loaded;
    }

    private async void ModulesPage_Loaded(object sender, RoutedEventArgs e)
    {
        await RefreshAllAsync();
    }

    private async Task RefreshAllAsync()
    {
        try
        {
            _config = await App.Backend.GetConfigAsync();
            if (_config != null && string.IsNullOrWhiteSpace(RegistryUrlBox.Text))
            {
                RegistryUrlBox.Text = _config.RegistryUrl;
            }
            _installed = await App.Backend.GetInstalledModulesAsync();
            var url = string.IsNullOrWhiteSpace(RegistryUrlBox.Text) ? null : RegistryUrlBox.Text.Trim();
            _catalog = await App.Backend.GetModuleCatalogAsync(url);

            RenderModules();
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "加载组件源失败", ex.Message);
            RenderModules();
        }
    }

    private void RenderModules()
    {
        ModulesPanel.Children.Clear();
        var catalogCount = _catalog?.Modules.Count ?? 0;
        var regName = _catalog?.RegistryName;
        ModulesSummaryText.Text = string.IsNullOrWhiteSpace(regName)
            ? $"已安装 {_installed.Count} 个组件 · 当前源共 {catalogCount} 个可选组件"
            : $"已安装 {_installed.Count} 个组件 · {regName}（共 {catalogCount} 个可选组件）";

        var seenIds = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        if (_catalog != null)
        {
            foreach (var item in _catalog.Modules)
            {
                seenIds.Add(item.Id);
                ModulesPanel.Children.Add(BuildCatalogCard(item));
            }
        }

        // 展示通过本地包导入但不在当前目录源中的已安装组件
        foreach (var inst in _installed)
        {
            if (seenIds.Contains(inst.Id)) continue;
            ModulesPanel.Children.Add(BuildLocalOnlyInstalledCard(inst));
        }

        if (ModulesPanel.Children.Count == 0)
        {
            ModulesPanel.Children.Add(new Border
            {
                Background = (Brush)Application.Current.Resources["CardBackgroundFillColorDefaultBrush"],
                BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
                BorderThickness = new Thickness(1),
                CornerRadius = new CornerRadius(8),
                Padding = new Thickness(20),
                Child = new TextBlock
                {
                    Text = "当前组件源暂无可用组件，可尝试点击「恢复默认源」或直接「导入本地包 (.zip)」。",
                    Opacity = 0.75,
                },
            });
        }
    }

    private Border BuildCatalogCard(CatalogModuleItem item)
    {
        var grid = new Grid { ColumnSpacing = 16 };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

        var infoStack = new StackPanel { Spacing = 6 };
        var headerRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10 };
        headerRow.Children.Add(new TextBlock
        {
            Text = item.Name,
            FontSize = 16,
            FontWeight = FontWeights.SemiBold,
            VerticalAlignment = VerticalAlignment.Center,
        });
        headerRow.Children.Add(CreateTagBadge($"v{item.Version}"));
        if (!string.IsNullOrWhiteSpace(item.Server))
        {
            headerRow.Children.Add(CreateTagBadge(item.Server));
        }
        if (!string.IsNullOrWhiteSpace(item.ProcessName))
        {
            headerRow.Children.Add(CreateTagBadge(item.ProcessName));
        }
        if (item.Installed)
        {
            headerRow.Children.Add(CreateTagBadge(item.UpdateAvailable
                ? $"已安装 v{item.InstalledVersion} (可更新)"
                : "已安装 ✓"));
        }
        infoStack.Children.Add(headerRow);

        infoStack.Children.Add(new TextBlock
        {
            Text = item.Description,
            TextWrapping = TextWrapping.Wrap,
            Opacity = 0.85,
            FontSize = 13,
        });

        if (item.TasksPreview.Count > 0)
        {
            infoStack.Children.Add(new TextBlock
            {
                Text = "包含流程：" + string.Join(" · ", item.TasksPreview),
                TextWrapping = TextWrapping.Wrap,
                Opacity = 0.65,
                FontSize = 12,
            });
        }

        Grid.SetColumn(infoStack, 0);
        grid.Children.Add(infoStack);

        var actions = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 8,
            VerticalAlignment = VerticalAlignment.Center,
        };

        if (!item.Installed)
        {
            var installBtn = new Button
            {
                Content = "下载并安装",
                Tag = item.Id,
                Style = (Style)Application.Current.Resources["AccentButtonStyle"],
            };
            installBtn.Click += InstallCatalogModule_Click;
            actions.Children.Add(installBtn);
        }
        else
        {
            var reinstallBtn = new Button
            {
                Content = item.UpdateAvailable ? "更新组件" : "重新安装",
                Tag = item.Id,
            };
            reinstallBtn.Click += InstallCatalogModule_Click;
            actions.Children.Add(reinstallBtn);

            var uninstallBtn = new Button
            {
                Content = "卸载",
                Tag = item.Id,
            };
            uninstallBtn.Click += UninstallModule_Click;
            actions.Children.Add(uninstallBtn);
        }

        Grid.SetColumn(actions, 1);
        grid.Children.Add(actions);

        return new Border
        {
            Background = (Brush)Application.Current.Resources["CardBackgroundFillColorDefaultBrush"],
            BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(16),
            Child = grid,
        };
    }

    private Border BuildLocalOnlyInstalledCard(InstalledModuleInfo inst)
    {
        var grid = new Grid { ColumnSpacing = 16 };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

        var infoStack = new StackPanel { Spacing = 6 };
        var headerRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10 };
        headerRow.Children.Add(new TextBlock
        {
            Text = inst.Name,
            FontSize = 16,
            FontWeight = FontWeights.SemiBold,
            VerticalAlignment = VerticalAlignment.Center,
        });
        headerRow.Children.Add(CreateTagBadge($"v{inst.Version}"));
        headerRow.Children.Add(CreateTagBadge("本地已安装 ✓"));
        if (!string.IsNullOrWhiteSpace(inst.ProcessName))
        {
            headerRow.Children.Add(CreateTagBadge(inst.ProcessName));
        }
        infoStack.Children.Add(headerRow);

        infoStack.Children.Add(new TextBlock
        {
            Text = string.IsNullOrWhiteSpace(inst.Description)
                ? $"包含 {inst.TasksCount} 个任务 · 已采集模板 {inst.TemplatesReady}/{inst.TemplatesTotal}"
                : $"{inst.Description}（任务数: {inst.TasksCount} | 模板: {inst.TemplatesReady}/{inst.TemplatesTotal}）",
            TextWrapping = TextWrapping.Wrap,
            Opacity = 0.85,
            FontSize = 13,
        });

        Grid.SetColumn(infoStack, 0);
        grid.Children.Add(infoStack);

        var uninstallBtn = new Button
        {
            Content = "卸载",
            Tag = inst.Id,
            VerticalAlignment = VerticalAlignment.Center,
        };
        uninstallBtn.Click += UninstallModule_Click;
        Grid.SetColumn(uninstallBtn, 1);
        grid.Children.Add(uninstallBtn);

        return new Border
        {
            Background = (Brush)Application.Current.Resources["CardBackgroundFillColorDefaultBrush"],
            BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(16),
            Child = grid,
        };
    }

    private static Border CreateTagBadge(string text)
    {
        return new Border
        {
            Background = (Brush)Application.Current.Resources["SubtleFillColorSecondaryBrush"],
            CornerRadius = new CornerRadius(4),
            Padding = new Thickness(8, 2, 8, 2),
            VerticalAlignment = VerticalAlignment.Center,
            Child = new TextBlock
            {
                Text = text,
                FontSize = 11,
                Opacity = 0.85,
            },
        };
    }

    private async void InstallCatalogModule_Click(object sender, RoutedEventArgs e)
    {
        if (_busy || sender is not Button btn || btn.Tag is not string moduleId) return;
        try
        {
            _busy = true;
            btn.IsEnabled = false;
            var url = string.IsNullOrWhiteSpace(RegistryUrlBox.Text) ? null : RegistryUrlBox.Text.Trim();
            ShowBar(InfoBarSeverity.Informational, "正在下载并安装组件", $"正在安装 {moduleId} ...");
            var res = await App.Backend.InstallModuleAsync(moduleId, url);
            var exePath = res?.Config?.Games.TryGetValue(moduleId, out var g) == true ? g.ExePath : "";
            var pathMsg = string.IsNullOrWhiteSpace(exePath)
                ? "未自动扫描到游戏客户端，可在「路径与流程配置」中手动选择。"
                : $"已自动匹配客户端路径: {exePath}";
            await RefreshAllAsync();
            ShowBar(InfoBarSeverity.Success, $"组件 {res?.Module?.DisplayName ?? moduleId} 安装成功", pathMsg);
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "安装组件失败", ex.Message);
        }
        finally
        {
            _busy = false;
            btn.IsEnabled = true;
        }
    }

    private async void UninstallModule_Click(object sender, RoutedEventArgs e)
    {
        if (_busy || sender is not Button btn || btn.Tag is not string moduleId) return;
        try
        {
            _busy = true;
            btn.IsEnabled = false;
            await App.Backend.UninstallModuleAsync(moduleId, removeTemplates: false);
            await RefreshAllAsync();
            ShowBar(InfoBarSeverity.Success, "已卸载组件", $"组件 {moduleId} 已移除（已保留你自采的 2K 模板文件）。");
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "卸载组件失败", ex.Message);
        }
        finally
        {
            _busy = false;
            btn.IsEnabled = true;
        }
    }

    private async void ImportZipButton_Click(object sender, RoutedEventArgs e)
    {
        if (_busy) return;
        try
        {
            var hwnd = App.MainWindowInstance != null
                ? WinRT.Interop.WindowNative.GetWindowHandle(App.MainWindowInstance)
                : IntPtr.Zero;
            var filePath = Win32FileDialog.PickSingleFile(
                hwnd,
                "选择本地组件包 (.zip)",
                "组件压缩包 (*.zip)\0*.zip\0所有文件 (*.*)\0*.*\0\0");
            if (string.IsNullOrEmpty(filePath)) return;

            var fileName = Path.GetFileName(filePath);
            _busy = true;
            ShowBar(InfoBarSeverity.Informational, "正在导入本地组件包", fileName);
            var res = await App.Backend.ImportModuleAsync(filePath);
            await RefreshAllAsync();
            ShowBar(InfoBarSeverity.Success, $"已导入组件 {res?.Module?.DisplayName ?? fileName}", "已添加到「一条龙控制台」。");
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, "导入本地组件包失败", ex.Message);
        }
        finally
        {
            _busy = false;
        }
    }

    private async void RefreshButton_Click(object sender, RoutedEventArgs e)
    {
        await RefreshAllAsync();
    }

    private async Task ApplyRegistryUrlAsync(string url, string successTitle, string errorTitle)
    {
        try
        {
            _config ??= await App.Backend.GetConfigAsync();
            if (_config == null) return;
            _config.RegistryUrl = url;
            await App.Backend.SaveConfigAsync(_config);
            await RefreshAllAsync();
            ShowBar(InfoBarSeverity.Success, successTitle, url);
        }
        catch (Exception ex)
        {
            ShowBar(InfoBarSeverity.Error, errorTitle, ex.Message);
        }
    }

    private async void ApplyRegistryButton_Click(object sender, RoutedEventArgs e)
    {
        var url = RegistryUrlBox.Text.Trim();
        if (string.IsNullOrEmpty(url)) url = AppConfig.OfficialRegistryUrl;
        await ApplyRegistryUrlAsync(url, "已更新组件源地址", "应用组件源失败");
    }

    private async void ResetRegistryButton_Click(object sender, RoutedEventArgs e)
    {
        RegistryUrlBox.Text = AppConfig.OfficialRegistryUrl;
        await ApplyRegistryUrlAsync(AppConfig.OfficialRegistryUrl, "已恢复默认组件源", "恢复默认源失败");
    }

    private void ShowBar(InfoBarSeverity severity, string title, string msg)
    {
        ModulesInfoBar.Severity = severity;
        ModulesInfoBar.Title = title;
        ModulesInfoBar.Message = msg;
        ModulesInfoBar.IsOpen = true;
    }
}
