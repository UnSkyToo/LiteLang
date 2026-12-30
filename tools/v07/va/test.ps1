#requires -Version 7.0
# Isolated controls. The lab DLL hash is a local fixture, never a release approval.
[CmdletBinding()]
param(
    [string]$Kit = "$PSScriptRoot/../../../dist/lite-0.6.0-windows-x64.zip",
    [string]$VsSetupSha256 = '5dbcfa7914adbe2667c1f9a0c8adcaf92b4b7073587f86c465725b1d614f5751'
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$base = (Get-Item "$PSScriptRoot/../../..").FullName
$root = (New-Item -ItemType Directory -Path "$base/target/v07/VA/controls/$([DateTime]::UtcNow.Ticks)").FullName
$root
$work = (New-Item -ItemType Directory -Path "$root/受验 工程").FullName
$lab = (New-Item -ItemType Directory -Path "$root/controls").FullName
$prep = & "$base/bootstrap/prepare.ps1" -Kit $Kit -Destination "$root/c0" -Std "$base/std"
$source = "$work\main.lite"
$lock = "$work\lite.toolchain.lock"
Copy-Item -LiteralPath "$PSScriptRoot/control.lite" -Destination $source
Copy-Item -LiteralPath $prep.Lock -Destination $lock
$hash = @{
    $prep.Native = '65b4d4d68762fb3b725f04997d3386511bf11d1cb1889204aa9a2e83011f92d1'
    $source = (Get-FileHash -LiteralPath "$PSScriptRoot/control.lite").Hash
    $lock = 'c69b223c68569e80f45b28b8099dae7837dc8ba8841055f8a8828333e3b7eeab'
}
$build = @{
    Exe=$prep.Native; Cwd=$work; Log="$root/build"; Inputs=$hash; VsSetupSha256=$VsSetupSha256
    Vars=@{LITE_TOOLCHAIN=$prep.Toolchain; LIB=$prep.Lib}; RequireRead=@($source,$lock); BuildCount=1
    Argv='build main.lite --profile release --optimize speed --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2'.Split(' ')
}
$audit = "$PSScriptRoot/audit.ps1"
$result = & $audit @build | ConvertFrom-Json
$files = @(Get-ChildItem -LiteralPath $work -File -Recurse -Force -Filter program.exe)
if ($files.Count -ne 1 -or $files[0].FullName -ne $result.output -or
    (Get-FileHash -LiteralPath $files[0].FullName).Hash -ne $result.sha256.exe) { throw 'Wrong output' }
$exe = "$lab\control.exe"
Copy-Item -LiteralPath $files[0].FullName -Destination $exe
$approved = @{ $exe=$result.sha256.exe }
$ordinary = "$lab\cache.lite"
[IO.File]::WriteAllText($ordinary,'original')
$approved[$ordinary]=(Get-FileHash -LiteralPath $ordinary).Hash
$hidden = "$lab\innocent.exe"
Copy-Item -LiteralPath $prep.Native -Destination $hidden
[void](New-Item -ItemType Directory "$lab/cache")
$cases = [Collections.Generic.List[object]]::new()
function Test-Observation([string]$Name,[string]$Action,[string]$File,[string]$Reason,
                           [hashtable]$Pins=$approved,[string[]]$Need=@(),[int]$Expected=42,[string]$InputText='') {
    $log = "$root/$Name"
    $threw = $false
    try {
        $null = & $audit -Exe $exe -Argv $Action,$File,$lab -Cwd $lab -Log $log -Inputs $Pins -Expected $Expected -RequireRead $Need -InputText $InputText
    } catch { $threw = $true }
    $outcome = Get-Content -Raw -LiteralPath "$log/audit.json" | ConvertFrom-Json
    $cases.Add([ordered]@{name=$Name; expected=$Reason; actual=$outcome.status; difference=$outcome.difference})
    if ($Reason) {
        if (!$threw -or $outcome.code -ne 1 -or $outcome.status -ne 'rejected' -or
            !$outcome.difference.StartsWith($Reason)) { throw "Unexpected $Name. $($outcome.difference)" }
    } elseif ($threw -or $outcome.status -ne 'passed' -or $outcome.code -ne 0) {
        throw "Unexpected $Name. $($outcome.difference)"
    }
}
Test-Observation 'allowed' 'read' $ordinary '' -Need $ordinary
Test-Observation 'fresh' 'write' "$lab\new.obj" ''
Test-Observation 'input' 'stdin' '-' '' -InputText ('输入🙂' + [char]13 + [char]10)
$received = Get-Content -LiteralPath "$root/input/events.jsonl" | ConvertFrom-Json | Where-Object stdin
if (($received | Measure-Object result -Sum).Sum -ne 12) { throw 'Expected 12 original stdin bytes' }
# Same basename and bytes, or even a separate open of the real file, cannot
# impersonate the inherited stdin kernel object.
[IO.File]::WriteAllText("$lab\stdin",'original')
Test-Observation 'fake-stdin' 'read' "$lab\stdin" 'Pre-existing or unobserved input' -InputText 'original'
Test-Observation 'reopen' 'read' "$root\reopen\stdin" 'Unexpected stdin access' -InputText 'original'
foreach ($name in 'old.ll','new.obj','facts.json','sources.lite','bits.bin') {
    $path = "$lab\$name"
    if ($name -ne 'new.obj') { [IO.File]::WriteAllText($path,'original') }
    Test-Observation "stale-$name" 'read' $path "Pre-existing or unobserved input $path"
}
[IO.File]::WriteAllText("$lab\cache\old",'original')
Test-Observation 'read-cache' 'read' "$lab\cache\old" 'Cache access'
Test-Observation 'write-cache' 'write' "$lab\cache\new" 'Cache access'
Test-Observation 'renamed-child' 'launch' $hidden "Pre-existing or unobserved input $hidden"
# Permission to inspect a companion never grants permission to launch it.
$companion = $approved.Clone()
$companion[$prep.Native] = $hash[$prep.Native]
Test-Observation 'child' 'launch' $prep.Native 'Undeclared process' -Pins $companion
Test-Observation 'wrong-exit' 'read' $ordinary 'Unexpected exit' -Expected 0
Test-Observation 'missing' 'read' $ordinary 'Missing required reads' -Need $exe
$wrong = $approved.Clone()
$wrong[$exe] = '0'*64
Test-Observation 'substitute' 'read' $ordinary 'Digest mismatch' -Pins $wrong
$cases | ConvertTo-Json | Set-Content -LiteralPath "$root/controls.json"
"Passed build and $($cases.Count) process controls"

$check = "$PSScriptRoot/check.ps1"
$index = @{}
foreach ($case in 'build','allowed','fresh','input') {
    $index[$case] = (Get-FileHash -LiteralPath "$root/$case/audit.json").Hash
    $null = & $check -Log "$root/$case" -AuditSha256 $index[$case]
}
$index | ConvertTo-Json | Set-Content -LiteralPath "$root/index.json"
$tampered = @()
foreach ($case in 'missing','swapped','duplicate','output','digest','stdin') {
    $copy = (New-Item -ItemType Directory -Path "$root/change-$case").FullName
    foreach ($name in 'command.json','policy.json','stdin','stdout','stderr','events.jsonl','audit.json') {
        if ($case -eq 'missing' -and $name -eq 'stderr') { continue }
        Copy-Item -LiteralPath "$root/allowed/$name" -Destination $copy
    }
    $journal = "$copy/events.jsonl"
    $rows = [IO.File]::ReadAllLines($journal)
    $digest = $index.allowed
    $expected = 'Missing or altered evidence'
    switch ($case) {
        'digest' { $digest = $index.fresh; $expected = 'Unexpected audit digest' }
        'output' { [IO.File]::AppendAllText("$copy/stdout",'extra') }
        'stdin' {
            [IO.File]::AppendAllText("$copy/stdin",'extra')
            $record = Get-Content -Raw -LiteralPath "$copy/audit.json" | ConvertFrom-Json -AsHashtable
            $record.sha256.stdin = (Get-FileHash -LiteralPath "$copy/stdin").Hash.ToLowerInvariant()
            $record | ConvertTo-Json | Set-Content -LiteralPath "$copy/audit.json"
            $digest = (Get-FileHash -LiteralPath "$copy/audit.json").Hash
            $expected = 'Unexpected stdin digest'
        }
        'duplicate' { [IO.File]::AppendAllText($journal,$rows[-1] + [char]10) }
        'swapped' {
            $rows[1],$rows[2] = $rows[2],$rows[1]
            [IO.File]::WriteAllText($journal,($rows -join [char]10)+[char]10)
        }
    }
    if ($case -in 'swapped','duplicate') {
        # Recompute even the envelope to separately exercise the structural checks.
        $record = Get-Content -Raw -LiteralPath "$copy/audit.json" | ConvertFrom-Json -AsHashtable
        $record.sha256['events.jsonl'] = (Get-FileHash -LiteralPath $journal).Hash
        $record | ConvertTo-Json | Set-Content -LiteralPath "$copy/audit.json"
        $digest = (Get-FileHash -LiteralPath "$copy/audit.json").Hash
        $expected = 'Event order'
    }
    $difference = ''
    try { $null = & $check -Log $copy -AuditSha256 $digest }
    catch { $difference = $_.Exception.Message }
    if (!$difference.StartsWith($expected)) { throw "Evidence control $case. $difference" }
    $tampered += @{name=$case; expected=$expected; difference=$difference; auditSha256=$digest}
}
$tampered | ConvertTo-Json | Set-Content -LiteralPath "$root/evidence.json"
"Passed $($tampered.Count) evidence controls"
