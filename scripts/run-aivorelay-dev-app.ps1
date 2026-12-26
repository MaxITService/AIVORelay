# Cargo calls this only after compilation succeeds, before the app is started.
param([string]$Executable)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\aivorelay-dev-restart.ps1"
$sessionDir = $env:AIVORELAY_DEV_SESSION_DIR
if (-not $sessionDir -or -not (Test-Path -LiteralPath $sessionDir -PathType Container)) {
    throw 'The AivoRelay dev session has ended; refusing to launch an orphan app.'
}

$requestPath = Join-Path $sessionDir "request-$PID.json"
$replyPath = Join-Path $sessionDir "ready-$PID"
$request = @{ ExecutablePath = [IO.Path]::GetFullPath($Executable) }
$temporaryPath = "$requestPath.tmp"
[IO.File]::WriteAllText($temporaryPath, ($request | ConvertTo-Json -Compress))
[IO.File]::Move($temporaryPath, $requestPath)

$deadline = [DateTime]::UtcNow.AddSeconds(30)
while (-not (Test-Path -LiteralPath $replyPath)) {
    if (-not (Test-Path -LiteralPath $sessionDir) -or [DateTime]::UtcNow -ge $deadline) {
        throw 'Timed out waiting for the production-to-dev handoff; app was not started.'
    }
    Start-Sleep -Milliseconds 50
}

$startInfo = [Diagnostics.ProcessStartInfo]::new($Executable)
$startInfo.UseShellExecute = $false
foreach ($argument in $args) { $startInfo.ArgumentList.Add($argument) }
if (-not (Test-Path -LiteralPath $sessionDir) -or (Test-Path -LiteralPath (Join-Path $sessionDir 'stopping'))) {
    throw 'The dev session is stopping; app was not started.'
}
$app = [Diagnostics.Process]::Start($startInfo)
try {
    $appRecordPath = Join-Path $sessionDir "app-$PID.json"
    while ($true) {
        $appRecord = @{ ProcessId = $app.Id; StartTimeTicks = $app.StartTime.ToUniversalTime().Ticks }
        [IO.File]::WriteAllText("$appRecordPath.tmp", ($appRecord | ConvertTo-Json -Compress))
        [IO.File]::Move("$appRecordPath.tmp", $appRecordPath, $true)
        if (Test-Path -LiteralPath (Join-Path $sessionDir 'stopping')) { exit 0 }
        Write-Host "[AivoRelay] DEV ACTIVE: tracking app PID $($app.Id)." -ForegroundColor Green
        $app.WaitForExit()
        if ($app.ExitCode -ne 0) { break }

        # Tauri spawns its replacement before exiting. Keep Cargo (and Vite)
        # alive across these restarts, including a return from speech-only mode.
        $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($app.Id) AND Name = 'aivorelay.exe'")
        $nextId = Find-AivoRelayDevReplacement $app $request.ExecutablePath $children
        if (-not $nextId) { break }
        $next = Get-Process -Id $nextId -ErrorAction SilentlyContinue
        if (-not $next) { break }
        try {
            $null = $next.Handle
            if (-not (Test-AivoRelayDevReplacement $app $request.ExecutablePath $next)) { break }
            $app.Dispose()
            $app = $next
        }
        finally {
            if ($app -ne $next) { $next.Dispose() }
        }
    }
    exit $app.ExitCode
}
finally {
    if (-not $app.HasExited) { $app.Kill($true) }
    $app.Dispose()
}
