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

# Case 5: All protected files (including capture.log, user_overrides.json, quest_candidates.json) are preserved.
$appDir5 = Join-Path ([IO.Path]::GetTempPath()) ("eft-hq-test5-" + [Guid]::NewGuid().ToString('N'))
$fakeZip5 = Join-Path $appDir5 'remote.zip'
$runDir5 = Join-Path $appDir5 'app'
$stage5 = Join-Path $appDir5 'stage'
$harness5 = Join-Path $appDir5 'harness.ps1'
try {
    New-Item -ItemType Directory -Force -Path (Join-Path $runDir5 'data') | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $stage5 'data') | Out-Null
    Set-Content -LiteralPath (Join-Path $runDir5 'eft-hq.exe') -Value 'OLD' -Encoding ascii -NoNewline
    Set-Content -LiteralPath (Join-Path $runDir5 'version.txt') -Value 'd97467a 2026-12-28T18:00:00Z' -Encoding ascii
    Set-Content -LiteralPath (Join-Path $runDir5 'data\manual.json') -Value '{"player":true}' -Encoding ascii -NoNewline
    Set-Content -LiteralPath (Join-Path $runDir5 'data\capture.log') -Value 'PLAYER_CAP_LOG' -Encoding ascii -NoNewline
    Set-Content -LiteralPath (Join-Path $runDir5 'data\user_overrides.json') -Value '{"uo":"player"}' -Encoding ascii -NoNewline
    Set-Content -LiteralPath (Join-Path $runDir5 'data\quest_candidates.json') -Value '{"cand":"player"}' -Encoding ascii -NoNewline

    Set-Content -LiteralPath (Join-Path $stage5 'eft-hq.exe') -Value 'NEW' -Encoding ascii -NoNewline
    Set-Content -LiteralPath (Join-Path $stage5 'version.txt') -Value 'b1d3c65 2026-12-28T19:25:56Z' -Encoding ascii
    Set-Content -LiteralPath (Join-Path $stage5 'data\manual.json') -Value '{"seed":true}' -Encoding ascii -NoNewline
    Set-Content -LiteralPath (Join-Path $stage5 'data\capture.log') -Value 'SEED_CAP_LOG' -Encoding ascii -NoNewline
    Set-Content -LiteralPath (Join-Path $stage5 'data\user_overrides.json') -Value '{"uo":"seed"}' -Encoding ascii -NoNewline
    Set-Content -LiteralPath (Join-Path $stage5 'data\quest_candidates.json') -Value '{"cand":"seed"}' -Encoding ascii -NoNewline
    Compress-Archive -Path (Join-Path $stage5 '*') -DestinationPath $fakeZip5 -Force

    $harnessSrc5 = @"
`$env:EFT_HQ_DIR = '$($runDir5.Replace("'","''"))'
`$env:GH_TOKEN = 'test-token'
`$script:fakeZip = '$($fakeZip5.Replace("'","''"))'
function Invoke-RestMethod {
    param(`$Uri, `$Headers, `$TimeoutSec)
    if (`$Uri -like '*/releases/latest') {
        return [PSCustomObject]@{
            tag_name         = 'latest'
            target_commitish = 'b1d3c65591efc69ccfab63db29ae75c4117cfb7a'
            published_at     = '2026-12-28T19:26:00Z'
            assets           = @([PSCustomObject]@{
                name       = 'eft-hq-windows.zip'
                url        = 'https://api.github.com/fake/asset'
                updated_at = '2026-12-28T19:26:00Z'
            })
        }
    }
    if (`$Uri -like '*/commits/latest') {
        return [PSCustomObject]@{ sha = 'b1d3c65591efc69ccfab63db29ae75c4117cfb7a' }
    }
    throw "unexpected URI: `$Uri"
}
function Invoke-WebRequest {
    param(`$Uri, `$Headers, `$OutFile, `$TimeoutSec, [switch]`$UseBasicParsing)
    Copy-Item -LiteralPath `$script:fakeZip -Destination `$OutFile -Force
}
$ps1Code
"@
    Set-Content -LiteralPath $harness5 -Value $harnessSrc5 -Encoding utf8
    $out5 = & powershell -NoProfile -ExecutionPolicy Bypass -File $harness5 2>&1 | Out-String
    $code5 = $LASTEXITCODE
    Assert-True ($code5 -eq 10) "Case 5 expected exit 10, got $code5 ($out5)"
    Assert-True ([IO.File]::ReadAllText((Join-Path $runDir5 'eft-hq.exe')) -eq 'NEW') "Case 5 exe not updated"
    Assert-True ([IO.File]::ReadAllText((Join-Path $runDir5 'data\capture.log')) -eq 'PLAYER_CAP_LOG') "Case 5 capture.log overwritten"
    Assert-True ([IO.File]::ReadAllText((Join-Path $runDir5 'data\user_overrides.json')) -eq '{"uo":"player"}') "Case 5 user_overrides.json overwritten"
    Assert-True ([IO.File]::ReadAllText((Join-Path $runDir5 'data\quest_candidates.json')) -eq '{"cand":"player"}') "Case 5 quest_candidates.json overwritten"
    $log5 = [IO.File]::ReadAllText((Join-Path $runDir5 'eft-hq.log'))
    Assert-True ($log5 -match '\[update\] launcher update ok: b1d3c65') "Case 5 missing update ok log entry: $log5"
    Write-Host "PASS case 5: all protected files preserved and update logged"
} finally {
    Remove-Item -LiteralPath $appDir5 -Recurse -Force -ErrorAction SilentlyContinue
}

# Case 6: Locked exe returns exit 20, leaves exe untouched, and logs reason.
$appDir6 = Join-Path ([IO.Path]::GetTempPath()) ("eft-hq-test6-" + [Guid]::NewGuid().ToString('N'))
$runDir6 = Join-Path $appDir6 'app'
$harness6 = Join-Path $appDir6 'harness.ps1'
$lockHandle = $null
try {
    New-Item -ItemType Directory -Force -Path $runDir6 | Out-Null
    $exe6 = Join-Path $runDir6 'eft-hq.exe'
    Set-Content -LiteralPath $exe6 -Value 'OLD' -Encoding ascii -NoNewline
    Set-Content -LiteralPath (Join-Path $runDir6 'version.txt') -Value 'd97467a 2026-12-28T18:00:00Z' -Encoding ascii
    $lockHandle = [IO.File]::Open($exe6, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::Read)

    $harnessSrc6 = @"
`$env:EFT_HQ_DIR = '$($runDir6.Replace("'","''"))'
`$env:GH_TOKEN = 'test-token'
function Invoke-RestMethod {
    param(`$Uri, `$Headers, `$TimeoutSec)
    if (`$Uri -like '*/releases/latest') {
        return [PSCustomObject]@{
            tag_name         = 'latest'
            target_commitish = 'b1d3c65591efc69ccfab63db29ae75c4117cfb7a'
            published_at     = '2026-12-28T19:26:00Z'
            assets           = @([PSCustomObject]@{
                name       = 'eft-hq-windows.zip'
                url        = 'https://api.github.com/fake/asset'
                updated_at = '2026-12-28T19:26:00Z'
            })
        }
    }
    if (`$Uri -like '*/commits/latest') {
        return [PSCustomObject]@{ sha = 'b1d3c65591efc69ccfab63db29ae75c4117cfb7a' }
    }
    throw "unexpected URI: `$Uri"
}
$ps1Code
"@
    Set-Content -LiteralPath $harness6 -Value $harnessSrc6 -Encoding utf8
    $out6 = & powershell -NoProfile -ExecutionPolicy Bypass -File $harness6 2>&1 | Out-String
    $code6 = $LASTEXITCODE
    Assert-True ($code6 -eq 20) "Case 6 expected exit 20, got $code6 ($out6)"
    Assert-True ($out6.Trim() -eq 'update check skipped: exe in use') "Case 6 output mismatch: '$($out6.Trim())'"
    $log6 = [IO.File]::ReadAllText((Join-Path $runDir6 'eft-hq.log'))
    Assert-True ($log6 -match '\[update\] launcher update skipped: exe in use') "Case 6 missing log entry: $log6"
    Write-Host "PASS case 6: locked exe skips with exit 20 and logs reason"
} finally {
    if ($lockHandle) { $lockHandle.Close() }
    Remove-Item -LiteralPath $appDir6 -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "ALL LAUNCHER TESTS PASSED"
