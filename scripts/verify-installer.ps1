[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$InstallerPath,
    [string]$Sha256Path
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$OutputEncoding = [System.Text.Encoding]::UTF8
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$InstallerFull = (Resolve-Path -LiteralPath $InstallerPath).Path
if (-not $Sha256Path) {
    $Sha256Path = "$InstallerFull.sha256"
}
$Sha256Full = (Resolve-Path -LiteralPath $Sha256Path).Path

function Assert-True {
    param(
        [bool]$Condition,
        [string]$Message
    )
    if (-not $Condition) {
        throw "Verification failed: $Message"
    }
}

$AppIdKey = '{B7D5A8C2-9E41-4F6B-A3C9-2D8F5E1B7409}_is1'
$UninstallRegPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$AppIdKey"

$TempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("mdr-installer-verify-" + [System.Guid]::NewGuid().ToString('N').Substring(0, 8))
$InstallDir = Join-Path $TempRoot 'InstallTarget'

try {
    Write-Host '[1/6] Verifying .sha256 digest file and installer hash...'
    $InstallerName = [System.IO.Path]::GetFileName($InstallerFull)
    $ShaContent = ([System.IO.File]::ReadAllText($Sha256Full, [System.Text.Encoding]::UTF8)).Trim()
    Assert-True ($ShaContent -match '^([0-9a-f]{64})  (.+)$') "Unexpected .sha256 format: '$ShaContent'"
    $RecordedHash = $Matches[1]
    $RecordedFile = $Matches[2]
    Assert-True ($RecordedFile -eq $InstallerName) "Recorded filename '$RecordedFile' does not match '$InstallerName'"
    $ActualHash = (Get-FileHash -LiteralPath $InstallerFull -Algorithm SHA256).Hash.ToLowerInvariant()
    Assert-True ($ActualHash -eq $RecordedHash) "SHA256 mismatch (recorded=$RecordedHash, actual=$ActualHash)"
    Write-Host "  SHA256 OK: $ActualHash"

    Write-Host "[2/6] Running fresh silent install to $InstallDir..."
    New-Item -ItemType Directory -Path $TempRoot -Force | Out-Null
    $InstallArgs = @(
        '/VERYSILENT',
        '/SP-',
        '/SUPPRESSMSGBOXES',
        '/NORESTART',
        '/CURRENTUSER',
        '/NOAUTORUN',
        "/DIR=$InstallDir"
    )
    $Proc = Start-Process -FilePath $InstallerFull -ArgumentList $InstallArgs -Wait -PassThru
    Assert-True ($Proc.ExitCode -eq 0) "Fresh install exited with code $($Proc.ExitCode)"

    Write-Host '[3/6] Checking installed files, data directories, registry key, and backend --check...'
    $RequiredFiles = @(
        'MihoyoDailyRunner.UI.exe',
        'mihoyo-runner-backend.exe',
        'config\default_config.yaml',
        'LICENSE',
        'unins000.exe'
    )
    foreach ($rel in $RequiredFiles) {
        $p = Join-Path $InstallDir $rel
        Assert-True (Test-Path -LiteralPath $p -PathType Leaf) "Missing installed file: $p"
    }
    foreach ($sub in @('config', 'modules', 'templates', 'diagnostics')) {
        $d = Join-Path $InstallDir $sub
        Assert-True (Test-Path -LiteralPath $d -PathType Container) "Missing data directory: $d"
    }
    Assert-True (Test-Path -LiteralPath $UninstallRegPath) "Missing uninstall registry entry: $UninstallRegPath"

    $BackendExe = Join-Path $InstallDir 'mihoyo-runner-backend.exe'
    $CheckOutput = (& $BackendExe --check --root $InstallDir 2>&1 | Out-String)
    Assert-True ($LASTEXITCODE -eq 0) "mihoyo-runner-backend.exe --check exited with $LASTEXITCODE`n$CheckOutput"
    Assert-True ($CheckOutput.Contains('安装态 (安装目录优先)')) "Expected install-dir-first mode in --check output:`n$CheckOutput"
    Write-Host '  Fresh install layout and backend --check verified.'

    Write-Host '[4/6] Seeding sentinel user data and testing silent overwrite upgrade...'
    $Sentinels = @{
        'config\user_config.yaml'  = "server: cn_official`nbackend_port: 17409`ndisclaimer_accepted: true`n# sentinel-user-config`n"
        'config\history.json'      = '[{"date":"2026-12-15","game_id":"genshin","status":"success"}]'
        'modules\test_mod\module.yaml' = "id: test_mod`nname: Test`ndisplay_name: Test`nprocess_name: Test.exe`n"
        'templates\test_mod\icon.png'  = 'SENTINEL_PNG_BYTES_123456'
        'diagnostics\report.txt'       = 'sentinel diagnostic report'
    }
    foreach ($entry in $Sentinels.GetEnumerator()) {
        $target = Join-Path $InstallDir $entry.Key
        $parent = Split-Path -Path $target -Parent
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
        [System.IO.File]::WriteAllText($target, $entry.Value, [System.Text.Encoding]::UTF8)
    }

    # Matches Ticket 06 updater.rs flags (+ /CURRENTUSER /NOAUTORUN for headless non-admin test)
    $UpgradeArgs = @(
        '/SILENT',
        '/SP-',
        '/SUPPRESSMSGBOXES',
        '/NORESTART',
        '/CLOSEAPPLICATIONS',
        '/RESTARTAPPLICATIONS',
        '/CURRENTUSER',
        '/NOAUTORUN',
        "/DIR=$InstallDir"
    )
    $UpgradeProc = Start-Process -FilePath $InstallerFull -ArgumentList $UpgradeArgs -Wait -PassThru
    Assert-True ($UpgradeProc.ExitCode -eq 0) "Overwrite upgrade exited with code $($UpgradeProc.ExitCode)"

    foreach ($entry in $Sentinels.GetEnumerator()) {
        $target = Join-Path $InstallDir $entry.Key
        Assert-True (Test-Path -LiteralPath $target -PathType Leaf) "Sentinel file lost after upgrade: $target"
        $actualText = [System.IO.File]::ReadAllText($target, [System.Text.Encoding]::UTF8)
        Assert-True ($actualText -eq $entry.Value) "Sentinel file modified after upgrade: $target"
    }
    Assert-True (Test-Path -LiteralPath (Join-Path $InstallDir 'MihoyoDailyRunner.UI.exe')) 'UI executable missing after upgrade'
    Assert-True (Test-Path -LiteralPath (Join-Path $InstallDir 'mihoyo-runner-backend.exe')) 'Backend executable missing after upgrade'
    Assert-True (Test-Path -LiteralPath (Join-Path $InstallDir 'config\default_config.yaml')) 'Default config missing after upgrade'
    Write-Host '  Overwrite upgrade preserved all 5 user-data sentinel files.'

    Write-Host '[5/6] Testing silent uninstall (default-keep user data)...'
    $Uninstaller = Join-Path $InstallDir 'unins000.exe'
    $UninstProc = Start-Process -FilePath $Uninstaller -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') -Wait -PassThru
    Assert-True ($UninstProc.ExitCode -eq 0) "Uninstaller exited with code $($UninstProc.ExitCode)"

    # Inno Setup uninstaller spawns a temporary copy and exits the original process early; poll until cleanup completes
    $Deadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $Deadline) {
        $uiGone = -not (Test-Path -LiteralPath (Join-Path $InstallDir 'MihoyoDailyRunner.UI.exe'))
        $backendGone = -not (Test-Path -LiteralPath (Join-Path $InstallDir 'mihoyo-runner-backend.exe'))
        $uninstGone = -not (Test-Path -LiteralPath $Uninstaller)
        $regGone = -not (Test-Path -LiteralPath $UninstallRegPath)
        if ($uiGone -and $backendGone -and $uninstGone -and $regGone) {
            break
        }
        Start-Sleep -Milliseconds 300
    }

    Assert-True (-not (Test-Path -LiteralPath (Join-Path $InstallDir 'MihoyoDailyRunner.UI.exe'))) 'UI executable still exists after uninstall'
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $InstallDir 'mihoyo-runner-backend.exe'))) 'Backend executable still exists after uninstall'
    Assert-True (-not (Test-Path -LiteralPath $Uninstaller)) 'unins000.exe still exists after uninstall'
    Assert-True (-not (Test-Path -LiteralPath $UninstallRegPath)) "Uninstall registry entry still exists: $UninstallRegPath"

    foreach ($entry in $Sentinels.GetEnumerator()) {
        $target = Join-Path $InstallDir $entry.Key
        Assert-True (Test-Path -LiteralPath $target -PathType Leaf) "User data was deleted during default uninstall: $target"
        $actualText = [System.IO.File]::ReadAllText($target, [System.Text.Encoding]::UTF8)
        Assert-True ($actualText -eq $entry.Value) "User data altered during uninstall: $target"
    }
    Write-Host '  Silent uninstall removed program binaries and preserved all 5 user-data sentinel files.'
    Write-Host '[6/6] All installer verification checks PASSED.'
}
finally {
    if (Test-Path -LiteralPath $UninstallRegPath) {
        try {
            $uninstExe = Join-Path $InstallDir 'unins000.exe'
            if (Test-Path -LiteralPath $uninstExe) {
                Start-Process -FilePath $uninstExe -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/PURGEDATA') -Wait | Out-Null
                Start-Sleep -Milliseconds 800
            }
        }
        catch {
            # ignore fallback cleanup errors
        }
        if (Test-Path -LiteralPath $UninstallRegPath) {
            Remove-Item -LiteralPath $UninstallRegPath -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
    if (Test-Path -LiteralPath $TempRoot) {
        Remove-Item -LiteralPath $TempRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}
