[CmdletBinding()]
param(
    [string]$RepoSlug = 'HBmoxiu/mihoyo-daily-runner',
    [string]$ReleaseVersion = '1.0.0',
    [ValidateRange(1, 6)]
    [int]$StartStage = 1,
    [switch]$NoClear
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$TotalStages = 6
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$BackendManifest = Join-Path $RepoRoot 'backend\Cargo.toml'
$IssPath = Join-Path $RepoRoot 'installer\MihoyoDailyRunner.iss'
$PackScript = Join-Path $PSScriptRoot 'pack-registry.ps1'

function Show-Stage {
    param(
        [int]$Number,
        [string]$Title
    )
    if (-not $NoClear) {
        try {
            Clear-Host
        }
        catch {
            # Ignore in non-interactive hosts
        }
    }
    Write-Host '======================================================================' -ForegroundColor Cyan
    Write-Host "  米哈游日常助手 v$ReleaseVersion 上架向导  [Stage $Number / $TotalStages] $Title" -ForegroundColor Cyan
    Write-Host '======================================================================' -ForegroundColor Cyan
    Write-Host ''
}

function Write-Step {
    param([string]$Message)
    Write-Host "--> $Message" -ForegroundColor White
}

function Write-Ok {
    param([string]$Message)
    Write-Host "  [OK]   $Message" -ForegroundColor Green
}

function Write-Warn {
    param([string]$Message)
    Write-Host "  [WARN] $Message" -ForegroundColor Yellow
}

function Open-BrowserUrl {
    param([string]$Url)
    Write-Host "  正在打开浏览器: $Url" -ForegroundColor DarkCyan
    try {
        Start-Process $Url | Out-Null
    }
    catch {
        Write-Warn "自动打开浏览器失败，请手动复制链接打开: $Url"
    }
}

function Wait-Continue {
    param([string]$Prompt = '完成后按 Enter 继续下一步')
    Write-Host ''
    $null = Read-Host $Prompt
}

function Confirm-Action {
    param([string]$Prompt)
    while ($true) {
        $ans = Read-Host "$Prompt [y/N]"
        if ([string]::IsNullOrWhiteSpace($ans)) {
            return $false
        }
        switch ($ans.Trim().ToLowerInvariant()) {
            'y' { return $true }
            'yes' { return $true }
            'n' { return $false }
            'no' { return $false }
            default { Write-Host '请输入 y 或 n。' -ForegroundColor Yellow }
        }
    }
}

function Get-CargoPackageVersion {
    param([string]$ManifestPath)
    $inPackage = $false
    foreach ($line in Get-Content -LiteralPath $ManifestPath -Encoding UTF8) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[(.+)\]$') {
            $inPackage = ($Matches[1] -eq 'package')
            continue
        }
        if ($inPackage -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    throw "无法从 $ManifestPath 读取 [package].version"
}

function Resolve-GitExecutable {
    $brokenShimMsg = $null
    $exeCmds = @(Get-Command 'git.exe' -All -ErrorAction SilentlyContinue)
    $allCmds = @(Get-Command 'git' -All -ErrorAction SilentlyContinue)
    $orderedCmds = @($exeCmds) + @($allCmds | Where-Object { $_.Source -notlike '*.exe' })

    foreach ($cmd in $orderedCmds) {
        if (-not $cmd -or -not $cmd.Source) {
            continue
        }
        $isShim = ($cmd.Source -like '*.cmd' -or $cmd.Source -like '*.bat')
        try {
            $verOut = & $cmd.Source --version 2>&1
            if ($LASTEXITCODE -eq 0 -and ($verOut -match 'git version')) {
                return [PSCustomObject]@{
                    Found   = $true
                    Path    = $cmd.Source
                    Version = ($verOut | Out-String).Trim()
                    Warning = $brokenShimMsg
                }
            }
            if (-not $brokenShimMsg) {
                $prefix = if ($isShim) { "检测到 PATH 中的 Git 包装脚本不可用 ($($cmd.Source))" } else { "PATH 中的 git ($($cmd.Source)) 执行失败" }
                $brokenShimMsg = "$prefix`: $(($verOut | Out-String).Trim())"
            }
        }
        catch {
            if (-not $brokenShimMsg) {
                $brokenShimMsg = "PATH 中的 git ($($cmd.Source)) 不可用: $($_.Exception.Message)"
            }
        }
    }

    $candidates = @(
        'E:\Development\Toolchains\Git\cmd\git.exe',
        'E:\Development\Tool\Git\cmd\git.exe',
        'C:\Program Files\Git\cmd\git.exe',
        'C:\Program Files\Git\bin\git.exe',
        'C:\Program Files (x86)\Git\cmd\git.exe',
        (Join-Path $env:LOCALAPPDATA 'Programs\Git\cmd\git.exe')
    )
    foreach ($cand in $candidates) {
        if ($cand -and (Test-Path -LiteralPath $cand -PathType Leaf)) {
            try {
                $verOut = & $cand --version 2>&1
                if ($LASTEXITCODE -eq 0 -and ($verOut -match 'git version')) {
                    return [PSCustomObject]@{
                        Found   = $true
                        Path    = $cand
                        Version = ($verOut | Out-String).Trim()
                        Warning = $brokenShimMsg
                    }
                }
            }
            catch {
                # Continue searching candidates
            }
        }
    }

    return [PSCustomObject]@{
        Found   = $false
        Path    = $null
        Version = $null
        Warning = $brokenShimMsg
    }
}

function Invoke-Git {
    param(
        [string]$GitExe,
        [string]$WorkingDir,
        [string[]]$GitArgs,
        [switch]$AllowFailure
    )
    Push-Location -LiteralPath $WorkingDir
    try {
        $output = & $GitExe @GitArgs 2>&1
        $code = $LASTEXITCODE
        if (-not $AllowFailure -and $code -ne 0) {
            $msg = ($output | Out-String).Trim()
            throw "git $($GitArgs -join ' ') 失败 (exit=$code): $msg"
        }
        return [PSCustomObject]@{
            ExitCode = $code
            Output   = ($output | Out-String).Trim()
        }
    }
    finally {
        Pop-Location
    }
}

$script:ResolvedGitExe = $null

function Ensure-GitReady {
    if ($script:ResolvedGitExe) {
        return $script:ResolvedGitExe
    }
    while ($true) {
        $gitInfo = Resolve-GitExecutable
        if ($gitInfo.Found) {
            if ($gitInfo.Warning) {
                Write-Warn $gitInfo.Warning
                Write-Ok "已自动回退到可用的 Git: $($gitInfo.Path) ($($gitInfo.Version))"
            }
            else {
                Write-Ok "Git 就绪: $($gitInfo.Path) ($($gitInfo.Version))"
            }
            $script:ResolvedGitExe = $gitInfo.Path
            return $script:ResolvedGitExe
        }

        Write-Warn '未检测到可用的 Git for Windows (git.exe)。'
        if ($gitInfo.Warning) {
            Write-Warn $gitInfo.Warning
        }
        $winget = Get-Command 'winget.exe' -ErrorAction SilentlyContinue
        if ($winget) {
            if (Confirm-Action '是否尝试通过 winget 安装 Git.Git？') {
                & $winget.Source install --id Git.Git -e --source winget
                continue
            }
        }
        Open-BrowserUrl 'https://git-scm.com/download/win'
        Wait-Continue '请完成 Git for Windows 安装后按 Enter 重新检测（Ctrl+C 可中止）'
    }
}

# ---------------------------------------------------------------------------
# Stage 1: 发版环境与版本号核验
# ---------------------------------------------------------------------------
if ($StartStage -le 1) {
    Show-Stage -Number 1 -Title '发版环境与版本号核验'

    Write-Step '1. 核对应用版本号...'
    $cargoVer = Get-CargoPackageVersion -ManifestPath $BackendManifest
    if ($cargoVer -ne $ReleaseVersion) {
        throw "backend/Cargo.toml 版本 ($cargoVer) 与目标发版版本 ($ReleaseVersion) 不一致！"
    }
    Write-Ok "backend/Cargo.toml 版本 = $cargoVer"

    $issRaw = [System.IO.File]::ReadAllText($IssPath, [System.Text.Encoding]::UTF8)
    if ($issRaw -match '#define\s+MyAppVersion\s+"([^"]+)"') {
        $issVer = $Matches[1]
        if ($issVer -eq $ReleaseVersion) {
            Write-Ok "installer/MihoyoDailyRunner.iss 默认版本 = $issVer"
        }
        else {
            Write-Warn "installer/MihoyoDailyRunner.iss 默认版本为 $issVer（build-installer.ps1 会用 $ReleaseVersion 覆盖，建议保持一致）"
        }
    }

    Write-Step '2. 检查本机 Git / 工具链可用性...'
    $gitInfo = Resolve-GitExecutable
    if ($gitInfo.Found) {
        if ($gitInfo.Warning) {
            Write-Warn $gitInfo.Warning
        }
        Write-Ok "Git: $($gitInfo.Path) ($($gitInfo.Version))"
        $script:ResolvedGitExe = $gitInfo.Path
    }
    else {
        Write-Warn '当前未检测到可用 git.exe。在 Stage 3 推送 GitHub 前必须安装 Git for Windows。'
        if ($gitInfo.Warning) {
            Write-Warn $gitInfo.Warning
        }
        if (Confirm-Action '是否现在就引导安装 Git for Windows？') {
            $null = Ensure-GitReady
        }
    }

    foreach ($tool in @(
        @{ Name = 'gh.exe'; Label = 'GitHub CLI (可选，用于自动建库)' },
        @{ Name = 'cargo.exe'; Label = 'Rust Cargo (Stage 2 跑测试必需)' },
        @{ Name = 'dotnet.exe'; Label = '.NET 8 SDK (本地编译前端用)' },
        @{ Name = 'tar.exe'; Label = 'Windows bsdtar (组件包校验必需)' }
    )) {
        $cmd = Get-Command $tool.Name -ErrorAction SilentlyContinue
        if ($cmd) {
            Write-Ok "$($tool.Label): $($cmd.Source)"
        }
        else {
            Write-Warn "未检测到 $($tool.Name) ($($tool.Label))"
        }
    }

    Wait-Continue 'Stage 1 检查完成，按 Enter 进入 Stage 2（实机三游基准视觉模板采集）'
}

# ---------------------------------------------------------------------------
# Stage 2: 实机三游基准视觉模板采集与组件打包
# ---------------------------------------------------------------------------
if ($StartStage -le 2) {
    Show-Stage -Number 2 -Title '实机三游基准视觉模板采集与组件打包'

    Write-Step '请在官服实机上依次采集以下 3 个纯图标基准模板（其余文字按钮已由原生 OCR 覆盖）：'
    Write-Host ''
    Write-Host '  1) 原神 (YuanShen.exe) -> templates/genshin/claim_encounter.png' -ForegroundColor Yellow
    Write-Host '     画面: 按 F1 打开「冒险之证」-> 切到「委托」页 -> 右下角长效历练点「领取」按钮'
    Write-Host '     建议 ROI: [0.62, 0.58, 0.98, 0.98]'
    Write-Host ''
    Write-Host '  2) 崩坏：星穹铁道 (StarRail.exe) -> templates/starrail/daily_reward_chest.png' -ForegroundColor Yellow
    Write-Host '     画面: 按 F4 打开「星际和平指南」->「每日实训」页 -> 上方 500 活跃度奖励宝箱图标'
    Write-Host '     建议 ROI: [0.12, 0.12, 0.95, 0.50]'
    Write-Host ''
    Write-Host '  3) 绝区零 (ZenlessZoneZero.exe) -> templates/zzz/cookie_box.png' -ForegroundColor Yellow
    Write-Host '     画面: 按 F2 打开「快捷手册」-> 传送吼吼饼铺按 F -> 6选1 货架中任意 1 个零食盲盒图标'
    Write-Host '     建议 ROI: [0.50, 0.30, 0.94, 0.80]'
    Write-Host ''
    Write-Step '操作建议：'
    Write-Host '  a) 双击仓库根目录 run.bat 启动开发态后端与 WinUI 3 桌面端；'
    Write-Host '  b) 在「模板采集工坊」分别捕获三游画面、框选并保存上述 3 个模板（会自动生成同名 .json 分辨率元数据）；'
    Write-Host '  c) 先在「演练模式 (Dry-Run)」验证识别与坐标，再关闭演练模式在真机完整跑通三游流程。'

    while ($true) {
        Wait-Continue '完成三游实机采集与跑通后，按 Enter 自动同步模板并打包官方组件 .zip'

        Write-Step '正在同步 templates/ 并严格校验打包 registry/packages/*.zip...'
        try {
            & pwsh -NoProfile -ExecutionPolicy Bypass -File $PackScript `
                -RepoRoot $RepoRoot `
                -SyncFromTemplatesDir `
                -RequireRecommendedTemplates `
                -UpdateIndexDate
            if ($LASTEXITCODE -eq 0) {
                Write-Ok '三款官方组件包已完成同步、安全白名单校验与打包！'
                break
            }
        }
        catch {
            Write-Warn "打包未通过: $($_.Exception.Message)"
        }

        Write-Warn '仍有模板未就绪或打包校验失败，请补齐模板后重试。'
        if (-not (Confirm-Action '是否继续等待并重新检测？(选 N 将中止向导，之后可用 -StartStage 2 续接)')) {
            throw '用户在 Stage 2 中止了向导。'
        }
    }

    Write-Step '正在运行 Rust 后端全量集成测试（含组件包与源码字节同步校验）...'
    & cargo test --manifest-path $BackendManifest
    if ($LASTEXITCODE -ne 0) {
        throw "cargo test 失败 (exit=$LASTEXITCODE)，请先修复测试问题后再继续发版。"
    }
    Write-Ok 'cargo test 全量通过！'

    Wait-Continue 'Stage 2 完成，按 Enter 进入 Stage 3（初始化 Git 仓库并推送 main 分支）'
}

# ---------------------------------------------------------------------------
# Stage 3: 初始化本地 Git 仓库并推送 main 分支
# ---------------------------------------------------------------------------
if ($StartStage -le 3) {
    Show-Stage -Number 3 -Title '初始化本地 Git 仓库并推送 main 分支'

    $gitExe = Ensure-GitReady
    $dotGit = Join-Path $RepoRoot '.git'
    $remoteUrl = "https://github.com/$RepoSlug.git"

    if (-not (Test-Path -LiteralPath $dotGit)) {
        Write-Step '当前目录尚未初始化 Git 仓库。'
        if (-not (Confirm-Action "确认在 $RepoRoot 初始化 Git 仓库 (默认分支 main)？")) {
            throw '用户取消了 Git 初始化。'
        }
        $null = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('init', '-b', 'main')
        Write-Ok '已初始化本地 Git 仓库 (main)'
    }
    else {
        Write-Ok '检测到已存在 .git 目录'
    }

    $nameRes = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('config', '--get', 'user.name') -AllowFailure
    if ($nameRes.ExitCode -ne 0 -or [string]::IsNullOrWhiteSpace($nameRes.Output)) {
        $gitName = Read-Host '请输入 Git 提交用户名 (user.name，例如 HBmoxiu)'
        if (-not [string]::IsNullOrWhiteSpace($gitName)) {
            $null = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('config', 'user.name', $gitName.Trim())
        }
    }

    $emailRes = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('config', '--get', 'user.email') -AllowFailure
    if ($emailRes.ExitCode -ne 0 -or [string]::IsNullOrWhiteSpace($emailRes.Output)) {
        $gitEmail = Read-Host '请输入 Git 提交邮箱 (user.email)'
        if (-not [string]::IsNullOrWhiteSpace($gitEmail)) {
            $null = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('config', 'user.email', $gitEmail.Trim())
        }
    }

    $originRes = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('remote', 'get-url', 'origin') -AllowFailure
    if ($originRes.ExitCode -ne 0 -or [string]::IsNullOrWhiteSpace($originRes.Output)) {
        Write-Step "准备配置远程仓库 origin -> $remoteUrl"
        $ghCmd = Get-Command 'gh.exe' -ErrorAction SilentlyContinue
        $createdByGh = $false
        if ($ghCmd) {
            & $ghCmd.Source auth status 2>&1 | Out-Null
            if ($LASTEXITCODE -eq 0 -and (Confirm-Action "检测到已登录 GitHub CLI，是否自动创建公开仓库 $RepoSlug 并绑定 origin？")) {
                & $ghCmd.Source repo create $RepoSlug --public --source $RepoRoot --remote origin
                if ($LASTEXITCODE -ne 0) {
                    throw "gh repo create $RepoSlug 失败"
                }
                $createdByGh = $true
                Write-Ok "已创建远程仓库并绑定 origin -> $remoteUrl"
            }
        }

        if (-not $createdByGh) {
            Write-Step '请在 GitHub 网页创建一个空公开仓库（切勿勾选 README / .gitignore / License）：'
            Write-Host "  Repository name : $($RepoSlug.Split('/')[-1])" -ForegroundColor Yellow
            Write-Host '  Visibility      : Public' -ForegroundColor Yellow
            Open-BrowserUrl 'https://github.com/new'
            Wait-Continue '在 GitHub 网页创建好空仓库后，按 Enter 绑定 origin 远程地址'
            $null = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('remote', 'add', 'origin', $remoteUrl)
            Write-Ok "已绑定 origin -> $remoteUrl"
        }
    }
    else {
        Write-Ok "当前 origin 远程地址: $($originRes.Output)"
    }

    Write-Step '当前待提交文件列表预览（请确认未包含个人配置 config/user_config.yaml、本地 modules/、dist/ 等）：'
    $statusRes = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('status', '--short')
    if ($statusRes.Output) {
        Write-Host $statusRes.Output
        if (Confirm-Action '确认执行 git add -A 并提交到 main 分支？') {
            $null = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('add', '-A')
            $commitMsg = Read-Host '请输入提交说明 (直接回车默认: chore: prepare v1.0.0 release)'
            if ([string]::IsNullOrWhiteSpace($commitMsg)) {
                $commitMsg = "chore: prepare v$ReleaseVersion release"
            }
            $null = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('commit', '-m', $commitMsg.Trim())
            Write-Ok '已提交到本地 main 分支'
        }
    }
    else {
        Write-Ok '工作区干净，无需新增提交'
    }

    if (Confirm-Action "确认推送本地 main 分支到 origin/main ($remoteUrl)？") {
        $null = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('push', '-u', 'origin', 'main')
        Write-Ok '已推送 origin/main！'
    }

    Wait-Continue 'Stage 3 完成，按 Enter 进入 Stage 4（发布独立 registry 分支）'
}

# ---------------------------------------------------------------------------
# Stage 4: 发布独立 registry 分支（ADR-0005）
# ---------------------------------------------------------------------------
if ($StartStage -le 4) {
    Show-Stage -Number 4 -Title '发布独立 registry 分支 (ADR-0005)'

    $gitExe = Ensure-GitReady
    $originUrl = (Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('remote', 'get-url', 'origin')).Output

    $srcIndex = Join-Path $RepoRoot 'registry\index.json'
    $srcPkgsDir = Join-Path $RepoRoot 'registry\packages'
    $pkgFiles = @(Get-ChildItem -LiteralPath $srcPkgsDir -Filter '*.zip' -File)
    if (-not (Test-Path -LiteralPath $srcIndex -PathType Leaf) -or $pkgFiles.Count -eq 0) {
        throw 'registry/index.json 或 registry/packages/*.zip 缺失，请先完成 Stage 2 打包！'
    }

    $tempRegistryRepo = Join-Path ([System.IO.Path]::GetTempPath()) ("mdr-registry-branch-" + [System.Guid]::NewGuid().ToString('N').Substring(0, 8))
    try {
        $tempPkgDir = Join-Path $tempRegistryRepo 'packages'
        New-Item -ItemType Directory -Path $tempPkgDir -Force | Out-Null
        Copy-Item -LiteralPath $srcIndex -Destination (Join-Path $tempRegistryRepo 'index.json') -Force
        foreach ($pf in $pkgFiles) {
            Copy-Item -LiteralPath $pf.FullName -Destination (Join-Path $tempPkgDir $pf.Name) -Force
        }

        $null = Invoke-Git -GitExe $gitExe -WorkingDir $tempRegistryRepo -GitArgs @('init', '-b', 'registry')
        $userName = (Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('config', '--get', 'user.name') -AllowFailure).Output
        $userEmail = (Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('config', '--get', 'user.email') -AllowFailure).Output
        if ($userName) { $null = Invoke-Git -GitExe $gitExe -WorkingDir $tempRegistryRepo -GitArgs @('config', 'user.name', $userName) }
        if ($userEmail) { $null = Invoke-Git -GitExe $gitExe -WorkingDir $tempRegistryRepo -GitArgs @('config', 'user.email', $userEmail) }

        $null = Invoke-Git -GitExe $gitExe -WorkingDir $tempRegistryRepo -GitArgs @('remote', 'add', 'origin', $originUrl)
        $null = Invoke-Git -GitExe $gitExe -WorkingDir $tempRegistryRepo -GitArgs @('add', '-A')
        $null = Invoke-Git -GitExe $gitExe -WorkingDir $tempRegistryRepo -GitArgs @('commit', '-m', "chore(registry): publish official modules for v$ReleaseVersion")

        Write-Step '独立 orphan 分支 registry 文件结构预览（index.json 与 packages/*.zip 位于分支根目录）：'
        $lsRes = Invoke-Git -GitExe $gitExe -WorkingDir $tempRegistryRepo -GitArgs @('ls-files')
        Write-Host $lsRes.Output

        if (Confirm-Action "确认将上述内容推送到 $originUrl 的 registry 分支？") {
            $pushRes = Invoke-Git -GitExe $gitExe -WorkingDir $tempRegistryRepo -GitArgs @('push', '-u', 'origin', 'registry') -AllowFailure
            if ($pushRes.ExitCode -ne 0) {
                Write-Warn "常规推送失败（可能远程已存在旧 registry 分支）: $($pushRes.Output)"
                if (Confirm-Action '是否使用 --force 覆盖远程 registry 分支？') {
                    $null = Invoke-Git -GitExe $gitExe -WorkingDir $tempRegistryRepo -GitArgs @('push', '-u', '--force', 'origin', 'registry')
                }
                else {
                    throw 'registry 分支推送已取消。'
                }
            }
            Write-Ok '已推送 origin/registry 分支！'
        }
    }
    finally {
        if (Test-Path -LiteralPath $tempRegistryRepo) {
            Remove-Item -LiteralPath $tempRegistryRepo -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    $rawBase = "https://raw.githubusercontent.com/$RepoSlug/registry"
    Write-Step "正在探测官方组件源在线地址 ($rawBase/index.json)..."
    while ($true) {
        $probeUrls = @("$rawBase/index.json") + @($pkgFiles | ForEach-Object { "$rawBase/packages/$($_.Name)" })
        $allOk = $true
        foreach ($u in $probeUrls) {
            $code = (& curl.exe -sSL -I -o NUL -w '%{http_code}' --max-time 15 $u) 2>$null
            if ($code -eq '200') {
                Write-Ok "HTTP $code -> $u"
            }
            else {
                Write-Warn "HTTP $code -> $u"
                $allOk = $false
            }
        }
        if ($allOk) {
            break
        }
        Write-Warn 'GitHub Raw CDN 新分支生效通常需要 10~60 秒。'
        if (-not (Confirm-Action '是否等待几秒后重试在线探测？(选 N 跳过继续)')) {
            break
        }
    }

    Wait-Continue 'Stage 4 完成，按 Enter 进入 Stage 5（推送 v1.0.0 标签触发自动发布）'
}

# ---------------------------------------------------------------------------
# Stage 5: 推送 v1.0.0 标签触发 GitHub Actions 自动发布
# ---------------------------------------------------------------------------
if ($StartStage -le 5) {
    Show-Stage -Number 5 -Title "推送 v$ReleaseVersion 标签触发自动发布"

    $gitExe = Ensure-GitReady
    $tagName = "v$ReleaseVersion"

    $cargoVer = Get-CargoPackageVersion -ManifestPath $BackendManifest
    if ($cargoVer -ne $ReleaseVersion) {
        throw "backend/Cargo.toml ($cargoVer) 与标签版本 ($ReleaseVersion) 不一致，CI 会拒绝打包！"
    }

    $dirty = (Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('status', '--porcelain')).Output
    if (-not [string]::IsNullOrWhiteSpace($dirty)) {
        Write-Warn "检测到工作区尚有未提交更改：`n$dirty"
        if (-not (Confirm-Action '建议先提交后再打标签。仍要继续打标签吗？')) {
            throw '用户在 Stage 5 中止，请先提交工作区更改。'
        }
    }

    $existingTag = (Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('tag', '-l', $tagName)).Output
    if (-not [string]::IsNullOrWhiteSpace($existingTag)) {
        Write-Warn "本地已存在标签 $tagName"
    }
    else {
        if (Confirm-Action "确认创建附注标签 $tagName 并推送到 origin 触发 GitHub Actions 发布？") {
            $null = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('tag', '-a', $tagName, '-m', "Release $tagName")
            $null = Invoke-Git -GitExe $gitExe -WorkingDir $RepoRoot -GitArgs @('push', 'origin', $tagName)
            Write-Ok "已推送标签 $tagName，GitHub Actions 已开始构建！"
        }
    }

    $actionsUrl = "https://github.com/$RepoSlug/actions"
    $releaseUrl = "https://github.com/$RepoSlug/releases/tag/$tagName"
    Open-BrowserUrl $actionsUrl
    Write-Step "请在 GitHub Actions 页面确认 'Release Windows Installer' 构建成功，并核对 Release 页面产物："
    Write-Host "  - MihoyoDailyRunner-Setup-$tagName.exe"
    Write-Host "  - MihoyoDailyRunner-Setup-$tagName.exe.sha256"
    Write-Host "  Release 链接: $releaseUrl"
    Wait-Continue '确认 GitHub Actions 已成功生成并发布 Release 产物后，按 Enter 进入最后一步冒烟验收'
}

# ---------------------------------------------------------------------------
# Stage 6: GitHub Releases 端到端人工冒烟验收清单
# ---------------------------------------------------------------------------
Show-Stage -Number 6 -Title 'GitHub Releases 端到端人工冒烟验收清单'

$releaseUrl = "https://github.com/$RepoSlug/releases/tag/v$ReleaseVersion"
Open-BrowserUrl $releaseUrl

$smokeItems = @(
    '1. 从 GitHub Releases 下载 MihoyoDailyRunner-Setup-v1.0.0.exe 与 .sha256，Get-FileHash 核对 SHA256 一致，通过 SmartScreen「更多信息 -> 仍要运行」启动安装向导。',
    '2. 自选非 C 盘目录全新安装，启动后确认首次免责声明弹窗正常弹出、拒绝会安全退出、同意后不再重复提示。',
    '3. 打开「组件商店」从官方 registry 分支按需下载原神 / 星铁 / 绝区零组件，确认三款纯图标基准模板已就位且开箱即用。',
    '4. 验证开跑前防呆体检（UAC 权限不匹配提示与管理员重启、黑屏帧检测、窗口比例提示）、演练模式 (Dry-Run) 与三游真实日常流程跑通。',
    '5. 验证覆盖升级（使用安装包覆盖或应用内更新），确认原有配置、已下载组件、视觉模板与运行记录完整保留；卸载弹窗默认保留用户数据。'
)

$allPassed = $true
foreach ($item in $smokeItems) {
    Write-Host ''
    Write-Step $item
    if (Confirm-Action '该项验收是否通过？') {
        Write-Ok '已确认通过'
    }
    else {
        Write-Warn '该项尚未通过'
        $allPassed = $false
    }
}

Write-Host ''
Write-Host '======================================================================' -ForegroundColor Cyan
if ($allPassed) {
    Write-Ok "恭喜！v$ReleaseVersion 全部发版与实机冒烟验收项已完成！"
    Write-Host '  请将 .scratch\v1-release-readiness\issues\09-real-machine-templates-and-v1-launch.md 中的 4 个复选框勾选为 [x]，并将 Status 更新为 done/closed。' -ForegroundColor Green
}
else {
    Write-Warn '仍有部分冒烟验收项未通过，请排查修复后重新验收，并记录结果到 Ticket 09。'
}
Write-Host '======================================================================' -ForegroundColor Cyan
