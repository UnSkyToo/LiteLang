#requires -Version 7.4
# Exercise a trusted, local SDK. Do not accept executable paths from a project.
param([Parameter(Mandatory)][string]$Stage,
      [Parameter(Mandatory)][string]$StageHash,
      [Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
Set-StrictMode -Version Latest
$stageRoot = (Get-Item -LiteralPath $Stage).FullName
$manifest = "$stageRoot/record.json"
if ((Get-FileHash -LiteralPath $manifest).Hash -ne $StageHash) { throw 'unapproved receipt' }
$record = Get-Content -LiteralPath $manifest -Raw | ConvertFrom-Json -AsHashtable -Depth 70
if (!$record.audit -or $record.status -cne 'complete') { throw 'incomplete stage' }
$install = "$stageRoot/install"
foreach ($member in $record.install.Keys) {
    if ((Get-FileHash -LiteralPath "$install/$member").Hash -ne $record.install[$member]) {
        throw "changed installation: $member"
    }
}
$dir = (New-Item -ItemType Directory -Path $Destination).FullName
$root = (Get-Item -LiteralPath "$PSScriptRoot/../..").FullName
$lite = "$install/lite.exe"
$summary = [ordered]@{stage=$StageHash; status='incomplete'; lengths=@()}
function New-ProbeRoot([int]$Length) {
    $name = "$dir\probe $Length 中文 𠀀 "
    while ($Length - $name.Length -gt 120) { $name += ('d' * 95) + '\' }
    if ($name.Length -gt $Length) { throw 'choose a shorter destination' }
    $name += 'a' * ($Length - $name.Length)
    return (New-Item -ItemType Directory -Path $name).FullName
}
Copy-Item -LiteralPath "$PSScriptRoot/launch.lite" -Destination "$dir/main.lite"
if ((Get-FileHash "$stageRoot/child.lock").Hash -ne $record.childLock) { throw 'wrong lock' }
Copy-Item -LiteralPath "$stageRoot/child.lock" -Destination "$dir/lite.toolchain.lock"
Push-Location -LiteralPath $dir
try {
    & $lite build main.lite --profile dev --no-cache --no-gc --reproducible --linker lld --locked --json --json-version 2 1> build.json 2> build.err
    $report = Get-Content -Raw build.json | ConvertFrom-Json -Depth 60
    if ($LASTEXITCODE -ne 0 -or !$report.ok -or $report.publication -cne 'published' -or
        (Get-Item build.err).Length -or $report.output -cne $report.artifacts.exe -or
        !$report.output.StartsWith("$dir\.lite\",[StringComparison]::Ordinal) -or
        (Get-FileHash -LiteralPath $report.output).Hash -ne $report.sha256.exe) {
        throw 'unverified launch probe'
    }
    foreach ($n in 259,260,261,300,510) {
        $child = (New-ProbeRoot ($n - 10)) + '\child.exe'
        if ($child.Length -ne $n) { throw 'incorrect path geometry' }
        [IO.File]::Copy($report.output,$child)
        if ((Get-FileHash -LiteralPath $child).Hash -ne $report.sha256.exe) { throw 'wrong child' }
        & $report.output $child 1> "$n.out" 2> "$n.err"
        if ($LASTEXITCODE -ne 0 -or (Get-Item "$n.out").Length -or (Get-Item "$n.err").Length) {
            throw "sync or async failed at $n UTF-16 units"
        }
        $summary.lengths += $n
    }
    # A long root is still a valid location for a read-only test listing.
    $cwd = New-ProbeRoot 115
    Push-Location -LiteralPath $cwd
    try {
        $project = "$root/tests/v08/unit/lite.toml"
        & $lite test --project $project --list --json 1> list.json 2> list.err
        if ($LASTEXITCODE -ne 0 -or (Get-Item list.err).Length) { throw 'long listing' }
        & $lite test --project $project --exact probe/data/Once --jobs 1 --json 1> test.json 2> test.err
        if ($LASTEXITCODE -ne 0 -or (Get-Item test.err).Length) { throw 'long test execution' }
    } finally {
        Pop-Location
    }
    $summary.status = 'complete'
} catch {
    $summary.firstDifference = $_.Exception.Message
    throw
} finally {
    Pop-Location
    [IO.File]::WriteAllText("$dir/summary.json",($summary | ConvertTo-Json))
}
