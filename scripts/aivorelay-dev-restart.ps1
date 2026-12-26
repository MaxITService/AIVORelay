function Find-AivoRelayDevReplacement {
    param($Previous, [string]$Executable, [object[]]$Children)

    if ($Previous.ExitCode -ne 0) { return }
    $matchesFound = @($Children | Where-Object {
        $_.ParentProcessId -eq $Previous.Id -and $_.ExecutablePath -eq $Executable -and
        $_.CommandLine -and $_.CommandLine -notmatch '--transcribe-worker'
    })
    if ($matchesFound.Count -eq 1) { return $matchesFound[0].ProcessId }
}

function Test-AivoRelayDevReplacement {
    param($Previous, [string]$Executable, $Candidate)

    # Recheck the live handle after the CIM lookup in case the PID was reused.
    return !$Candidate.HasExited -and $Candidate.Path -eq $Executable -and
        $Candidate.StartTime -ge $Previous.StartTime -and $Candidate.StartTime -le $Previous.ExitTime
}
