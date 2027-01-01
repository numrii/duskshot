# Sums up duskshot-perf.log, the resource log `--trace` or the "Write performance logs"
# setting writes (see src/perf.rs). It is written beside duskshot.exe, or in the temp
# folder when that folder cannot be written.
#
#   scripts\perf-summary.ps1                  the log in this folder, else the temp folder
#   scripts\perf-summary.ps1 path\to\perf.log another one
#
# For each run of the tray or of `--trace-cycles`: memory and handles at its first and
# last sample. Growth that keeps going over many captures is a leak; a step up after the
# first capture or two that then stays flat is not. For the capture windows: how long
# each took from start until it was on screen, and its memory and GPU memory then. For
# captures started by a tray that logs timing marks: where the time went from the
# shortcut until the window was on screen.

param([string]$Path)

if (-not $Path) {
    $Path = @('duskshot-perf.log', (Join-Path $env:TEMP 'duskshot-perf.log')) | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $Path) { Write-Error "No duskshot-perf.log here or in the temp folder. Turn on Write performance logs, or run Duskshot with --trace, first."; exit 1 }
}
if (-not (Test-Path $Path)) { Write-Error "No log at $Path. Turn on Write performance logs, or run Duskshot with --trace, first."; exit 1 }
$all = Import-Csv $Path
# Timing marks (launch, spawned, created, main) have only a time; the rest are samples.
$marks = $all | Where-Object sample_us -eq '' | ForEach-Object { $_.time_ms = [double]$_.time_ms; $_ }
$rows = $all | Where-Object sample_us -ne '' | ForEach-Object {
    foreach ($n in 'time_ms','private_kb','working_set_kb','peak_working_set_kb','cpu_ms','handles',
                   'gdi_objects','user_objects','gpu_local_kb','gpu_shared_kb','sample_us') {
        $_.$n = [double]$_.$n
    }
    $_
}

function Median($values) {
    $s = @($values | Sort-Object)
    if ($s.Count -eq 0) { return $null }
    if ($s.Count % 2) { $s[[int][math]::Floor($s.Count / 2)] } else { ($s[$s.Count / 2 - 1] + $s[$s.Count / 2]) / 2 }
}

$mb = { param($kb) '{0:N1}' -f ($kb / 1024) }

'Long-running processes (tray, --trace-cycles): first sample -> last'
$rows | Where-Object role -in 'tray', 'cycles' | Group-Object pid | ForEach-Object {
    $first = $_.Group[0]; $last = $_.Group[-1]
    [pscustomobject]@{
        pid        = $_.Name
        role       = $first.role
        started    = [DateTimeOffset]::FromUnixTimeMilliseconds($first.time_ms).LocalDateTime
        samples    = $_.Count
        private_mb = "$(& $mb $first.private_kb) -> $(& $mb $last.private_kb)"
        handles    = "$($first.handles) -> $($last.handles)"
        gdi_user   = "$($first.gdi_objects)/$($first.user_objects) -> $($last.gdi_objects)/$($last.user_objects)"
        cpu_ms     = $last.cpu_ms
    }
} | Format-Table -AutoSize

$windows = $rows | Where-Object role -eq 'overlay' | Group-Object pid | ForEach-Object {
    $start = $_.Group | Where-Object event -eq 'start' | Select-Object -First 1
    $shown = $_.Group | Where-Object event -eq 'shown' | Select-Object -First 1
    if ($start -and $shown) {
        [pscustomobject]@{
            to_screen_ms  = $shown.time_ms - $start.time_ms
            private_mb    = $shown.private_kb / 1024
            peak_ws_mb    = ($_.Group | Measure-Object peak_working_set_kb -Maximum).Maximum / 1024
            gpu_local_mb  = $shown.gpu_local_kb / 1024
            gpu_shared_mb = $shown.gpu_shared_kb / 1024
        }
    }
}
"Capture windows: $(@($windows).Count) (medians)"
if ($windows) {
    [pscustomobject]@{
        to_screen_ms  = Median ($windows.to_screen_ms)
        private_mb    = '{0:N1}' -f (Median ($windows.private_mb))
        peak_ws_mb    = '{0:N1}' -f (Median ($windows.peak_ws_mb))
        gpu_local_mb  = '{0:N1}' -f (Median ($windows.gpu_local_mb))
        gpu_shared_mb = '{0:N1}' -f (Median ($windows.gpu_shared_mb))
    } | Format-Table -AutoSize
}

"Cost of sampling: median $(Median ($rows.sample_us)) us, max $(($rows | Measure-Object sample_us -Maximum).Maximum) us per sample"

# Launches the tray timed, split at the points both processes log on the same clock:
#   to_created  shortcut -> Windows created the process
#   in_spawn    created -> CreateProcess returned to the tray (antivirus checks of new processes)
#   to_main     created -> the program's own code started (loading the exe and its libraries)
#   to_start    main -> the capture began
#   to_shown    start -> the window was on screen
# A process started ahead of time by "Keep a capture ready" (warm) was usually created long
# before the shortcut, so it has no to_created, in_spawn or to_main; instead:
#   to_go       shortcut -> the waiting process got the request (more than a few ms
#               means it was still starting up when the shortcut came)
#   to_start    go -> the capture began
# Process ids are reused and the log is never trimmed, so each launch takes the first
# row of its process at or after its own time (less a little: Windows stamps a new
# process's creation time with a coarser clock than ours).
# Rows are looked up by process and event, so a long log stays quick to sum up.
$byKey = @{}
foreach ($r in @($marks) + @($rows)) {
    $key = "$($r.pid)|$($r.event)"
    if (-not $byKey.ContainsKey($key)) { $byKey[$key] = [System.Collections.Generic.List[object]]::new() }
    $byKey[$key].Add($r)
}
foreach ($k in @($byKey.Keys)) { $byKey[$k] = @($byKey[$k] | Sort-Object time_ms) }
$after = {
    param($id, $event, $from)
    $byKey["$id|$event"] | Where-Object { $_.time_ms -ge $from - 50 } | Select-Object -First 1
}
$launches = $marks | Where-Object { $_.role -in 'tray', 'cycles' -and $_.event -like 'launch *' } | ForEach-Object {
    $child = ($_.event -split ' ')[1]
    $from = $_.time_ms
    $spawned = & $after $_.pid "spawned $child" $from
    $created = & $after $child 'created' $from
    $main = & $after $child 'main' $from
    $go = & $after $child 'go' $from
    $start = & $after $child 'start' $from
    $shown = & $after $child 'shown' $from
    $gap = { param($a, $b) if ($a -and $b) { $b.time_ms - $a.time_ms } }
    # The tray logs `spawned` only for a process it started for this launch, so a
    # launch without one went to a waiting process, even one still starting up then.
    $warm = [bool]$go -and -not $spawned
    if ($warm) { $created = $null; $main = $null; $began = $go } else { $go = $null; $began = $main }
    [pscustomobject]@{
        when       = [DateTimeOffset]::FromUnixTimeMilliseconds($_.time_ms).LocalDateTime
        pid        = $child
        warm       = ('', 'yes')[$warm]
        to_created = & $gap $_ $created
        in_spawn   = & $gap $created $spawned
        to_main    = & $gap $created $main
        to_go      = & $gap $_ $go
        to_start   = & $gap $began $start
        to_shown   = & $gap $start $shown
        total_ms   = & $gap $_ $shown
    }
}
if ($launches) {
    "Launches timed by the tray: $(@($launches).Count) (ms)"
    $launches | Format-Table -AutoSize
}
$failed = $marks | Where-Object event -eq 'launch failed'
foreach ($f in $failed) {
    $gave_up = & $after $f.pid 'spawn failed' $f.time_ms
    "Launch failed at $([DateTimeOffset]::FromUnixTimeMilliseconds($f.time_ms).LocalDateTime), after $(if ($gave_up) { $gave_up.time_ms - $f.time_ms } else { '?' }) ms"
}
