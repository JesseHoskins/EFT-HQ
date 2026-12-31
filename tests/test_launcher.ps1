param(
    [string]$ExePath = ''
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repoRoot = Split-Path -Path $PSScriptRoot -Parent

function Assert-True($cond, $msg) {
    if (-not $cond) { throw "ASSERT FAILED: $msg" }
}

function Get-FreeTcpPort {
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    try {
        $listener.Start()
        return ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
    } finally {
        $listener.Stop()
    }
}

function Wait-ServerReady([int]$port, $proc = $null, [int]$timeoutSec = 10) {
    $deadline = (Get-Date).AddSeconds($timeoutSec)
    while ((Get-Date) -lt $deadline) {
        if ($null -ne $proc -and $proc.HasExited) {
            throw "Server process exited early with code $($proc.ExitCode)"
        }
        try {
            $resp = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/settings" -TimeoutSec 2
            if ($null -ne $resp) { return $resp }
        } catch {
            Start-Sleep -Milliseconds 150
        }
    }
    throw "Server on port $port did not become ready within ${timeoutSec}s"
}

function Stop-TestServer($proc, [int]$port) {
    if ($null -eq $proc) { return }
    try {
        Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/shutdown" -Method Post -TimeoutSec 2 | Out-Null
    } catch {
        # Best effort shutdown before forced kill
    }
    if (-not $proc.HasExited) {
        $exited = $proc.WaitForExit(3000)
        if (-not $exited) {
            try { $proc.Kill() } catch {}
            $proc.WaitForExit(2000) | Out-Null
        }
    }
}

function Resolve-TargetExe {
    if ($ExePath) {
        Assert-True (Test-Path -LiteralPath $ExePath -PathType Leaf) "ExePath not found: $ExePath"
        return (Resolve-Path -LiteralPath $ExePath).Path
    }
    $release = Join-Path $repoRoot 'target\release\eft-hq.exe'
    $debug = Join-Path $repoRoot 'target\debug\eft-hq.exe'
    if (Test-Path -LiteralPath $release -PathType Leaf) { return $release }
    if (Test-Path -LiteralPath $debug -PathType Leaf) { return $debug }
    throw "No built eft-hq.exe found (checked $release and $debug)"
}

function Quote-Arg([string]$arg) {
    if ($arg -match '[\s"]') {
        return '"' + ($arg -replace '"', '\"') + '"'
    }
    return $arg
}

function Invoke-ExeCapture([string]$exe, [string[]]$arguments) {
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $exe
    $psi.Arguments = ($arguments | ForEach-Object { Quote-Arg $_ }) -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEnd()
    $stderr = $p.StandardError.ReadToEnd()
    $p.WaitForExit()
    return [PSCustomObject]@{
        ExitCode = $p.ExitCode
        StdOut   = $stdout
        StdErr   = $stderr
    }
}

$exe = Resolve-TargetExe
Write-Host "Using exe: $exe"

# Case 1: build.yml packages EXE-only (no eft-hq.bat) and preserves release body contract.
$buildYml = [IO.File]::ReadAllText((Join-Path $repoRoot '.github\workflows\build.yml'))
Assert-True ($buildYml -notmatch 'Copy-Item\s+eft-hq\.bat') 'build.yml still copies eft-hq.bat into dist/'
Assert-True ($buildYml -match 'Copy-Item\s+target/release/eft-hq\.exe\s+dist/') 'build.yml missing eft-hq.exe copy'
Assert-True ($buildYml -match 'Copy-Item\s+LICENSE\s+dist/') 'build.yml missing LICENSE copy'
Assert-True ($buildYml -match 'dist/version\.txt') 'build.yml missing version.txt generation'
Assert-True ($buildYml -match '\$notes\s*=\s*if\s*\(\$subject\)\s*\{\s*"\$ver`n\$subject"\s*\}') 'build.yml release body contract changed'
Assert-True ($buildYml -match 'if \(\$names -contains ''eft-hq\.bat''\)') 'build.yml missing zip exclusion assertion for eft-hq.bat'
Write-Host 'PASS case 1: build.yml EXE-only packaging and release body contract'

# Case 2: help subcommand documents [tray], digest, and serve.
$helpRes = Invoke-ExeCapture -exe $exe -arguments @('help')
$helpText = ($helpRes.StdOut + "`n" + $helpRes.StdErr)
Assert-True ($helpRes.ExitCode -eq 0) "help exited $($helpRes.ExitCode): $helpText"
Assert-True ($helpText -match '\[tray\]') 'help output missing [tray]'
Assert-True ($helpText -match '\bdigest\b') 'help output missing digest'
Assert-True ($helpText -match '\bserve\b') 'help output missing serve'
Write-Host 'PASS case 2: help subcommand works and documents tray/digest/serve'

# Case 3: digest subcommand works against isolated temp logs + data dirs.
$tmpRoot = Join-Path ([IO.Path]::GetTempPath()) ('eft-hq-exe-only-' + [Guid]::NewGuid().ToString('N'))
$logsDir = Join-Path $tmpRoot 'Logs'
$sessionDir = Join-Path $logsDir 'log_2026.12.30_00-00-00_0.16.0.0.12345'
$dataDir = Join-Path $tmpRoot 'data'
$cfgPath = Join-Path $tmpRoot 'config.json'
$proc1 = $null
$proc2 = $null
try {
    New-Item -ItemType Directory -Force -Path $sessionDir, $dataDir | Out-Null
    Copy-Item -LiteralPath (Join-Path $repoRoot 'data\anchors.json') -Destination $dataDir -Force
    Copy-Item -LiteralPath (Join-Path $repoRoot 'data\season_overrides.json') -Destination $dataDir -Force
    Set-Content -LiteralPath (Join-Path $dataDir 'manual.json') -Value '{"quests":{}}' -Encoding ascii -NoNewline
    $emptyAppLog = Join-Path $sessionDir '2026.12.30_00-00-00_0.16.0.0.12345 application_000.log'
    Set-Content -LiteralPath $emptyAppLog -Value '' -Encoding ascii

    $digestRes = Invoke-ExeCapture -exe $exe -arguments @('digest', '--logs-dir', $logsDir, '--data-dir', $dataDir)
    $digestOut = ($digestRes.StdOut + "`n" + $digestRes.StdErr).Trim()
    Assert-True ($digestRes.ExitCode -eq 0) "digest exited $($digestRes.ExitCode): $digestOut"
    Assert-True ($digestOut -match 'digest ok:') "digest output missing 'digest ok:': $digestOut"
    Write-Host 'PASS case 3: digest subcommand works on isolated temp dir'

    # Case 4: serve subcommand + Settings API persistence in config.json.
    $port = Get-FreeTcpPort
    $initialCfg = @{
        logs_dir = $logsDir
        data_dir = $dataDir
        port     = $port
    } | ConvertTo-Json
    [IO.File]::WriteAllText($cfgPath, $initialCfg, [Text.UTF8Encoding]::new($false))

    $proc1 = Start-Process -FilePath $exe -ArgumentList @('serve', '--config', (Quote-Arg $cfgPath), '--port', "$port", '--data-dir', (Quote-Arg $dataDir), '--logs-dir', (Quote-Arg $logsDir)) -PassThru -WindowStyle Hidden
    $settings = Wait-ServerReady -port $port -proc $proc1
    Assert-True ($settings.port -eq $port) "GET /api/settings port mismatch: $($settings.port) != $port"
    Assert-True ($settings.maps_extracts_default -eq $true) 'maps_extracts_default should default to true (v2.28)'
    Assert-True ($settings.PSObject.Properties.Name -contains 'start_with_windows') 'missing start_with_windows'
    Assert-True ($settings.PSObject.Properties.Name -contains 'capture_enabled') 'missing capture_enabled'

    $snap = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/snapshot" -TimeoutSec 5
    Assert-True ($null -ne $snap.settings) 'snapshot missing settings object'
    Assert-True ($snap.settings.port -eq $port) 'snapshot.settings.port mismatch'
    Assert-True ($snap.settings.maps_extracts_default -eq $true) 'snapshot.settings.maps_extracts_default mismatch (v2.28 default)'
    Assert-True ($null -ne $snap.logs) 'snapshot missing logs object'

    $patched = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/settings" -Method Patch -ContentType 'application/json' -Body '{"maps_extracts_default":true}' -TimeoutSec 5
    Assert-True ($patched.maps_extracts_default -eq $true) 'PATCH /api/settings did not set maps_extracts_default=true'

    $cfgJson = Get-Content -LiteralPath $cfgPath -Raw | ConvertFrom-Json
    Assert-True ($cfgJson.maps_extracts_default -eq $true) 'config.json missing maps_extracts_default=true'
    Assert-True ($cfgJson.logs_dir -eq $logsDir) 'config.json lost logs_dir after PATCH /api/settings'

    # Capture endpoint check (does not mutate user autostart registry key).
    $cap = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/capture" -Method Patch -ContentType 'application/json' -Body '{"enabled":false}' -TimeoutSec 5
    Assert-True ($cap.enabled -eq $false) 'PATCH /api/capture did not set enabled=false'

    Stop-TestServer -proc $proc1 -port $port
    $proc1 = $null

    # Restart serve and verify maps_extracts_default persisted from config.json.
    $proc2 = Start-Process -FilePath $exe -ArgumentList @('serve', '--config', (Quote-Arg $cfgPath), '--port', "$port", '--data-dir', (Quote-Arg $dataDir), '--logs-dir', (Quote-Arg $logsDir)) -PassThru -WindowStyle Hidden
    $settingsAfter = Wait-ServerReady -port $port -proc $proc2
    Assert-True ($settingsAfter.maps_extracts_default -eq $true) 'maps_extracts_default did not persist across restart'
    Stop-TestServer -proc $proc2 -port $port
    $proc2 = $null
    Write-Host 'PASS case 4: serve, Settings API, and config.json persistence verified'

    # Case 5: EXE-only layout check (run from folder containing only eft-hq.exe + data + config.json, no eft-hq.bat).
    $soloDir = Join-Path $tmpRoot 'solo'
    $soloData = Join-Path $soloDir 'data'
    New-Item -ItemType Directory -Force -Path $soloData | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $soloDir 'eft-hq.exe') -Force
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $soloDir 'eft-hq.bat'))) 'solo dir must not contain eft-hq.bat'
    $soloHelp = Invoke-ExeCapture -exe (Join-Path $soloDir 'eft-hq.exe') -arguments @('help')
    Assert-True ($soloHelp.ExitCode -eq 0) "solo exe help exited $($soloHelp.ExitCode)"
    Write-Host 'PASS case 5: standalone exe runs without eft-hq.bat'
} finally {
    if ($proc1) { Stop-TestServer -proc $proc1 -port $port }
    if ($proc2) { Stop-TestServer -proc $proc2 -port $port }
    Remove-Item -LiteralPath $tmpRoot -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host 'ALL EXE-ONLY DISTRIBUTION TESTS PASSED'
