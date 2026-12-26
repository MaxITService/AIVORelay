$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. "$PSScriptRoot\aivorelay-dev-restart.ps1"

# Synthetic process records only. Never inspect or stop the user's dev session.
$exe = 'Q:\dev build\aivorelay.exe'
$previous = @{ Id = 10; ExitCode = 0; StartTime = 100; ExitTime = 200 }
$child = @{ ParentProcessId = 10; ProcessId = 11; ExecutablePath = $exe; CommandLine = '"Q:\dev build\aivorelay.exe"' }
$worker = $child.Clone()
$worker.ProcessId = 12
$worker.CommandLine += ' --transcribe-worker'
if ((Find-AivoRelayDevReplacement $previous $exe @($worker, $child)) -ne 11) { throw 'Missed Tauri restart' }
if (Find-AivoRelayDevReplacement $previous $exe @($worker)) { throw 'Followed transcription worker' }
if (Find-AivoRelayDevReplacement $previous $exe @()) { throw 'Followed normal exit' }
$other = $child.Clone()
$other.ProcessId = 13
if (Find-AivoRelayDevReplacement $previous $exe @($child, $other)) { throw 'Ambiguous restart' }
$other.ParentProcessId = 99
if (Find-AivoRelayDevReplacement $previous $exe @($other)) { throw 'Followed unrelated process' }
$previous.ExitCode = 1
if (Find-AivoRelayDevReplacement $previous $exe @($child)) { throw 'Masked failed exit' }

$candidate = @{ HasExited = $false; Path = $exe; StartTime = 199 }
if (-not (Test-AivoRelayDevReplacement $previous $exe $candidate)) { throw 'Rejected live replacement' }
foreach ($change in @(@{ StartTime = 201 }, @{ StartTime = 99 }, @{ HasExited = $true }, @{ Path = 'C:\other.exe' })) {
    $invalid = $candidate.Clone()
    foreach ($key in $change.Keys) { $invalid[$key] = $change[$key] }
    if (Test-AivoRelayDevReplacement $previous $exe $invalid) { throw "Accepted invalid replacement: $key" }
}
