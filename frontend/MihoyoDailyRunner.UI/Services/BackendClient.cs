using System.Diagnostics;
using System.Net.Http.Json;
using System.Net.WebSockets;
using System.Text;
using System.Text.Json;
using MihoyoDailyRunner.UI.Models;

namespace MihoyoDailyRunner.UI.Services;

public sealed class BackendClient : IDisposable
{
    private readonly HttpClient _http;
    private readonly HttpClient _updateHttp;
    private readonly int _port;
    private Process? _backendProcess;
    private CancellationTokenSource? _wsCts;

    public string BaseUrl => $"http://127.0.0.1:{_port}";
    public string ProjectRoot { get; private set; }

    public event Action<RunEvent>? EventReceived;

    public BackendClient(int port = 17409)
    {
        _port = port;
        _http = new HttpClient
        {
            BaseAddress = new Uri(BaseUrl),
            Timeout = TimeSpan.FromSeconds(60),
        };
        _updateHttp = new HttpClient
        {
            BaseAddress = new Uri(BaseUrl),
            Timeout = TimeSpan.FromMinutes(15),
        };
        ProjectRoot = DetectProjectRoot();
    }

    private static string DetectProjectRoot()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir != null)
        {
            if (File.Exists(Path.Combine(dir.FullName, "backend", "Cargo.toml")))
            {
                return Path.TrimEndingDirectorySeparator(dir.FullName);
            }
            dir = dir.Parent;
        }
        return Path.TrimEndingDirectorySeparator(AppContext.BaseDirectory);
    }

    public async Task<bool> IsHealthyAsync(TimeSpan? timeout = null)
    {
        try
        {
            using var cts = new CancellationTokenSource(timeout ?? TimeSpan.FromMilliseconds(500));
            using var resp = await _http.GetAsync("/api/health", cts.Token);
            return resp.IsSuccessStatusCode;
        }
        catch
        {
            return false;
        }
    }

    public async Task EnsureStartedAsync()
    {
        if (await IsHealthyAsync())
        {
            StartWebSocketLoop();
            return;
        }

        var exeCandidates = new[]
        {
            Path.Combine(AppContext.BaseDirectory, "mihoyo-runner-backend.exe"),
            Path.Combine(ProjectRoot, "backend", "target", "release", "mihoyo-runner-backend.exe"),
            Path.Combine(ProjectRoot, "backend", "target", "debug", "mihoyo-runner-backend.exe"),
        };

        var exe = exeCandidates.FirstOrDefault(File.Exists);
        if (exe != null)
        {
            var psi = new ProcessStartInfo
            {
                FileName = exe,
                Arguments = $"--serve --port {_port} --root \"{ProjectRoot}\"",
                WorkingDirectory = ProjectRoot,
                UseShellExecute = false,
                CreateNoWindow = true,
            };
            _backendProcess = Process.Start(psi);

            for (int i = 0; i < 30; i++)
            {
                if (await IsHealthyAsync())
                {
                    break;
                }
                await Task.Delay(200);
            }
        }

        StartWebSocketLoop();
    }

    private void StartWebSocketLoop()
    {
        if (_wsCts != null && !_wsCts.IsCancellationRequested) return;
        _wsCts?.Dispose();
        _wsCts = new CancellationTokenSource();
        var ct = _wsCts.Token;

        _ = Task.Run(async () =>
        {
            while (!ct.IsCancellationRequested)
            {
                try
                {
                    using var ws = new ClientWebSocket();
                    await ws.ConnectAsync(new Uri($"ws://127.0.0.1:{_port}/ws/events"), ct);
                    var buffer = new byte[16384];
                    while (ws.State == WebSocketState.Open && !ct.IsCancellationRequested)
                    {
                        using var ms = new MemoryStream();
                        WebSocketReceiveResult result;
                        do
                        {
                            result = await ws.ReceiveAsync(buffer, ct);
                            if (result.MessageType == WebSocketMessageType.Close)
                            {
                                break;
                            }
                            ms.Write(buffer, 0, result.Count);
                        } while (!result.EndOfMessage);

                        if (result.MessageType == WebSocketMessageType.Close) break;
                        var json = Encoding.UTF8.GetString(ms.ToArray());
                        var ev = JsonSerializer.Deserialize<RunEvent>(json);
                        if (ev != null)
                        {
                            EventReceived?.Invoke(ev);
                        }
                    }
                }
                catch
                {
                    await Task.Delay(1200, ct);
                }
            }
        }, ct);
    }

    public async Task<EnvInfoResponse?> GetEnvAsync() =>
        await _http.GetFromJsonAsync<EnvInfoResponse>("/api/env");

    public async Task RelaunchAsAdminAsync()
    {
        var currentExe = Environment.ProcessPath;
        using var resp = await _http.PostAsJsonAsync("/api/env/relaunch-admin", new
        {
            exe_path = currentExe,
            args = Array.Empty<string>(),
        });
        resp.EnsureSuccessStatusCode();
    }

    public async Task<AppConfig?> GetConfigAsync() =>
        await _http.GetFromJsonAsync<AppConfig>("/api/config");

    public async Task<AppConfig?> SaveConfigAsync(AppConfig cfg)
    {
        using var resp = await _http.PutAsJsonAsync("/api/config", cfg);
        resp.EnsureSuccessStatusCode();
        return await resp.Content.ReadFromJsonAsync<AppConfig>();
    }

    public async Task<DiscoverResponse?> DiscoverGamesAsync()
    {
        using var resp = await _http.PostAsync("/api/games/discover", null);
        resp.EnsureSuccessStatusCode();
        return await resp.Content.ReadFromJsonAsync<DiscoverResponse>();
    }

    public async Task<List<WorkflowDefinition>> GetWorkflowsAsync()
    {
        var res = await _http.GetFromJsonAsync<WorkflowsResponse>("/api/workflows");
        return res?.Workflows ?? new List<WorkflowDefinition>();
    }

    public async Task<List<TemplateStatusItem>> GetTemplatesStatusAsync()
    {
        var res = await _http.GetFromJsonAsync<TemplatesStatusResponse>("/api/templates/status");
        return res?.Templates ?? new List<TemplateStatusItem>();
    }

    public async Task<List<InstalledModuleInfo>> GetInstalledModulesAsync()
    {
        var res = await _http.GetFromJsonAsync<InstalledModulesResponse>("/api/modules/installed");
        return res?.Modules ?? new List<InstalledModuleInfo>();
    }

    public async Task<CatalogResponse?> GetModuleCatalogAsync(string? registryUrl = null)
    {
        var path = string.IsNullOrWhiteSpace(registryUrl)
            ? "/api/modules/catalog"
            : $"/api/modules/catalog?registry_url={Uri.EscapeDataString(registryUrl)}";
        using var resp = await _http.GetAsync(path);
        if (!resp.IsSuccessStatusCode)
        {
            var err = await resp.Content.ReadAsStringAsync();
            throw new InvalidOperationException(err);
        }
        return await resp.Content.ReadFromJsonAsync<CatalogResponse>();
    }

    public async Task<ModuleActionResponse?> InstallModuleAsync(string moduleId, string? registryUrl = null)
    {
        using var resp = await _http.PostAsJsonAsync("/api/modules/install", new
        {
            module_id = moduleId,
            registry_url = registryUrl,
        });
        if (!resp.IsSuccessStatusCode)
        {
            var err = await resp.Content.ReadAsStringAsync();
            throw new InvalidOperationException(err);
        }
        return await resp.Content.ReadFromJsonAsync<ModuleActionResponse>();
    }

    public async Task<ModuleActionResponse?> ImportModuleAsync(string source)
    {
        using var resp = await _http.PostAsJsonAsync("/api/modules/import", new
        {
            source,
        });
        if (!resp.IsSuccessStatusCode)
        {
            var err = await resp.Content.ReadAsStringAsync();
            throw new InvalidOperationException(err);
        }
        return await resp.Content.ReadFromJsonAsync<ModuleActionResponse>();
    }

    public async Task<ModuleActionResponse?> UninstallModuleAsync(string moduleId, bool removeTemplates = false)
    {
        using var resp = await _http.PostAsJsonAsync("/api/modules/uninstall", new
        {
            module_id = moduleId,
            remove_templates = removeTemplates,
        });
        if (!resp.IsSuccessStatusCode)
        {
            var err = await resp.Content.ReadAsStringAsync();
            throw new InvalidOperationException(err);
        }
        return await resp.Content.ReadFromJsonAsync<ModuleActionResponse>();
    }

    public async Task<RunStatusSnapshot?> GetRunStatusAsync() =>
        await _http.GetFromJsonAsync<RunStatusSnapshot>("/api/run/status");

    public async Task<PreflightReport?> RunPreflightAsync(List<string>? gameIds)
    {
        using var resp = await _http.PostAsJsonAsync("/api/run/preflight", new
        {
            game_ids = gameIds,
        });
        if (!resp.IsSuccessStatusCode)
        {
            var err = await resp.Content.ReadAsStringAsync();
            throw new InvalidOperationException(err);
        }
        return await resp.Content.ReadFromJsonAsync<PreflightReport>();
    }

    public async Task StartRunAsync(List<string>? gameIds, bool? dryRun)
    {
        using var resp = await _http.PostAsJsonAsync("/api/run/start", new
        {
            game_ids = gameIds,
            dry_run = dryRun,
        });
        if (!resp.IsSuccessStatusCode)
        {
            var err = await resp.Content.ReadAsStringAsync();
            throw new InvalidOperationException(err);
        }
    }

    public async Task StopRunAsync()
    {
        using var resp = await _http.PostAsync("/api/run/stop", null);
        resp.EnsureSuccessStatusCode();
    }

    public async Task ResumeRunAsync()
    {
        using var resp = await _http.PostAsync("/api/run/resume", null);
        resp.EnsureSuccessStatusCode();
    }

    public async Task<List<HistoryRecord>> GetHistoryAsync()
    {
        var res = await _http.GetFromJsonAsync<HistoryResponse>("/api/history");
        return res?.Records ?? new List<HistoryRecord>();
    }

    public async Task<StudioCaptureResponse?> StudioCaptureAsync(string? gameId)
    {
        using var resp = await _http.PostAsJsonAsync("/api/studio/capture", new { game_id = gameId });
        if (!resp.IsSuccessStatusCode)
        {
            throw new InvalidOperationException(await ReadErrorMessageAsync(resp));
        }
        return await resp.Content.ReadFromJsonAsync<StudioCaptureResponse>();
    }

    public async Task SaveTemplateAsync(string imageBase64, string relativePath, double[] roi, double threshold)
    {
        using var resp = await _http.PostAsJsonAsync("/api/studio/save-template", new
        {
            image_base64 = imageBase64,
            relative_path = relativePath,
            roi,
            threshold,
        });
        if (!resp.IsSuccessStatusCode)
        {
            throw new InvalidOperationException(await ReadErrorMessageAsync(resp));
        }
    }

    public async Task<List<OcrItem>> TestOcrAsync(string imageBase64, double[]? roi)
    {
        using var resp = await _http.PostAsJsonAsync("/api/studio/test-ocr", new
        {
            image_base64 = imageBase64,
            roi,
        });
        if (!resp.IsSuccessStatusCode)
        {
            throw new InvalidOperationException(await ReadErrorMessageAsync(resp));
        }
        return await resp.Content.ReadFromJsonAsync<List<OcrItem>>() ?? new List<OcrItem>();
    }

    public async Task<MatchResult?> TestTemplateAsync(string imageBase64, string relativePath, double[]? roi, double? threshold)
    {
        using var resp = await _http.PostAsJsonAsync("/api/studio/test-template", new
        {
            image_base64 = imageBase64,
            relative_path = relativePath,
            roi,
            threshold,
        });
        if (!resp.IsSuccessStatusCode)
        {
            throw new InvalidOperationException(await ReadErrorMessageAsync(resp));
        }
        return await resp.Content.ReadFromJsonAsync<MatchResult>();
    }

    private static async Task<string> ReadErrorMessageAsync(HttpResponseMessage resp)
    {
        var raw = await resp.Content.ReadAsStringAsync();
        if (string.IsNullOrWhiteSpace(raw))
        {
            return $"HTTP {(int)resp.StatusCode} ({resp.ReasonPhrase})";
        }
        try
        {
            var parsed = JsonSerializer.Deserialize<ApiErrorResponse>(raw);
            if (parsed != null && !string.IsNullOrWhiteSpace(parsed.Error))
            {
                return parsed.Error;
            }
        }
        catch
        {
            // fallback to raw response body
        }
        return raw;
    }

    public async Task<UpdateCheckResult?> CheckForUpdateAsync(string? releaseUrl = null, CancellationToken ct = default)
    {
        var path = string.IsNullOrWhiteSpace(releaseUrl)
            ? "/api/update/check"
            : $"/api/update/check?release_url={Uri.EscapeDataString(releaseUrl)}";
        using var resp = await _http.GetAsync(path, ct);
        if (!resp.IsSuccessStatusCode)
        {
            throw new InvalidOperationException(await ReadErrorMessageAsync(resp));
        }
        return await resp.Content.ReadFromJsonAsync<UpdateCheckResult>(cancellationToken: ct);
    }

    public async Task<UpdateProgressSnapshot?> GetUpdateStatusAsync(CancellationToken ct = default) =>
        await _http.GetFromJsonAsync<UpdateProgressSnapshot>("/api/update/status", ct);

    public async Task<UpdateDownloadResult?> DownloadUpdateAsync(UpdateCheckResult? check = null, CancellationToken ct = default)
    {
        object payload = check == null
            ? new { }
            : new
            {
                version = check.LatestVersion,
                installer_name = check.InstallerName,
                installer_url = check.InstallerUrl,
                installer_size = check.InstallerSize,
                sha256_url = check.Sha256Url,
            };
        using var resp = await _updateHttp.PostAsJsonAsync("/api/update/download", payload, ct);
        if (!resp.IsSuccessStatusCode)
        {
            throw new InvalidOperationException(await ReadErrorMessageAsync(resp));
        }
        return await resp.Content.ReadFromJsonAsync<UpdateDownloadResult>(cancellationToken: ct);
    }

    public async Task<UpdateApplyResult?> ApplyUpdateAsync(CancellationToken ct = default)
    {
        using var resp = await _http.PostAsync("/api/update/apply", null, ct);
        if (!resp.IsSuccessStatusCode)
        {
            throw new InvalidOperationException(await ReadErrorMessageAsync(resp));
        }
        return await resp.Content.ReadFromJsonAsync<UpdateApplyResult>(cancellationToken: ct);
    }

    private void KillBackendProcess()
    {
        if (_backendProcess is { HasExited: false })
        {
            _backendProcess.Kill(true);
            _backendProcess.WaitForExit(1500);
        }
        _backendProcess = null;
    }

    public async Task StopBackendProcessGracefullyAsync(int waitMs = 2000)
    {
        try
        {
            _wsCts?.Cancel();
            if (_backendProcess is { HasExited: false })
            {
                using var cts = new CancellationTokenSource(waitMs);
                try
                {
                    await _backendProcess.WaitForExitAsync(cts.Token);
                }
                catch
                {
                    // timed out or cancelled waiting for graceful exit; force kill below
                }
            }
            KillBackendProcess();
        }
        catch
        {
            // ignore shutdown cleanup errors
        }
    }

    public void StopBackendProcess()
    {
        try
        {
            _wsCts?.Cancel();
            KillBackendProcess();
        }
        catch
        {
            // ignore shutdown cleanup errors
        }
    }

    public void Dispose()
    {
        StopBackendProcess();
        _wsCts?.Dispose();
        _http.Dispose();
        _updateHttp.Dispose();
    }
}
