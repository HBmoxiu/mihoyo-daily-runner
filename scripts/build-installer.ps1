[CmdletBinding()]
param(
    [string]$Version,
    [switch]$SkipTests,
    [switch]$SkipBuild,
    [string]$IsccPath,
    [string]$OutputDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$BackendManifest = Join-Path $RepoRoot 'backend\Cargo.toml'
$FrontendCsproj = Join-Path $RepoRoot 'frontend\MihoyoDailyRunner.UI\MihoyoDailyRunner.UI.csproj'
$IssPath = Join-Path $RepoRoot 'installer\MihoyoDailyRunner.iss'

if (-not $OutputDir) {
    $OutputDir = Join-Path $RepoRoot 'dist'
}
$OutputDir = [System.IO.Path]::GetFullPath($OutputDir)
$StageDir = Join-Path $OutputDir 'stage'
$StageAppDir = Join-Path $StageDir 'app'
$StageConfigDir = Join-Path $StageDir 'config'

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
    throw "Failed to read [package].version from $ManifestPath"
}

function Convert-ToNumericVersion {
    param([string]$Semver)
    $cleaned = $Semver.Trim().TrimStart('v', 'V')
    if ($cleaned -notmatch '^(\d+)\.(\d+)(?:\.(\d+))?(?:[-+].*)?$') {
        throw "Invalid semver string: '$Semver'"
    }
    $major = [int]$Matches[1]
    $minor = [int]$Matches[2]
    $patch = if ($Matches[3]) { [int]$Matches[3] } else { 0 }
    return "$major.$minor.$patch.0"
}

function Resolve-IsccExecutable {
    param([string]$ExplicitPath)
    if ($ExplicitPath) {
        if (-not (Test-Path -LiteralPath $ExplicitPath -PathType Leaf)) {
            throw "Specified ISCC.exe not found: $ExplicitPath"
        }
        return (Resolve-Path -LiteralPath $ExplicitPath).Path
    }

    $cmd = Get-Command 'ISCC.exe' -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }

    $candidates = @(
        'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
        'C:\Program Files\Inno Setup 6\ISCC.exe',
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
    )
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) {
            return $candidate
        }
    }
    throw 'Inno Setup 6 compiler (ISCC.exe) not found. Install Inno Setup 6 or pass -IsccPath.'
}

if (-not $Version) {
    $Version = Get-CargoPackageVersion -ManifestPath $BackendManifest
}
$Version = $Version.Trim().TrimStart('v', 'V')
$NumericVersion = Convert-ToNumericVersion -Semver $Version

Write-Host "=== Building MihoyoDailyRunner Installer v$Version (Numeric: $NumericVersion) ==="

if (-not $SkipTests) {
    Write-Host '[1/5] Running Rust backend tests...'
    & cargo test --manifest-path $BackendManifest
    if ($LASTEXITCODE -ne 0) {
        throw "cargo test failed with exit code $LASTEXITCODE"
    }
}
else {
    Write-Host '[1/5] Skipping backend tests (-SkipTests).'
}

if (Test-Path -LiteralPath $StageDir) {
    Remove-Item -LiteralPath $StageDir -Recurse -Force
}
New-Item -ItemType Directory -Path $StageAppDir -Force | Out-Null
New-Item -ItemType Directory -Path $StageConfigDir -Force | Out-Null

if (-not $SkipBuild) {
    Write-Host '[2/5] Building Rust backend (Release)...'
    & cargo build --release --manifest-path $BackendManifest
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }

    Write-Host '[3/5] Publishing WinUI 3 frontend (Release, win-x64, self-contained)...'
    & dotnet publish $FrontendCsproj `
        -c Release `
        -r win-x64 `
        --self-contained true `
        -p:Platform=x64 `
        -p:WindowsAppSDKSelfContained=true `
        -p:PublishSingleFile=false `
        -p:DebugType=none `
        -p:DebugSymbols=false `
        "-p:Version=$Version" `
        "-p:AssemblyVersion=$NumericVersion" `
        "-p:FileVersion=$NumericVersion" `
        -o $StageAppDir
    if ($LASTEXITCODE -ne 0) {
        throw "dotnet publish failed with exit code $LASTEXITCODE"
    }
}
else {
    Write-Host '[2/5] Skipping compile (-SkipBuild); staging existing Release binaries...'
    $PublishUiDir = Join-Path $RepoRoot 'frontend\MihoyoDailyRunner.UI\bin\x64\Release\net8.0-windows10.0.19041.0\win-x64\publish'
    $ReleaseUiDir = Join-Path $RepoRoot 'frontend\MihoyoDailyRunner.UI\bin\x64\Release\net8.0-windows10.0.19041.0'
    $SourceUiDir = if (Test-Path -LiteralPath (Join-Path $PublishUiDir 'MihoyoDailyRunner.UI.exe')) {
        $PublishUiDir
    } elseif (Test-Path -LiteralPath (Join-Path $ReleaseUiDir 'MihoyoDailyRunner.UI.exe')) {
        $ReleaseUiDir
    } else {
        throw "Existing Release UI binary not found in $PublishUiDir or $ReleaseUiDir"
    }
    Get-ChildItem -LiteralPath $SourceUiDir | Where-Object { $_.Name -ne 'win-x64' } | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination $StageAppDir -Recurse -Force
    }
}

Write-Host '[4/5] Staging clean installer payload...'
Get-ChildItem -Path $StageAppDir -Recurse -Filter '*.pdb' -File -ErrorAction SilentlyContinue | Remove-Item -Force

$BackendExe = Join-Path $RepoRoot 'backend\target\release\mihoyo-runner-backend.exe'
if (-not (Test-Path -LiteralPath $BackendExe -PathType Leaf)) {
    throw "Release backend executable not found: $BackendExe"
}
Copy-Item -LiteralPath $BackendExe -Destination (Join-Path $StageDir 'mihoyo-runner-backend.exe') -Force

$DefaultConfig = Join-Path $RepoRoot 'config\default_config.yaml'
if (-not (Test-Path -LiteralPath $DefaultConfig -PathType Leaf)) {
    throw "Default config template not found: $DefaultConfig"
}
Copy-Item -LiteralPath $DefaultConfig -Destination (Join-Path $StageConfigDir 'default_config.yaml') -Force

$ForbiddenStagePaths = @(
    (Join-Path $StageDir 'config\user_config.yaml'),
    (Join-Path $StageDir 'config\history.json'),
    (Join-Path $StageDir 'modules'),
    (Join-Path $StageDir 'templates'),
    (Join-Path $StageDir 'diagnostics')
)
foreach ($forbidden in $ForbiddenStagePaths) {
    if (Test-Path -LiteralPath $forbidden) {
        throw "Staging directory leaked user-data path: $forbidden"
    }
}

$ResolvedIscc = Resolve-IsccExecutable -ExplicitPath $IsccPath
Write-Host "[5/5] Compiling Inno Setup installer via $ResolvedIscc..."
& $ResolvedIscc `
    "/DMyAppVersion=$Version" `
    "/DMyAppNumericVersion=$NumericVersion" `
    "/DStageDir=$StageDir" `
    "/DOutputDir=$OutputDir" `
    $IssPath
if ($LASTEXITCODE -ne 0) {
    throw "ISCC.exe failed with exit code $LASTEXITCODE"
}

$InstallerName = "MihoyoDailyRunner-Setup-v$Version.exe"
$InstallerPath = Join-Path $OutputDir $InstallerName
if (-not (Test-Path -LiteralPath $InstallerPath -PathType Leaf)) {
    throw "Expected installer was not produced: $InstallerPath"
}

$HashHex = (Get-FileHash -LiteralPath $InstallerPath -Algorithm SHA256).Hash.ToLowerInvariant()
$Sha256Path = "$InstallerPath.sha256"
$Sha256Content = "$HashHex  $InstallerName`n"
$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($Sha256Path, $Sha256Content, $Utf8NoBom)

$SizeMb = [Math]::Round((Get-Item -LiteralPath $InstallerPath).Length / 1MB, 2)
Write-Host "Installer built successfully:"
Write-Host "  File:   $InstallerPath ($SizeMb MB)"
Write-Host "  SHA256: $HashHex"
Write-Host "  Digest: $Sha256Path"
