param(
    [string]$Exe = 'dist\FiB.exe',
    [int]$SettleSec = 14
)

$ErrorActionPreference = 'Stop'
$ExePath = (Resolve-Path $Exe).Path

$sites = @(
    @{ Name = 'Google';         Url = 'https://www.google.com/' },
    @{ Name = 'Wikipedia';      Url = 'https://en.wikipedia.org/wiki/Rust_(programming_language)' },
    @{ Name = 'GitHub';         Url = 'https://github.com/' },
    @{ Name = 'Reddit';         Url = 'https://www.reddit.com/' },
    @{ Name = 'YouTube Home';   Url = 'https://www.youtube.com/' },
    @{ Name = 'YouTube Watch';  Url = 'https://www.youtube.com/watch?v=aqz-KE-bpKQ' }
)

function Get-TreePids([int]$rootPid) {
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, CommandLine
    $set = [System.Collections.Generic.HashSet[int]]::new()
    [void]$set.Add($rootPid)
    $changed = $true
    while ($changed) {
        $changed = $false
        foreach ($p in $all) {
            if ($set.Contains([int]$p.ParentProcessId) -and -not $set.Contains([int]$p.ProcessId)) {
                [void]$set.Add([int]$p.ProcessId)
                $changed = $true
            }
        }
    }
    $all | Where-Object { $set.Contains([int]$_.ProcessId) }
}

function Sample-TreeMb([int]$rootPid) {
    $procs = @(Get-TreePids $rootPid)
    $pids = @($procs | ForEach-Object { [int]$_.ProcessId })
    $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process |
        Where-Object { $pids -contains [int]$_.IDProcess }
    $byPid = @{}
    foreach ($pf in $perf) { $byPid[[int]$pf.IDProcess] = [double]$pf.WorkingSetPrivate / 1MB }

    $total = 0.0
    $parts = @()
    foreach ($p in $procs) {
        $mb = if ($byPid.ContainsKey([int]$p.ProcessId)) { $byPid[[int]$p.ProcessId] } else { 0.0 }
        $total += $mb
        $role = if ($p.Name -notlike 'msedgewebview2*') { 'app' }
            elseif ($p.CommandLine -match '--type=gpu-process') { 'gpu' }
            elseif ($p.CommandLine -match '--type=renderer') { 'renderer' }
            elseif ($p.CommandLine -match '--type=utility') { 'utility' }
            elseif ($p.CommandLine -match '--type=crashpad') { 'crashpad' }
            else { 'browser' }
        $parts += [pscustomobject]@{ Role = $role; MB = [math]::Round($mb, 1) }
    }
    [pscustomobject]@{
        TotalMB = [math]::Round($total, 1)
        Count   = $procs.Count
        Detail  = (($parts | Sort-Object MB -Descending | ForEach-Object { "$($_.Role)=$($_.MB)" }) -join ', ')
    }
}

Write-Host "Benchmarking $ExePath (settle ${SettleSec}s, Task Manager Private Working Set)..."
Write-Host ("{0,-15} {1,8} {2,6}  {3}" -f "Site", "TotalMB", "Procs", "Breakdown (MB)")
Write-Host ("-" * 90)

foreach ($s in $sites) {
    $dataDir = Join-Path $env:TEMP ("fib-bench-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
    New-Item -ItemType Directory -Force -Path $dataDir | Out-Null
    $env:NEA_DATA_DIR = $dataDir
    $proc = Start-Process -FilePath $ExePath -ArgumentList $s.Url -PassThru
    try {
        Start-Sleep -Seconds $SettleSec
        $m = Sample-TreeMb $proc.Id
        Write-Host ("{0,-15} {1,7}M {2,6}  {3}" -f $s.Name, $m.TotalMB, $m.Count, $m.Detail)
    } finally {
        $tree = @(Get-TreePids $proc.Id)
        foreach ($p in $tree) { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue }
        Start-Sleep -Milliseconds 400
        Remove-Item $dataDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
