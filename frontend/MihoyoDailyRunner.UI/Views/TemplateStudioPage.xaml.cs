using System.Runtime.InteropServices.WindowsRuntime;
using Microsoft.UI;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Microsoft.UI.Xaml.Shapes;
using MihoyoDailyRunner.UI.Models;
using MihoyoDailyRunner.UI.Services;
using Windows.Foundation;
using Windows.Storage.Streams;

namespace MihoyoDailyRunner.UI.Views;

public sealed partial class TemplateStudioPage : Page
{
    private List<TemplateStatusItem> _allPresets = new();
    private string? _currentImageBase64;
    private uint _imgWidth;
    private uint _imgHeight;
    private bool _isDragging;
    private Point _dragStart;
    private double[]? _selectedRoi;

    public TemplateStudioPage()
    {
        this.InitializeComponent();
        Loaded += TemplateStudioPage_Loaded;
    }

    private async void TemplateStudioPage_Loaded(object sender, RoutedEventArgs e)
    {
        await RefreshModulesAndPresetsAsync();
    }

    private async Task RefreshModulesAndPresetsAsync()
    {
        try
        {
            var installed = await App.Backend.GetInstalledModulesAsync();
            var prevGid = (GameCombo.SelectedItem as ComboBoxItem)?.Tag as string;

            GameCombo.Items.Clear();
            foreach (var mod in installed)
            {
                GameCombo.Items.Add(new ComboBoxItem
                {
                    Content = mod.DisplayName,
                    Tag = mod.Id,
                });
            }

            _allPresets = await App.Backend.GetTemplatesStatusAsync();

            if (GameCombo.Items.Count == 0)
            {
                PresetCombo.Items.Clear();
                ShowInfo(InfoBarSeverity.Informational, "尚未安装游戏组件", "当前未安装任何游戏组件。请先前往「组件商店」下载添加游戏，或直接加载本地截图并自定义模板路径。");
                return;
            }

            var targetIdx = 0;
            if (!string.IsNullOrEmpty(prevGid))
            {
                for (int i = 0; i < GameCombo.Items.Count; i++)
                {
                    if (GameCombo.Items[i] is ComboBoxItem cbi && cbi.Tag as string == prevGid)
                    {
                        targetIdx = i;
                        break;
                    }
                }
            }
            GameCombo.SelectedIndex = targetIdx;
            PopulatePresetsForSelectedGame();
        }
        catch (Exception ex)
        {
            ShowInfo(InfoBarSeverity.Error, "获取组件与模板列表失败", ex.Message);
        }
    }

    private async Task RefreshPresetsAsync()
    {
        try
        {
            _allPresets = await App.Backend.GetTemplatesStatusAsync();
            PopulatePresetsForSelectedGame();
        }
        catch (Exception ex)
        {
            ShowInfo(InfoBarSeverity.Error, "获取模板列表失败", ex.Message);
        }
    }

    private void GameCombo_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        PopulatePresetsForSelectedGame();
    }

    private void PopulatePresetsForSelectedGame()
    {
        var gid = (GameCombo.SelectedItem as ComboBoxItem)?.Tag as string;
        PresetCombo.Items.Clear();
        if (string.IsNullOrEmpty(gid)) return;

        foreach (var item in _allPresets.Where(t => t.GameId == gid))
        {
            var mark = item.Exists ? "✓ 已采集" : "○ 未采集";
            PresetCombo.Items.Add(new ComboBoxItem
            {
                Content = $"[{mark}] {item.DisplayName}",
                Tag = item,
            });
        }
        if (PresetCombo.Items.Count > 0)
        {
            PresetCombo.SelectedIndex = 0;
        }
    }

    private void PresetCombo_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (PresetCombo.SelectedItem is ComboBoxItem cbi && cbi.Tag is TemplateStatusItem tpl)
        {
            CustomNameBox.Text = tpl.RelativePath;
        }
    }

    private async void CaptureWindowButton_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            var gid = (GameCombo.SelectedItem as ComboBoxItem)?.Tag as string;
            var res = await App.Backend.StudioCaptureAsync(gid);
            if (res == null) return;
            await LoadBase64ImageAsync(res.ImageBase64, res.Width, res.Height);
            ShowInfo(InfoBarSeverity.Success, "截图成功", $"来源: {res.SourceTitle}");
        }
        catch (Exception ex)
        {
            ShowInfo(InfoBarSeverity.Error, "截图失败", ex.Message);
        }
    }

    private async void LoadFileButton_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            var hwnd = App.MainWindowInstance != null
                ? WinRT.Interop.WindowNative.GetWindowHandle(App.MainWindowInstance)
                : IntPtr.Zero;

            var filePath = Win32FileDialog.PickSingleFile(
                hwnd,
                "选择本地游戏截图",
                "图片文件 (*.png;*.jpg;*.jpeg)\0*.png;*.jpg;*.jpeg\0所有文件 (*.*)\0*.*\0\0");
            if (string.IsNullOrEmpty(filePath)) return;

            var bytes = await File.ReadAllBytesAsync(filePath);
            var b64 = Convert.ToBase64String(bytes);
            await LoadBase64ImageAsync(b64, 0, 0);
            ShowInfo(InfoBarSeverity.Informational, "已加载本地截图", filePath);
        }
        catch (Exception ex)
        {
            ShowInfo(InfoBarSeverity.Error, "读取截图失败", ex.Message);
        }
    }

    private async Task LoadBase64ImageAsync(string b64, uint width, uint height)
    {
        ClearResultOverlays();
        _currentImageBase64 = b64;
        var bytes = Convert.FromBase64String(b64);
        using var stream = new InMemoryRandomAccessStream();
        await stream.WriteAsync(bytes.AsBuffer());
        stream.Seek(0);

        var bmp = new BitmapImage();
        await bmp.SetSourceAsync(stream);
        PreviewImage.Source = bmp;
        _imgWidth = width > 0 ? width : (uint)bmp.PixelWidth;
        _imgHeight = height > 0 ? height : (uint)bmp.PixelHeight;

        CanvasHost.Width = _imgWidth;
        CanvasHost.Height = _imgHeight;
        OverlayCanvas.Width = _imgWidth;
        OverlayCanvas.Height = _imgHeight;
        SelectionRect.Visibility = Visibility.Collapsed;
        _selectedRoi = null;
        RoiReadoutText.Text = $"图像尺寸: {_imgWidth}×{_imgHeight} | 请按住鼠标左键拖拽框选目标区域";
    }

    private void CanvasHost_PointerPressed(object sender, PointerRoutedEventArgs e)
    {
        if (_currentImageBase64 == null || _imgWidth == 0 || _imgHeight == 0) return;
        _isDragging = true;
        _dragStart = e.GetCurrentPoint(OverlayCanvas).Position;
        CanvasHost.CapturePointer(e.Pointer);
        Canvas.SetLeft(SelectionRect, _dragStart.X);
        Canvas.SetTop(SelectionRect, _dragStart.Y);
        SelectionRect.Width = 1;
        SelectionRect.Height = 1;
        SelectionRect.Visibility = Visibility.Visible;
    }

    private void CanvasHost_PointerMoved(object sender, PointerRoutedEventArgs e)
    {
        if (!_isDragging) return;
        var cur = e.GetCurrentPoint(OverlayCanvas).Position;
        UpdateSelectionRect(_dragStart, cur);
    }

    private void CanvasHost_PointerReleased(object sender, PointerRoutedEventArgs e)
    {
        if (!_isDragging) return;
        _isDragging = false;
        CanvasHost.ReleasePointerCapture(e.Pointer);
        var cur = e.GetCurrentPoint(OverlayCanvas).Position;
        UpdateSelectionRect(_dragStart, cur);
    }

    private void UpdateSelectionRect(Point p1, Point p2)
    {
        double x1 = Math.Clamp(Math.Min(p1.X, p2.X), 0, _imgWidth);
        double y1 = Math.Clamp(Math.Min(p1.Y, p2.Y), 0, _imgHeight);
        double x2 = Math.Clamp(Math.Max(p1.X, p2.X), 0, _imgWidth);
        double y2 = Math.Clamp(Math.Max(p1.Y, p2.Y), 0, _imgHeight);

        Canvas.SetLeft(SelectionRect, x1);
        Canvas.SetTop(SelectionRect, y1);
        SelectionRect.Width = Math.Max(1, x2 - x1);
        SelectionRect.Height = Math.Max(1, y2 - y1);

        if (x2 - x1 >= 4 && y2 - y1 >= 4 && _imgWidth > 0 && _imgHeight > 0)
        {
            _selectedRoi = new[]
            {
                x1 / _imgWidth,
                y1 / _imgHeight,
                x2 / _imgWidth,
                y2 / _imgHeight,
            };
            RoiReadoutText.Text =
                $"像素: [{(int)x1}, {(int)y1}, {(int)x2}, {(int)y2}] | 归一化: [{_selectedRoi[0]:F3}, {_selectedRoi[1]:F3}, {_selectedRoi[2]:F3}, {_selectedRoi[3]:F3}]";
        }
    }

    private async void SaveTemplateButton_Click(object sender, RoutedEventArgs e)
    {
        if (_currentImageBase64 == null || _selectedRoi == null)
        {
            ShowInfo(InfoBarSeverity.Warning, "请先截图并框选区域", "需要先加载画面并用鼠标拖出一个矩形区域。");
            return;
        }
        var rel = CustomNameBox.Text.Trim();
        if (string.IsNullOrEmpty(rel))
        {
            ShowInfo(InfoBarSeverity.Warning, "请填写模板相对路径", "例如 genshin/claim_bp.png");
            return;
        }
        try
        {
            double threshold = double.IsNaN(ThresholdBox.Value) ? 0.80 : ThresholdBox.Value;
            await App.Backend.SaveTemplateAsync(_currentImageBase64, rel, _selectedRoi, threshold);
            await RefreshPresetsAsync();
            ShowInfo(InfoBarSeverity.Success, "模板保存成功", $"已保存至 templates/{rel}（参考分辨率 {_imgWidth}×{_imgHeight}）");
        }
        catch (Exception ex)
        {
            ShowInfo(InfoBarSeverity.Error, "保存模板失败", ex.Message);
        }
    }

    private async void TestOcrButton_Click(object sender, RoutedEventArgs e)
    {
        if (_currentImageBase64 == null)
        {
            ShowInfo(InfoBarSeverity.Warning, "请先截图或加载图片", "");
            return;
        }
        try
        {
            ClearResultOverlays();
            var items = await App.Backend.TestOcrAsync(_currentImageBase64, _selectedRoi);
            foreach (var item in items)
            {
                if (item.BoxPx.Length == 4)
                {
                    DrawOverlayBox(item.BoxPx, item.Text, Colors.LimeGreen);
                }
            }
            var summary = items.Count == 0
                ? "未识别到文字"
                : string.Join(" | ", items.Select(i => i.Text).Take(12));
            ShowInfo(InfoBarSeverity.Informational, $"OCR 识别到 {items.Count} 行文字", summary);
        }
        catch (Exception ex)
        {
            ShowInfo(InfoBarSeverity.Error, "OCR 测试失败", ex.Message);
        }
    }

    private async void TestTemplateButton_Click(object sender, RoutedEventArgs e)
    {
        if (_currentImageBase64 == null)
        {
            ShowInfo(InfoBarSeverity.Warning, "请先截图或加载图片", "");
            return;
        }
        var rel = CustomNameBox.Text.Trim();
        if (string.IsNullOrEmpty(rel))
        {
            ShowInfo(InfoBarSeverity.Warning, "请先选择或填写模板路径", "");
            return;
        }
        try
        {
            ClearResultOverlays();
            double threshold = double.IsNaN(ThresholdBox.Value) ? 0.80 : ThresholdBox.Value;
            var res = await App.Backend.TestTemplateAsync(_currentImageBase64, rel, _selectedRoi, threshold);
            if (res == null) return;
            if (res.Found && res.BoxPx.Length == 4)
            {
                DrawOverlayBox(res.BoxPx, $"命中 {res.Score:F3}", Colors.LimeGreen);
                ShowInfo(InfoBarSeverity.Success, "模板匹配成功", $"得分 {res.Score:F3}，中心像素 ({res.CenterPx[0]}, {res.CenterPx[1]})");
            }
            else
            {
                ShowInfo(InfoBarSeverity.Warning, "未命中模板", $"最高得分 {res.Score:F3}（低于阈值 {threshold:F2}）");
            }
        }
        catch (Exception ex)
        {
            ShowInfo(InfoBarSeverity.Error, "模板测试失败", ex.Message);
        }
    }

    private void ClearResultOverlays()
    {
        var toRemove = OverlayCanvas.Children.Where(c => !ReferenceEquals(c, SelectionRect)).ToList();
        foreach (var child in toRemove)
        {
            OverlayCanvas.Children.Remove(child);
        }
    }

    private void DrawOverlayBox(uint[] box, string label, Windows.UI.Color color)
    {
        var brush = new SolidColorBrush(color);
        var rect = new Rectangle
        {
            Stroke = brush,
            StrokeThickness = 2,
            Width = Math.Max(2, (double)box[2] - box[0]),
            Height = Math.Max(2, (double)box[3] - box[1]),
        };
        Canvas.SetLeft(rect, box[0]);
        Canvas.SetTop(rect, box[1]);
        OverlayCanvas.Children.Add(rect);

        var tag = new Border
        {
            Background = brush,
            Padding = new Thickness(4, 1, 4, 1),
            Child = new TextBlock
            {
                Text = label,
                Foreground = new SolidColorBrush(Colors.Black),
                FontSize = 11,
                FontWeight = Microsoft.UI.Text.FontWeights.SemiBold,
            },
        };
        Canvas.SetLeft(tag, box[0]);
        Canvas.SetTop(tag, Math.Max(0, (double)box[1] - 20));
        OverlayCanvas.Children.Add(tag);
    }

    private void ShowInfo(InfoBarSeverity severity, string title, string msg)
    {
        StudioInfoBar.Severity = severity;
        StudioInfoBar.Title = title;
        StudioInfoBar.Message = msg;
        StudioInfoBar.IsOpen = true;
    }
}
