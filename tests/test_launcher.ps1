$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repoRoot = Split-Path -Path $PSScriptRoot -Parent
$batPath = Join-Path $repoRoot 'eft-hq.bat'
$batText = [IO.File]::ReadAllText($batPath)
$marker = '#__EFT_HQ_PS1__'
$ps1Code = $batText.Substring($batText.LastIndexOf($marker) + $marker.Length)

function New-FakeZip($zipPath, $exeContent, $versionContent) {
    $stage = Join-Path ([IO.Path]::GetTempPath()) ("eft-hq-stage-" + [Guid]::NewGuid().ToString('N'))
    try {
        New-Item -ItemType Directory -Force -Path (Join-Path $stage 'data') | Out-Null
        Set-Content -LiteralPath (Join-Path $stage 'eft-hq.exe') -Value $exeContent -Encoding ascii -NoNewline
        Set-Content -LiteralPath (Join-Path $stage 'version.txt') -Value $versionContent -Encoding ascii
        Set-Content -LiteralPath (Join-Path $stage 'data\manual.json') -Value '{"seed":true}' -Encoding ascii -NoNewline
        Set-Content -LiteralPath (Join-Path $stage 'data\tarkov-meta.json') -Value '{"meta":"new"}' -Encoding ascii -NoNewline
        Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zipPath -Force
    } finally {
        Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Invoke-LauncherCase {
    param(
        [string]$LocalVersion,
        [string]$MockBody
    )
    $appDir = Join-Path ([IO.Path]::GetTempPath()) ("eft-hq-test-" + [Guid]::NewGuid().ToString('N'))
    $fakeZip = Join-Path $appDir 'remote.zip'
    $runDir = Join-Path $appDir 'app'
    $harness = Join-Path $appDir 'harness.ps1'
    try {
        New-Item -ItemType Directory -Force -Path (Join-Path $runDir 'data') | Out-Null
        Set-Content -LiteralPath (Join-Path $runDir 'eft-hq.exe') -Value 'OLD' -Encoding ascii -NoNewline
        Set-Content -LiteralPath (Join-Path $runDir 'version.txt') -Value $LocalVersion -Encoding ascii
        Set-Content -LiteralPath (Join-Path $runDir 'data\manual.json') -Value '{"player":true}' -Encoding ascii -NoNewline
        Set-Content -LiteralPath (Join-Path $runDir 'data\tarkov-meta.json') -Value '{"meta":"old"}' -Encoding ascii -NoNewline
        New-FakeZip -zipPath $fakeZip -exeContent 'NEW' -versionContent 'b1d3c65 2026-12-28T19:25:56Z'

        $harnessSrc = @"
`$env:EFT_HQ_DIR = '$($runDir.Replace("'","''"))'
`$env:GH_TOKEN = 'test-token'
`$script:fakeZip = '$($fakeZip.Replace("'","''"))'
$MockBody
function Invoke-WebRequest {
    param(`$Uri, `$Headers, `$OutFile, `$TimeoutSec, [switch]`$UseBasicParsing)
    Copy-Item -LiteralPath `$script:fakeZip -Destination `$OutFile -Force
}
$ps1Code
"@
        Set-Content -LiteralPath $harness -Value $harnessSrc -Encoding utf8
        $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $harness 2>&1 | Out-String
        $code = $LASTEXITCODE
        return [PSCustomObject]@{
            ExitCode   = $code
            Output     = $out.Trim()
            Exe        = [IO.File]::ReadAllText((Join-Path $runDir 'eft-hq.exe'))
            Version    = [IO.File]::ReadAllText((Join-Path $runDir 'version.txt')).Trim()
            Manual     = [IO.File]::ReadAllText((Join-Path $runDir 'data\manual.json'))
            TarkovMeta = [IO.File]::ReadAllText((Join-Path $runDir 'data\tarkov-meta.json'))
        }
    } finally {
        Remove-Item -LiteralPath $appDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Assert-True($cond, $msg) {
    if (-not $cond) { throw "ASSERT FAILED: $msg" }
}

# Case 1: Edited release — target_commitish is STALE at d97467a, tag commit API returns b1d3c65.
$r1 = Invoke-LauncherCase -LocalVersion 'd97467a 2026-12-28T18:00:00Z' -MockBody @'
function Invoke-RestMethod {
    param($Uri, $Headers, $TimeoutSec)
    if ($Uri -like '*/releases/latest') {
        return [PSCustomObject]@{
            tag_name         = 'latest'
            target_commitish = 'd97467a5ad1bf00e34759a6a935294d9c96ba319'
            published_at     = '2026-12-28T18:00:00Z'
            assets           = @([PSCustomObject]@{
                name       = 'eft-hq-windows.zip'
                url        = 'https://api.github.com/fake/asset'
                updated_at = '2026-12-28T19:26:00Z'
            })
        }
    }
    if ($Uri -like '*/commits/latest') {
        return [PSCustomObject]@{ sha = 'b1d3c65591efc69ccfab63db29ae75c4117cfb7a' }
    }
    throw "unexpected URI: $Uri"
}
'@
Assert-True ($r1.ExitCode -eq 10) "Case 1 expected exit 10, got $($r1.ExitCode) ($($r1.Output))"
Assert-True ($r1.Output -eq 'update check: updating d97467a -> b1d3c65') "Case 1 output mismatch: '$($r1.Output)'"
Assert-True ($r1.Exe -eq 'NEW') "Case 1 exe not replaced"
Assert-True ($r1.Manual -eq '{"player":true}') "Case 1 protected manual.json was overwritten"
Assert-True ($r1.TarkovMeta -eq '{"meta":"new"}') "Case 1 tarkov-meta.json not updated"
Write-Host "PASS case 1: edited release (stale target_commitish, current tag)"

# Case 2: Tag lookup fails, falls back to matching target_commitish, BUT asset.updated_at > 60s newer.
$r2 = Invoke-LauncherCase -LocalVersion 'd97467a 2026-12-28T18:00:00Z' -MockBody @'
function Invoke-RestMethod {
    param($Uri, $Headers, $TimeoutSec)
    if ($Uri -like '*/releases/latest') {
        return [PSCustomObject]@{
            tag_name         = 'latest'
            target_commitish = 'd97467a5ad1bf00e34759a6a935294d9c96ba319'
            published_at     = '2026-12-28T18:00:00Z'
            assets           = @([PSCustomObject]@{
                name       = 'eft-hq-windows.zip'
                url        = 'https://api.github.com/fake/asset'
                updated_at = '2026-12-28T18:02:00Z'
            })
        }
    }
    throw "commit lookup unavailable"
}
'@
Assert-True ($r2.ExitCode -eq 10) "Case 2 expected exit 10, got $($r2.ExitCode) ($($r2.Output))"
Assert-True ($r2.Output -eq 'update check: updating d97467a -> d97467a') "Case 2 output mismatch: '$($r2.Output)'"
Assert-True ($r2.Exe -eq 'NEW') "Case 2 exe not replaced"
Write-Host "PASS case 2: matching SHA triggers update when asset.updated_at > 60s newer"

# Case 3: Current release — tag SHA matches and asset.updated_at within 60s.
$r3 = Invoke-LauncherCase -LocalVersion 'b1d3c65 2026-12-28T19:25:56Z' -MockBody @'
function Invoke-RestMethod {
    param($Uri, $Headers, $TimeoutSec)
    if ($Uri -like '*/releases/latest') {
        return [PSCustomObject]@{
            tag_name         = 'latest'
            target_commitish = 'd97467a5ad1bf00e34759a6a935294d9c96ba319'
            published_at     = '2026-12-28T18:00:00Z'
            assets           = @([PSCustomObject]@{
                name       = 'eft-hq-windows.zip'
                url        = 'https://api.github.com/fake/asset'
                updated_at = '2026-12-28T19:26:10Z'
            })
        }
    }
    if ($Uri -like '*/commits/latest') {
        return [PSCustomObject]@{ sha = 'b1d3c65591efc69ccfab63db29ae75c4117cfb7a' }
    }
    throw "unexpected URI: $Uri"
}
'@
Assert-True ($r3.ExitCode -eq 0) "Case 3 expected exit 0, got $($r3.ExitCode) ($($r3.Output))"
Assert-True ($r3.Output -eq 'update check: current (b1d3c65)') "Case 3 output mismatch: '$($r3.Output)'"
Assert-True ($r3.Exe -eq 'OLD') "Case 3 exe should not be replaced"
Write-Host "PASS case 3: current release stays put and prints decision"

# Case 4: API error — exits 0 and prints short reason.
$r4 = Invoke-LauncherCase -LocalVersion 'b1d3c65 2026-12-28T19:25:56Z' -MockBody @'
function Invoke-RestMethod {
    param($Uri, $Headers, $TimeoutSec)
    throw 'offline'
}
'@
Assert-True ($r4.ExitCode -eq 0) "Case 4 expected exit 0, got $($r4.ExitCode) ($($r4.Output))"
Assert-True ($r4.Output -eq 'update check skipped: offline') "Case 4 output mismatch: '$($r4.Output)'"
Assert-True ($r4.Exe -eq 'OLD') "Case 4 exe should not be replaced"
Write-Host "PASS case 4: API error skips cleanly and prints reason"

Write-Host "ALL LAUNCHER TESTS PASSED"
