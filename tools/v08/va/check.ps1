#requires -Version 7.2
# Validate a saved VA run against the digest held by an independent index.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Log,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$AuditSha256
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$folder = (Get-Item -LiteralPath $Log).FullName
$record = "$folder/audit.json"
if ((Get-FileHash -LiteralPath $record).Hash -ne $AuditSha256) { throw 'Unexpected audit digest' }
$summary = Get-Content -LiteralPath $record -Raw | ConvertFrom-Json -AsHashtable
if ($summary.format -ne 1 -or $summary.code -ne 0 -or $summary.status -cne 'passed' -or
    $null -ne $summary.difference -or $summary.starts -lt 1 -or $summary.events -lt 2) {
    throw 'No successful VA audit'
}
foreach ($name in 'command.json','policy.json','stdin','stdout','stderr','events.jsonl') {
    if (!(Test-Path -LiteralPath "$folder/$name" -PathType Leaf) -or
        (Get-FileHash -LiteralPath "$folder/$name").Hash -ne $summary.sha256[$name]) {
        throw "Missing or altered evidence $name"
    }
}
$command = Get-Content -LiteralPath "$folder/command.json" -Raw | ConvertFrom-Json -AsHashtable
$policy = Get-Content -LiteralPath "$folder/policy.json" -Raw | ConvertFrom-Json -AsHashtable
if ($command.observer -cne 'VA-2' -or !$command.sha256 -or
    $policy.inputs[$command.program] -ne $command.sha256 -or $command.exit -ne $command.expected) {
    throw 'Unexpected command identity or exit'
}
if ($policy.builds -gt 0 -and (!$policy.tools.Count -or $command.argv[0] -cne 'build' -or
    $command.argv -cnotcontains '--locked' -or $command.argv -cnotcontains '--no-cache')) {
    throw 'Unverified build policy'
}
if ($command.stdinSha256 -cne $summary.sha256.stdin) { throw 'Unexpected stdin digest' }
$needed = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($path in $policy.requireRead) { [void]$needed.Add([IO.Path]::GetFullPath($path)) }
$pipeline = @{}
if ($policy.builds -gt 0) {
    $approvedTools = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($path in $policy.tools.Keys) { [void]$approvedTools.Add($path) }
    foreach ($name in 'opt.exe','llc.exe','lld-link.exe') {
        $file = [IO.Path]::GetFullPath((Join-Path $command.env.LITE_TOOLCHAIN "bin/$name"))
        if (!$approvedTools.Contains($file)) { throw "Missing tool approval $file" }
        $pipeline[$file] = 0
    }
    foreach ($path in $policy.inputs.Keys) {
        if ([IO.Path]::GetFileName($path) -in 'lite.toolchain.lock','native.exe','lite.exe') {
            [void]$needed.Add($path)
        }
    }
}
$live = @{}
$driver = $null
$inputId = $null
$parallel = $policy.jobs -eq 2
$helper = $null
$workers = @{}
$created = @{}
$received = @{}
$events = 0
$starts = 0
$previous = 0
foreach ($line in [IO.File]::ReadLines("$folder/events.jsonl")) {
    $e = $line | ConvertFrom-Json -AsHashtable
    $events++
    if ($events -ne $e.seq -or $previous -gt $e.ticks) { throw "Event order at $events" }
    $previous = $e.ticks
    $id = [int]$e.pid
    if ($parallel) {
        if ($e.kind -ceq 'start' -and (Split-Path -Leaf $e.path) -eq 'lite-jobs.exe') {
            if ($helper -or $e.parent -ne $driver) { throw "Wrong scheduler at $events" }
            $helper = $id
        } elseif ($e.kind -ceq 'start' -and $helper -and $e.parent -eq $helper -and $e.path -eq $command.program) {
            $workers.Add([int]$e.argv[3],$id)
        } elseif ($e.kind -ceq 'open' -and $e.result -eq 2 -and !$e.directory) {
            # The driver stages task-N.json under a random name before renaming.
            $created[$e.fileId] = $id
        }
        if ($id -eq $helper -and $e.kind -cin 'open','read') {
            if (($e.access -band 0x500d0116) -or (!$e.directory -and
                !(Split-Path -Leaf $e.path).Equals('lite-jobs.exe',[StringComparison]::OrdinalIgnoreCase) -and
                !$e.path.StartsWith($command.env.SystemRoot+'\',[StringComparison]::OrdinalIgnoreCase))) {
                throw "Unexpected scheduler file access at $events"
            }
        }
        if ($id -eq $driver -and $e.kind -ceq 'read' -and $e.result -gt 0 -and
            $e.path -match '\\task-([0-9]+)\.json$') {
            $index = [int]$Matches[1]
            if (!$workers.ContainsKey($index) -or $created[$e.fileId] -ne $workers[$index] -or
                ($received.ContainsKey($index) -and $received[$index] -cne $e.fileId)) {
                throw "Wrong worker handoff at $events"
            }
            $received[$index] = $e.fileId
        }
    }
    if ($e.kind -ceq 'start') {
        if ($starts -eq 0) {
            if ($e.path -ne $command.program -or $events -ne 1) { throw 'Wrong first process' }
            $driver = $id
        } elseif (!$live.ContainsKey([int]$e.parent)) {
            throw "Unknown parent at $events"
        } elseif ($pipeline.ContainsKey($e.path)) {
            $pipeline[$e.path]++
        } elseif ($e.path -ne (Join-Path $command.env.SystemRoot 'System32/conhost.exe') -and
                  !($parallel -and ($id -eq $helper -or $workers.ContainsValue($id)))) {
            throw "Unexpected child at $events"
        }
        $live.Add($id,$(if ($starts -eq 0) { $command.expected } else { 0 }))
        $starts++
    } elseif (!$live.ContainsKey($id)) {
        throw "Unexpected process at $events"
    } elseif ($e.kind -ceq 'exit') {
        if ($live[$id] -ne $e.result) { throw "Wrong exit at $events" }
        $live.Remove($id)
    } elseif ($e.kind -cnotin 'open','read','image','exception') { throw "Unknown event at $events" }
    if ($e.kind -ceq 'read' -and $e.result -gt 0 -and ($id -eq $driver -or $workers.ContainsValue($id))) {
        [void]$needed.Remove($e.path)
    }
    if ($e.ContainsKey('stdin') -and $e.stdin) {
        if ($e.kind -cne 'read' -or $id -ne $driver -or !$e.fileId -or
            ($inputId -and $e.fileId -cne $inputId) -or
            $e.path -ne (Join-Path (Split-Path -Parent $command.env.TMP) 'stdin')) {
            throw "Wrong stdin identity at $events"
        }
        $inputId = $e.fileId
    }
}
if ($live.Count -or $starts -ne $summary.starts -or $events -ne $summary.events) {
    throw 'Incomplete event stream'
}
if ($needed.Count) { throw "Missing required reads $($needed -join ', ')" }
foreach ($path in $pipeline.Keys) {
    if ($pipeline[$path] -ne $policy.builds) { throw "Wrong tool count $path" }
}
if ($parallel -and (!$helper -or $workers.Count -ne $policy.builds -or $received.Count -ne $policy.builds)) {
    throw 'Incomplete parallel worker handoffs'
}
$summary
