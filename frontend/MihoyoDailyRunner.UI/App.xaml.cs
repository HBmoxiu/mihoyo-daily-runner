using Microsoft.UI.Xaml;
using MihoyoDailyRunner.UI.Services;

namespace MihoyoDailyRunner.UI;

public partial class App : Application
{
    public static MainWindow? MainWindowInstance { get; private set; }
    public static BackendClient Backend { get; } = new BackendClient();

    public App()
    {
        this.InitializeComponent();
    }

    protected override async void OnLaunched(LaunchActivatedEventArgs args)
    {
        MainWindowInstance = new MainWindow();
        MainWindowInstance.Closed += (_, _) => Backend.Dispose();
        MainWindowInstance.Activate();

        await Backend.EnsureStartedAsync();
        await MainWindowInstance.OnBackendReadyAsync();
    }
}
