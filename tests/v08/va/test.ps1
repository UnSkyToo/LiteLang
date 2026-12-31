#requires -Version 7.2
# Only use a verified v0.7.0 SDK. The fixture never enters a candidate tree.
[CmdletBinding()]
param([string]$Kit = "$PSScriptRoot/../../../target/v08/BOOT/recover/01/C0")
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$base = (Get-Item "$PSScriptRoot/../../..").FullName
$root = (New-Item -ItemType Directory -Path "$base/target/v08/VA/controls/$([DateTime]::UtcNow.Ticks)").FullName
$root
$observer = "$base/tools/v08/va"
$audit = "$observer/audit.ps1"
$check = "$observer/check.ps1"
$work = (New-Item -ItemType Directory -Path "$root/受验 工程").FullName
$lab = (New-Item -ItemType Directory -Path "$root/controls").FullName
$kit = (Get-Item -LiteralPath $Kit).FullName
$inventory = "$kit/SHA256SUMS"
$initial = "$base/bootstrap/L0-v08.txt"
$inventoryHash = '572dc2bf18583291176f7e16857a075878e0d182e3b7d4915c7df4cc5e906172'
$lockHash = '2e680c7ec581b542ffc9d68ba903ed3cea4ee2d7c80cdfe31de6f732ada8a1d6'
if ((Get-FileHash -LiteralPath $inventory).Hash -ne $inventoryHash -or
    (Get-FileHash -LiteralPath $initial).Hash -ne $lockHash) { throw 'Unexpected C0 inventory or L0' }
$chain = "$kit\toolchain"
$native = "$kit\native.exe"
$lite = "$kit\lite.exe"
$legacy = "$chain\bin\lite-legacy.exe"
$platform = @{}
foreach ($line in [IO.File]::ReadAllLines($inventory)) {
    $sha,$name = $line.Split('  ',2,[StringSplitOptions]::None)
    if ($name.StartsWith('toolchain/')) { $platform.Add([IO.Path]::GetFullPath("$kit/$name"),$sha) }
}
$fields = ConvertFrom-StringData ([IO.File]::ReadAllText($initial))
$pf = [Environment]::GetFolderPath('ProgramFilesX86')
$sdk = "$pf\Windows Kits\10\Lib\10.0.26100.0"
$lib = "$pf\Microsoft Visual Studio\18\BuildTools\VC\Tools\MSVC\14.52.37025\lib\x64;$sdk\ucrt\x64;$sdk\um\x64"
foreach ($key in $fields.Keys) {
    if (!$key.StartsWith('lib.')) { continue }
    $path = $lib.Split(';') | ForEach-Object { Join-Path $_ $key.Substring(4) } |
        Where-Object { [IO.File]::Exists($_) } | Select-Object -First 1
    if (!$path) { throw "Missing $key" }
    $platform.Add($path,$fields[$key])
}
$source = "$work\main.lite"
$lock = "$work\lite.toolchain.lock"
Copy-Item -LiteralPath "$base/tools/v07/va/control.lite" -Destination $source
Copy-Item -LiteralPath $initial -Destination $lock
$hash = @{
    $native=$fields.native; $lite=$fields.lite; $lock=$lockHash
    $source='9e3d4a8c75351f450caf6ea44703ada241077496b45ba5f9be1ba93bc5a41b29'
}
$build = @{
    Exe=$native; Cwd=$work; Log="$root/build"; Inputs=$hash; PlatformInputs=$platform
    VsSetupSha256='5dbcfa7914adbe2667c1f9a0c8adcaf92b4b7073587f86c465725b1d614f5751'
    Vars=@{LITE_TOOLCHAIN=$chain; LIB=$lib}; RequireRead=@($source,$lock); BuildCount=1
    Argv='build main.lite --profile release --optimize speed --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2'.Split(' ')
}
$identity = [ordered]@{
    c0Inventory=$inventoryHash; l0=$lockHash; native=$fields.native; lite=$fields.lite
    trace=(Get-FileHash "$base/tools/v07/va/Trace.cs").Hash
    audit=(Get-FileHash $audit).Hash; policy=(Get-FileHash "$observer/Policy.cs").Hash
    client=(Get-FileHash "$PSScriptRoot/client.lite").Hash
    check=(Get-FileHash $check).Hash; controls=(Get-FileHash $PSCommandPath).Hash
    powershell=$PSVersionTable.PSVersion.ToString()
    replay='pwsh -NoProfile -File tests/v08/va/test.ps1 -Kit "' + $kit + '"'
}
$identity | ConvertTo-Json | Set-Content -LiteralPath "$root/replay.json"
$result = & $audit @build | ConvertFrom-Json
$files = @(Get-ChildItem -LiteralPath $work -File -Recurse -Force -Filter program.exe)
if ($files.Count -ne 1 -or $files[0].FullName -ne $result.output -or
    (Get-FileHash -LiteralPath $files[0].FullName).Hash -ne $result.sha256.exe) { throw 'Wrong output' }

# Exercise the full driver's project path and run its product with no access
# to the platform dictionary. This is a C0 compatibility control, not C1.
$client = (New-Item -ItemType Directory -Path "$root/client").FullName
[void](New-Item -ItemType Directory -Path "$client/src/example")
$manifest = "$client/lite.toml"
$entry = "$client/src/example/main.lite"
$clientLock = "$client/lite.toolchain.lock"
[IO.File]::WriteAllLines($manifest,@('[project]','name = "client"','source = "src"','[targets]','example = "example"'))
Copy-Item -LiteralPath "$PSScriptRoot/client.lite" -Destination $entry
Copy-Item -LiteralPath $initial -Destination $clientLock
$full = $build.Clone()
$full.Exe = $lite
$full.Cwd = $root
$full.Log = "$root/full"
$full.Inputs = @{$lite=$fields.lite; $native=$fields.native; $clientLock=$lockHash
                 $manifest=(Get-FileHash $manifest).Hash; $entry=$identity.client}
$full.RequireRead = @($entry,$manifest,$clientLock)
$full.Argv = @('build','--project','client/lite.toml','--all-targets','--jobs','1') + $build.Argv[2..($build.Argv.Length-1)]
$product = (& $audit @full | ConvertFrom-Json).outputs[0]
if ($product.target -cne 'example' -or !$product.output.StartsWith("$client\") -or
    (Get-FileHash -LiteralPath $product.output).Hash -ne $product.sha256.exe) { throw 'Wrong client output' }
$clientInputs = @{}
$clientInputs[$product.output] = $product.sha256.exe
$stdout = & $audit -Exe $product.output -Inputs $clientInputs -Cwd $client -Log "$root/run" -Expected 42
if ($stdout.Length) { throw 'Unexpected client stdout' }

$exe = "$lab\control.exe"
Copy-Item -LiteralPath $files[0].FullName -Destination $exe
$approved = @{ $exe=$result.sha256.exe }
$ordinary = "$lab\cache.lite"
[IO.File]::WriteAllText($ordinary,'original')
$approved[$ordinary]=(Get-FileHash -LiteralPath $ordinary).Hash
$hidden = "$lab\innocent.exe"
Copy-Item -LiteralPath $native -Destination $hidden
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
$companion[$lite] = $hash[$lite]
Test-Observation 'child' 'launch' $lite 'Invalid build input' -Pins $companion
Test-Observation 'legacy-child' 'launch' $legacy 'Undeclared path'
Test-Observation 'other-generation' 'read' $source 'Undeclared path'
Test-Observation 'wrong-exit' 'read' $ordinary 'Unexpected exit' -Expected 0
Test-Observation 'missing' 'read' $ordinary 'Missing required reads' -Need $exe
$wrong = $approved.Clone()
$wrong[$exe] = '0'*64
Test-Observation 'substitute' 'read' $ordinary 'Digest mismatch' -Pins $wrong
function Test-BuildRejection([string]$Name,[hashtable]$Params,[string]$Reason) {
    $Params.Log = "$root/$Name"
    $threw = $false
    try { $null = & $audit @Params } catch { $threw = $true }
    $outcome = Get-Content -Raw -LiteralPath "$root/$Name/audit.json" | ConvertFrom-Json
    $cases.Add([ordered]@{name=$Name; expected=$Reason; actual=$outcome.status; difference=$outcome.difference})
    if (!$threw -or $outcome.code -ne 1 -or !$outcome.difference.StartsWith($Reason)) {
        throw "Unexpected $Name. $($outcome.difference)"
    }
}
$p = $build.Clone()
$p.PlatformInputs = $platform.Clone()
$p.PlatformInputs.Remove("$chain\bin\llc.exe")
Test-BuildRejection 'missing-llc' $p 'Missing platform pin'
$p = $build.Clone()
$p.PlatformInputs = $platform.Clone()
$p.PlatformInputs[$hidden] = $fields.native
Test-BuildRejection 'extra-tool' $p 'Invalid platform input'
$alias = "$lab\renamed.exe"
Copy-Item -LiteralPath $legacy -Destination $alias
Test-BuildRejection 'legacy-driver' @{Exe=$alias; Cwd=$lab; Inputs=@{$alias=$platform[$legacy]}} 'Forbidden legacy driver'
$p = $build.Clone()
$p.Inputs = $hash.Clone()
$p.Inputs.Remove($lite)
Test-BuildRejection 'missing-lite' $p 'Unapproved required input'
$p = $build.Clone()
$p.Inputs = $hash.Clone()
$p.Inputs[$lite] = $fields.native
Test-BuildRejection 'wrong-lite' $p 'Digest mismatch'
$p = $build.Clone()
$p.Exe = "$lab\native.exe"
Copy-Item -LiteralPath $native -Destination $p.Exe
$p.Inputs = $hash.Clone()
$p.Inputs.Remove($native)
$p.Inputs[$p.Exe] = $fields.native
Test-BuildRejection 'foreign-builder' $p 'Foreign toolchain'
$p = $build.Clone()
$p.Inputs = $hash.Clone()
$p.Inputs[$entry] = $full.Inputs[$entry]
Test-BuildRejection 'foreign-source' $p 'Invalid build input'
$p = $build.Clone()
$p.Argv = @($build.Argv | Where-Object { $_ -ne '--no-cache' })
Test-BuildRejection 'cached-build' $p 'Expected locked uncached build'
$p = $build.Clone()
$p.Inputs = $hash.Clone()
$p.Inputs.Remove($lock)
$p.Inputs["$lab\lite.toolchain.lock"] = $lockHash
Copy-Item -LiteralPath $lock -Destination "$lab\lite.toolchain.lock"
Test-BuildRejection 'foreign-lock' $p 'Invalid build input'
# Even when the supplied digest matches the altered lock, its fields must
# agree with independently authorized executable and platform bytes.
$other = (New-Item -ItemType Directory -Path "$root/other").FullName
Copy-Item -LiteralPath $source -Destination "$other/main.lite"
$changed = "$other\lite.toolchain.lock"
[IO.File]::WriteAllText($changed,[IO.File]::ReadAllText($lock).Replace($fields.rt,('0'*64)))
$p = $build.Clone()
$p.Cwd = $other
$p.Inputs = @{$native=$fields.native; $lite=$fields.lite; $changed=(Get-FileHash $changed).Hash; "$other\main.lite"=$hash[$source]}
$p.RequireRead = @()
Test-BuildRejection 'wrong-lock' $p 'Stage lock mismatch rt'

# Model the two SDK read sets in a separate test-only directory. No published
# driver or build is authorized by this fixture.
$fixture = (New-Item -ItemType Directory -Path "$root/reader-fixture").FullName
[void](New-Item -ItemType Directory -Path "$fixture/knowledge")
$reader = "$fixture/lite.exe"
Copy-Item -LiteralPath $product.output -Destination $reader
$doc = "$fixture/knowledge/bootstrap.md"
$indexFile = "$fixture/knowledge/manifest.json"
foreach ($path in $doc,$indexFile) { [IO.File]::WriteAllText($path,'original') }
$export = @{
    Exe=$reader; Cwd=$fixture; Log="$root/export"; Argv=@('learn','--export','--json')
    Inputs=@{$reader=$product.sha256.exe; $doc=$approved[$ordinary]}; RequireRead=@($doc); Expected=42
}
$null = & $audit @export
$lookup = $export.Clone()
$lookup.Log = "$root/lookup"
$lookup.Argv = @('learn','--index','--json')
Test-BuildRejection 'missing-index' ($lookup.Clone()) 'Unapproved index'
$lookup.Inputs = $export.Inputs.Clone()
$lookup.Inputs[$indexFile] = $approved[$ordinary]
$null = & $audit @lookup
$p = $export.Clone()
$p.Inputs = $lookup.Inputs
Test-BuildRejection 'stale-export' $p 'Invalid knowledge input'
$p = $export.Clone()
$p.Inputs = $export.Inputs.Clone()
$p.Inputs[$source] = $hash[$source]
Test-BuildRejection 'foreign-doc' $p 'Invalid knowledge input'
$p = $export.Clone()
$p.Argv = @('--version')
Test-BuildRejection 'doc-outside-learn' $p 'Invalid build input'
$cases | ConvertTo-Json | Set-Content -LiteralPath "$root/controls.json"
"Passed build and $($cases.Count) process controls"

$index = @{}
foreach ($case in 'build','full','run','allowed','fresh','input','export','lookup') {
    $index[$case] = (Get-FileHash -LiteralPath "$root/$case/audit.json").Hash
    $null = & $check -Log "$root/$case" -AuditSha256 $index[$case]
}
$index | ConvertTo-Json | Set-Content -LiteralPath "$root/index.json"
$tampered = @()
foreach ($case in 'missing','swapped','duplicate','output','digest','stdin','unread') {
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
        'unread' {
            $row = $rows | ConvertFrom-Json | Where-Object { $_.kind -eq 'read' -and $_.path -eq $ordinary } |
                Select-Object -First 1
            $row.result = 0
            $rows[$row.seq-1] = $row | ConvertTo-Json -Compress
            [IO.File]::WriteAllLines($journal,$rows)
        }
        'swapped' {
            $rows[1],$rows[2] = $rows[2],$rows[1]
            [IO.File]::WriteAllText($journal,($rows -join [char]10)+[char]10)
        }
    }
    if ($case -in 'swapped','duplicate','unread') {
        # Recompute even the envelope to separately exercise the structural checks.
        $record = Get-Content -Raw -LiteralPath "$copy/audit.json" | ConvertFrom-Json -AsHashtable
        $record.sha256['events.jsonl'] = (Get-FileHash -LiteralPath $journal).Hash
        $record | ConvertTo-Json | Set-Content -LiteralPath "$copy/audit.json"
        $digest = (Get-FileHash -LiteralPath "$copy/audit.json").Hash
        $expected = if ($case -eq 'unread') { 'Missing required reads' } else { 'Event order' }
    }
    $difference = ''
    try { $null = & $check -Log $copy -AuditSha256 $digest }
    catch { $difference = $_.Exception.Message }
    if (!$difference.StartsWith($expected)) { throw "Evidence control $case. $difference" }
    $tampered += @{name=$case; expected=$expected; difference=$difference; auditSha256=$digest}
}
$tampered | ConvertTo-Json | Set-Content -LiteralPath "$root/evidence.json"
"Passed $($tampered.Count) evidence controls"
