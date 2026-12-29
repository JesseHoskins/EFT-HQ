@echo off
setlocal
title EFT HQ
cd /d "%~dp0"

if /i "%~1"=="--skip-update" goto :launch

set "EFT_HQ_BAT=%~f0"
set "EFT_HQ_DIR=%~dp0"
(
    powershell -NoProfile -ExecutionPolicy Bypass -Command "$t=[IO.File]::ReadAllText($env:EFT_HQ_BAT); $m='#__EFT_HQ_'+'PS1__'; Invoke-Expression $t.Substring($t.LastIndexOf($m)+$m.Length)"
    if errorlevel 20 (
        echo close the hub window first
        pause
        exit /b 1
    )
    if errorlevel 10 (
        call "%~f0" --skip-update
        exit /b
    )
)

:launch
if not exist "eft-hq.exe" (
    echo eft-hq.exe not found in "%~dp0"
    pause
    exit /b 1
)
set "LOGS_DIR=C:\Battlestate Games\Escape from Tarkov\Logs"
"eft-hq.exe" digest --logs-dir "%LOGS_DIR%"
start "" "http://127.0.0.1:47812/"
"eft-hq.exe" serve --logs-dir "%LOGS_DIR%"
pause
exit /b %ERRORLEVEL%

#__EFT_HQ_PS1__
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repo = 'JesseHoskins/eft-hq'
$assetName = 'eft-hq-windows.zip'
$protected = @('manual.json', 'cursor.json', 'events.ndjson', 'snapshot.json', 'capture.json', 'capture.log', 'user_overrides.json', 'quest_candidates.json')

$appDir = $env:EFT_HQ_DIR.TrimEnd('\')
$versionFile = Join-Path $appDir 'version.txt'
$exePath = Join-Path $appDir 'eft-hq.exe'
$logFile = Join-Path $appDir 'eft-hq.log'

function Write-UpdateLog([string]$msg) {
    try {
        $ts = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
        $clean = ($msg -replace '[\r\n\t]+', ' ').Trim()
        if ($clean.Length -gt 400) { $clean = $clean.Substring(0, 400) }
        [IO.File]::AppendAllText($logFile, "$ts [update] $clean`r`n", [Text.Encoding]::UTF8)
    } catch {
        # Best-effort logging only
    }
}

function Move-FileWithRetry([string]$src, [string]$dst) {
    $lastErr = $null
    for ($i = 1; $i -le 5; $i++) {
        try {
            if (Test-Path -LiteralPath $dst) {
                Remove-Item -LiteralPath $dst -Force -ErrorAction Stop
            }
            Move-Item -LiteralPath $src -Destination $dst -Force -ErrorAction Stop
            return
        } catch {
            $lastErr = $_
            if ($i -lt 5) {
                Start-Sleep -Milliseconds (100 * $i)
            }
        }
    }
    throw $lastErr
}

function Replace-ExeAtomic([string]$srcExe, [string]$dstExe, [string]$dir) {
    $tag = [Guid]::NewGuid().ToString('N').Substring(0, 8)
    $staged = Join-Path $dir "eft-hq.exe.new.$tag"
    $backup = Join-Path $dir "eft-hq.exe.old.$tag"
    Copy-Item -LiteralPath $srcExe -Destination $staged -Force
    $hadExisting = Test-Path -LiteralPath $dstExe -PathType Leaf
    if ($hadExisting) {
        try {
            Move-Item -LiteralPath $dstExe -Destination $backup -Force -ErrorAction Stop
        } catch {
            Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
            throw
        }
    }
    try {
        Move-FileWithRetry -src $staged -dst $dstExe
    } catch {
        Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
        if ($hadExisting -and (Test-Path -LiteralPath $backup -PathType Leaf)) {
            Move-Item -LiteralPath $backup -Destination $dstExe -Force -ErrorAction SilentlyContinue
        }
        throw
    }
    if ($hadExisting -and (Test-Path -LiteralPath $backup -PathType Leaf)) {
        Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
    }
}

function ConvertTo-UtcOffset($val) {
    if ($null -eq $val) { return $null }
    if ($val -is [datetimeoffset]) { return $val.ToUniversalTime() }
    if ($val -is [datetime]) { return ([datetimeoffset]$val).ToUniversalTime() }
    $dt = [datetimeoffset]::MinValue
    if ([datetimeoffset]::TryParse($val.ToString(), [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::AssumeUniversal, [ref]$dt)) {
        return $dt.ToUniversalTime()
    }
    return $null
}

try {
    $localSha = $null
    $localDate = $null
    if (Test-Path -LiteralPath $versionFile -PathType Leaf) {
        $raw = Get-Content -LiteralPath $versionFile -Raw -ErrorAction SilentlyContinue
        if ($raw) {
            $parts = $raw.Trim() -split '\s+'
            if ($parts.Count -ge 1 -and $parts[0] -match '^[0-9a-fA-F]{7,40}$') {
                $localSha = $parts[0].ToLowerInvariant()
            }
            if ($parts.Count -ge 2) {
                $localDate = ConvertTo-UtcOffset $parts[1]
            }
        }
    }

    $token = $null
    if ($env:GH_TOKEN) {
        $token = $env:GH_TOKEN.Trim()
    } elseif ($env:GITHUB_TOKEN) {
        $token = $env:GITHUB_TOKEN.Trim()
    } else {
        $ghCmd = Get-Command gh -ErrorAction SilentlyContinue
        $ghDefault = if ($env:ProgramFiles) { Join-Path $env:ProgramFiles 'GitHub CLI\gh.exe' } else { $null }
        $ghPath = if ($ghCmd) { $ghCmd.Source } elseif ($ghDefault -and (Test-Path -LiteralPath $ghDefault -PathType Leaf)) { $ghDefault } else { $null }
        if ($ghPath) {
            $prevEap = $ErrorActionPreference
            $ErrorActionPreference = 'Continue'
            try {
                $t = & $ghPath auth token 2>$null
                if ($LASTEXITCODE -eq 0 -and $t) {
                    $token = ($t | Select-Object -First 1).ToString().Trim()
                }
            } finally {
                $ErrorActionPreference = $prevEap
            }
        }
    }

    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $headers = @{
        'User-Agent'           = 'eft-hq-launcher'
        'Accept'               = 'application/vnd.github+json'
        'X-GitHub-Api-Version' = '2022-11-28'
    }
    if ($token) {
        $headers['Authorization'] = "Bearer $token"
    }

    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases/latest" -Headers $headers -TimeoutSec 5
    $asset = $release.assets | Where-Object { $_.name -eq $assetName } | Select-Object -First 1
    if (-not $asset) { throw 'asset not found' }

    $remoteSha = $null
    if ($release.tag_name) {
        try {
            $escapedTag = [Uri]::EscapeDataString($release.tag_name)
            $commit = Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/commits/$escapedTag" -Headers $headers -TimeoutSec 5
            if ($commit.sha -and $commit.sha -match '^[0-9a-fA-F]{7,40}$') {
                $remoteSha = $commit.sha.ToLowerInvariant()
            }
        } catch {
            # Fall back to target_commitish if commit lookup fails
        }
    }
    if (-not $remoteSha -and $release.target_commitish -and $release.target_commitish -match '^[0-9a-fA-F]{7,40}$') {
        $remoteSha = $release.target_commitish.ToLowerInvariant()
    }

    $assetDate = ConvertTo-UtcOffset $asset.updated_at
    $remoteDate = $null
    foreach ($cand in @($asset.updated_at, $release.published_at)) {
        $u = ConvertTo-UtcOffset $cand
        if ($u -and (-not $remoteDate -or $u -gt $remoteDate)) {
            $remoteDate = $u
        }
    }

    $isNewer = $false
    if ($localSha -and $remoteSha) {
        if ($remoteSha.StartsWith($localSha, 'OrdinalIgnoreCase') -or $localSha.StartsWith($remoteSha, 'OrdinalIgnoreCase')) {
            if ($localDate -and $assetDate -and (($assetDate - $localDate).TotalSeconds -gt 60)) {
                $isNewer = $true
            } else {
                $isNewer = $false
            }
        } elseif ($localDate -and $remoteDate) {
            $isNewer = ($remoteDate -gt $localDate)
        } else {
            $isNewer = $true
        }
    } elseif ($localDate -and $remoteDate) {
        $isNewer = ($remoteDate -gt $localDate)
    } elseif (-not $localSha) {
        $isNewer = $true
    }

    $localShort = if ($localSha) { $localSha.Substring(0, [Math]::Min(7, $localSha.Length)) } else { $null }
    $remoteShort = if ($remoteSha) { $remoteSha.Substring(0, [Math]::Min(7, $remoteSha.Length)) } elseif ($release.tag_name) { $release.tag_name } else { 'latest' }

    if (-not $isNewer) {
        $curLabel = if ($remoteShort) { $remoteShort } elseif ($localShort) { $localShort } else { 'latest' }
        Write-Host "update check: current ($curLabel)"
        exit 0
    }

    if (Test-Path -LiteralPath $exePath -PathType Leaf) {
        try {
            $fs = [IO.File]::Open($exePath, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
            $fs.Close()
        } catch [System.IO.IOException] {
            Write-UpdateLog 'launcher update skipped: exe in use'
            Write-Host "update check skipped: exe in use"
            exit 20
        } catch [System.UnauthorizedAccessException] {
            Write-UpdateLog 'launcher update skipped: exe in use'
            Write-Host "update check skipped: exe in use"
            exit 20
        }
    }

    if ($localShort) {
        Write-UpdateLog "launcher updating $localShort -> $remoteShort"
        Write-Host "update check: updating $localShort -> $remoteShort"
    } else {
        Write-UpdateLog "launcher updating to $remoteShort"
        Write-Host "update check: updating to $remoteShort"
    }

    $tmpDir = Join-Path ([IO.Path]::GetTempPath()) ("eft-hq-update-" + [Guid]::NewGuid().ToString('N'))
    $zipPath = Join-Path $tmpDir $assetName
    $extractDir = Join-Path $tmpDir 'extract'
    try {
        New-Item -ItemType Directory -Force -Path $extractDir | Out-Null
        $dlHeaders = @{
            'User-Agent' = 'eft-hq-launcher'
            'Accept'     = 'application/octet-stream'
        }
        if ($token) {
            $dlHeaders['Authorization'] = "Bearer $token"
        }
        Invoke-WebRequest -Uri $asset.url -Headers $dlHeaders -OutFile $zipPath -TimeoutSec 30 -UseBasicParsing
        Expand-Archive -LiteralPath $zipPath -DestinationPath $extractDir -Force

        $exeFound = Get-ChildItem -LiteralPath $extractDir -Filter 'eft-hq.exe' -Recurse -File | Select-Object -First 1
        if (-not $exeFound) { throw 'eft-hq.exe missing in archive' }
        $srcRoot = $exeFound.DirectoryName

        try {
            Replace-ExeAtomic -srcExe $exeFound.FullName -dstExe $exePath -dir $appDir
        } catch [System.IO.IOException] {
            Write-UpdateLog 'launcher update skipped: exe in use during swap'
            Write-Host "update check skipped: exe in use"
            exit 20
        } catch [System.UnauthorizedAccessException] {
            Write-UpdateLog 'launcher update skipped: exe in use during swap'
            Write-Host "update check skipped: exe in use"
            exit 20
        }

        $srcData = Join-Path $srcRoot 'data'
        if (Test-Path -LiteralPath $srcData -PathType Container) {
            $dstData = Join-Path $appDir 'data'
            New-Item -ItemType Directory -Force -Path $dstData | Out-Null
            Get-ChildItem -LiteralPath $srcData -Recurse -File | ForEach-Object {
                $rel = $_.FullName.Substring($srcData.Length).TrimStart('\', '/')
                $dstFile = Join-Path $dstData $rel
                $dstParent = Split-Path -Path $dstFile -Parent
                if (-not (Test-Path -LiteralPath $dstParent -PathType Container)) {
                    New-Item -ItemType Directory -Force -Path $dstParent | Out-Null
                }
                $isProtected = ($protected -contains $_.Name.ToLowerInvariant()) -and ($rel -eq $_.Name)
                if ($isProtected -and (Test-Path -LiteralPath $dstFile)) {
                    return
                }
                Copy-Item -LiteralPath $_.FullName -Destination $dstFile -Force
            }
        }

        $srcVer = Join-Path $srcRoot 'version.txt'
        if (Test-Path -LiteralPath $srcVer -PathType Leaf) {
            Copy-Item -LiteralPath $srcVer -Destination $versionFile -Force
        } elseif ($remoteSha) {
            $stamp = if ($remoteDate) { $remoteDate.ToString('yyyy-MM-ddTHH:mm:ssZ') } else { '' }
            ("$remoteSha $stamp").Trim() | Set-Content -LiteralPath $versionFile -Encoding ascii
        }

        $srcBat = Join-Path $srcRoot 'eft-hq.bat'
        if (Test-Path -LiteralPath $srcBat -PathType Leaf) {
            Copy-Item -LiteralPath $srcBat -Destination (Join-Path $appDir 'eft-hq.bat') -Force
        }

        Write-UpdateLog "launcher update ok: $remoteShort"
        exit 10
    } finally {
        if (Test-Path -LiteralPath $tmpDir) {
            Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
} catch {
    $reason = $_.Exception.Message -replace '[\r\n]+', ' '
    if ($reason.Length -gt 80) { $reason = $reason.Substring(0, 80) }
    Write-UpdateLog "launcher update skipped: $reason"
    Write-Host "update check skipped: $reason"
    exit 0
}
