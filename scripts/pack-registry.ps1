[CmdletBinding()]
param(
    [string]$RepoRoot,
    [switch]$SyncFromTemplatesDir,
    [switch]$RequireRecommendedTemplates,
    [switch]$UpdateIndexDate
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$AllowedExtensions = @('.yaml', '.yml', '.json', '.md', '.txt', '.png', '.jpg', '.jpeg')

if (-not $RepoRoot) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
}
else {
    $RepoRoot = (Resolve-Path -LiteralPath $RepoRoot).Path
}

$RegistryDir = Join-Path $RepoRoot 'registry'
$IndexPath = Join-Path $RegistryDir 'index.json'
$SourcesDir = Join-Path $RegistryDir 'sources'
$PackagesDir = Join-Path $RegistryDir 'packages'
$WorkspaceTemplatesDir = Join-Path $RepoRoot 'templates'

if (-not (Test-Path -LiteralPath $IndexPath -PathType Leaf)) {
    throw "未找到组件源索引文件: $IndexPath"
}
if (-not (Test-Path -LiteralPath $SourcesDir -PathType Container)) {
    throw "未找到组件源码目录: $SourcesDir"
}
if (-not (Test-Path -LiteralPath $PackagesDir -PathType Container)) {
    New-Item -ItemType Directory -Path $PackagesDir -Force | Out-Null
}

function Get-RecommendedTemplates {
    param([string]$ModuleYamlPath)

    $results = @()
    if (-not (Test-Path -LiteralPath $ModuleYamlPath -PathType Leaf)) {
        return $results
    }

    $inSection = $false
    foreach ($line in Get-Content -LiteralPath $ModuleYamlPath -Encoding UTF8) {
        if (-not $inSection) {
            if ($line -match '^recommended_templates\s*:\s*(?:#.*)?$') {
                $inSection = $true
            }
            continue
        }

        if ($line -match '^\S') {
            break
        }

        if ($line -match '^\s*(?:-\s*)?relative_path\s*:\s*[''"]?([^''"#]+?)[''"]?\s*(?:#.*)?$') {
            $rel = $Matches[1].Trim().Replace('\', '/')
            if ($rel) {
                $results += $rel
            }
        }
    }
    return $results
}

function Test-AllowedExtension {
    param([string]$PathOrEntry)

    $ext = [System.IO.Path]::GetExtension($PathOrEntry)
    if (-not $ext) {
        return $false
    }
    return $AllowedExtensions -contains $ext.ToLowerInvariant()
}

function Test-SafeZipEntryName {
    param([string]$EntryName)

    $trimmed = $EntryName.Trim()
    if (-not $trimmed) {
        throw '压缩包包含空路径条目'
    }
    $normalized = $trimmed.Replace('\', '/')
    if ($normalized.StartsWith('/') -or $normalized.Contains(':')) {
        throw "压缩包包含不安全的绝对路径条目: $EntryName"
    }
    foreach ($seg in $normalized.Split('/')) {
        if ($seg -eq '..') {
            throw "压缩包包含不安全的上级路径条目: $EntryName"
        }
    }
    if (-not $normalized.EndsWith('/')) {
        if (-not (Test-AllowedExtension -PathOrEntry $normalized)) {
            throw "压缩包包含白名单之外的文件 '$EntryName'（仅允许 .yaml/.yml/.json/.md/.txt/.png/.jpg/.jpeg）"
        }
    }
}

$IndexRaw = [System.IO.File]::ReadAllText($IndexPath, (New-Object System.Text.UTF8Encoding($false)))
$IndexObj = $IndexRaw | ConvertFrom-Json
$ModuleIds = @($IndexObj.modules | ForEach-Object { [string]$_.id })

if ($ModuleIds.Count -eq 0) {
    throw "组件源索引中没有任何组件定义: $IndexPath"
}

Write-Host "=== 打包官方游戏组件包 ($($ModuleIds -join ', ')) ==="

$MissingTemplates = @()
$ModuleReports = @()

foreach ($id in $ModuleIds) {
    $modSourceDir = Join-Path $SourcesDir $id
    if (-not (Test-Path -LiteralPath $modSourceDir -PathType Container)) {
        throw "缺少组件源码目录: $modSourceDir"
    }

    $moduleYamlPath = Join-Path $modSourceDir 'module.yaml'
    if (-not (Test-Path -LiteralPath $moduleYamlPath -PathType Leaf)) {
        throw "缺少组件清单文件: $moduleYamlPath"
    }

    $recommended = @(Get-RecommendedTemplates -ModuleYamlPath $moduleYamlPath)

    if ($SyncFromTemplatesDir -and $recommended.Count -gt 0) {
        foreach ($rel in $recommended) {
            $relOs = $rel.Replace('/', [System.IO.Path]::DirectorySeparatorChar)
            $srcPng = Join-Path $WorkspaceTemplatesDir $relOs
            $dstPng = Join-Path (Join-Path $modSourceDir 'templates') $relOs
            if (Test-Path -LiteralPath $srcPng -PathType Leaf) {
                $dstDir = Split-Path -Path $dstPng -Parent
                if (-not (Test-Path -LiteralPath $dstDir -PathType Container)) {
                    New-Item -ItemType Directory -Path $dstDir -Force | Out-Null
                }
                Copy-Item -LiteralPath $srcPng -Destination $dstPng -Force
                Write-Host "  [SYNC] $id`: 已同步模板 $rel"

                $srcJson = [System.IO.Path]::ChangeExtension($srcPng, '.json')
                $dstJson = [System.IO.Path]::ChangeExtension($dstPng, '.json')
                if (Test-Path -LiteralPath $srcJson -PathType Leaf) {
                    Copy-Item -LiteralPath $srcJson -Destination $dstJson -Force
                    $relJson = [System.IO.Path]::ChangeExtension($rel, '.json')
                    Write-Host "  [SYNC] $id`: 已同步元数据 $relJson"
                }
            }
        }
    }

    $readyCount = 0
    foreach ($rel in $recommended) {
        $relOs = $rel.Replace('/', [System.IO.Path]::DirectorySeparatorChar)
        $tplPng = Join-Path (Join-Path $modSourceDir 'templates') $relOs
        $tplJson = [System.IO.Path]::ChangeExtension($tplPng, '.json')

        if (Test-Path -LiteralPath $tplPng -PathType Leaf) {
            $readyCount++
            if (Test-Path -LiteralPath $tplJson -PathType Leaf) {
                Write-Host "  [READY]   $id`: templates/$rel (+ .json 元数据)" -ForegroundColor Green
            }
            else {
                Write-Warning "  [WARN]    $id`: templates/$rel 缺少同名 .json 元数据（包含 ref_width/ref_height，16:9 <-> 16:10 等比缩放强烈建议保留）"
            }
        }
        else {
            Write-Host "  [MISSING] $id`: 尚未采集基准模板 templates/$rel" -ForegroundColor Yellow
            $MissingTemplates += "$id -> templates/$rel (可先在模板采集工坊采集到 templates/$rel，再带 -SyncFromTemplatesDir 运行)"
        }
    }

    $ModuleReports += [PSCustomObject]@{
        Id             = $id
        SourceDir      = $modSourceDir
        TemplatesReady = $readyCount
        TemplatesTotal = $recommended.Count
    }
}

if ($RequireRecommendedTemplates -and $MissingTemplates.Count -gt 0) {
    Write-Host ''
    Write-Host '以下官方推荐纯图标基准模板尚未就绪，已中止打包：' -ForegroundColor Red
    foreach ($item in $MissingTemplates) {
        Write-Host "  - $item" -ForegroundColor Red
    }
    Write-Host ''
    Write-Host '请先运行 run.bat，在真机上打开对应游戏画面并通过「模板采集工坊」采集保存上述模板，然后重新执行：' -ForegroundColor Yellow
    Write-Host '  pwsh -NoProfile -ExecutionPolicy Bypass -File scripts\pack-registry.ps1 -SyncFromTemplatesDir -RequireRecommendedTemplates -UpdateIndexDate'
    exit 1
}

$SummaryRows = @()

foreach ($rep in $ModuleReports) {
    $id = $rep.Id
    $modSourceDir = $rep.SourceDir

    $sourceFiles = @(
        Get-ChildItem -LiteralPath $modSourceDir -Recurse -File |
        Where-Object { $_.Name -ne '.gitkeep' } |
        Sort-Object FullName
    )

    if ($sourceFiles.Count -eq 0) {
        throw "组件源码目录为空: $modSourceDir"
    }

    foreach ($file in $sourceFiles) {
        $rel = $file.FullName.Substring($modSourceDir.Length).TrimStart('\', '/').Replace('\', '/')
        if (-not (Test-AllowedExtension -PathOrEntry $rel)) {
            throw "拒绝打包组件 '$id'：包含不允许的文件 '$rel'（仅允许 .yaml/.yml/.json/.md/.txt/.png/.jpg/.jpeg，严禁脚本或可执行文件）"
        }
    }

    $targetZip = Join-Path $PackagesDir "$id.zip"
    $tempZip = Join-Path $PackagesDir ".$id.tmp.$([System.Guid]::NewGuid().ToString('N').Substring(0, 8)).zip"

    try {
        $zipStream = [System.IO.File]::Open($tempZip, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None)
        $archive = $null
        try {
            $archive = New-Object System.IO.Compression.ZipArchive($zipStream, [System.IO.Compression.ZipArchiveMode]::Create, $false)
            foreach ($file in $sourceFiles) {
                $entryName = $file.FullName.Substring($modSourceDir.Length).TrimStart('\', '/').Replace('\', '/')
                [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $archive,
                    $file.FullName,
                    $entryName,
                    [System.IO.Compression.CompressionLevel]::Optimal
                ) | Out-Null
            }
        }
        finally {
            if ($null -ne $archive) {
                $archive.Dispose()
            }
            elseif ($null -ne $zipStream) {
                $zipStream.Dispose()
            }
        }

        $tarOutput = & tar.exe -tf $tempZip 2>&1
        if ($LASTEXITCODE -ne 0) {
            $tarErr = ($tarOutput | Out-String).Trim()
            throw "tar.exe -tf 校验 $tempZip 失败 (exit=$LASTEXITCODE): $tarErr"
        }

        $tarEntries = @($tarOutput | ForEach-Object { [string]$_ } | Where-Object { $_.Trim().Length -gt 0 })
        if ($tarEntries.Count -eq 0) {
            throw "tar.exe -tf 检测到空压缩包: $tempZip"
        }
        foreach ($entry in $tarEntries) {
            Test-SafeZipEntryName -EntryName $entry
        }

        Move-Item -LiteralPath $tempZip -Destination $targetZip -Force
    }
    finally {
        if (Test-Path -LiteralPath $tempZip) {
            Remove-Item -LiteralPath $tempZip -Force -ErrorAction SilentlyContinue
        }
    }

    $zipSizeKb = [Math]::Round((Get-Item -LiteralPath $targetZip).Length / 1KB, 2)
    $SummaryRows += [PSCustomObject]@{
        ModuleId       = $id
        FilesInZip     = $sourceFiles.Count
        SizeKB         = $zipSizeKb
        TemplatesReady = "$($rep.TemplatesReady)/$($rep.TemplatesTotal)"
        PackagePath    = "registry/packages/$id.zip"
    }
}

if ($UpdateIndexDate) {
    $today = (Get-Date).ToString('yyyy-MM-dd')
    $updatedJson = [System.Text.RegularExpressions.Regex]::Replace(
        $IndexRaw,
        '("updated_at"\s*:\s*")[^"]*(")',
        ('${1}' + $today + '${2}'),
        [System.Text.RegularExpressions.RegexOptions]::None
    )
    $null = $updatedJson | ConvertFrom-Json
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($IndexPath, $updatedJson, $utf8NoBom)
    Write-Host "已更新 registry/index.json updated_at -> $today"
}

Write-Host ''
Write-Host '打包结果汇总：'
$SummaryRows | Format-Table -AutoSize | Out-String | Write-Host
