param(
    [Parameter(Mandatory = $true)][int]$ProcessId,
    [ValidateRange(1, 168)][int]$Hours = 24,
    [ValidateRange(5, 3600)][int]$IntervalSeconds = 60,
    [string]$OutputPath = ".\console-observation.csv"
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $OutputPath) { throw "Output already exists: $OutputPath" }
$first = Get-Process -Id $ProcessId
if ($first.ProcessName -ne 'fag-console') { throw "Expected fag-console, found $($first.ProcessName)" }
$startTime = $first.StartTime
$deadline = [DateTime]::UtcNow.AddHours($Hours)
$clock = [System.Diagnostics.Stopwatch]::StartNew()
$lastElapsed = $null
$lastCpu = $null
while ([DateTime]::UtcNow -lt $deadline) {
    $p = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if (-not $p -or $p.StartTime -ne $startTime) {
        Write-Warning 'Console exited or PID was reused; observation stopped.'
        break
    }
    $elapsed = $clock.Elapsed.TotalSeconds
    $cpu = $null
    if ($null -ne $lastCpu -and $elapsed -gt $lastElapsed) {
        $cpu = [Math]::Round(100 * ($p.CPU - $lastCpu) / ($elapsed - $lastElapsed) / [Environment]::ProcessorCount, 3)
    }
    $tcp = $null
    try {
        $tcp = @(Get-NetTCPConnection -OwningProcess $ProcessId -ErrorAction Stop).Count
    } catch { }
    [pscustomobject]@{
        Utc = [DateTime]::UtcNow.ToString('o')
        ProcessId = $ProcessId
        CpuPercent = $cpu
        PrivateMiB = [Math]::Round($p.PrivateMemorySize64 / 1MB, 2)
        WorkingSetMiB = [Math]::Round($p.WorkingSet64 / 1MB, 2)
        Threads = $p.Threads.Count
        Handles = $p.HandleCount
        TcpConnections = $tcp
    } | Export-Csv -LiteralPath $OutputPath -NoTypeInformation -Append
    $lastElapsed = $elapsed
    $lastCpu = $p.CPU
    Start-Sleep -Seconds $IntervalSeconds
}
