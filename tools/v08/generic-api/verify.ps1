#requires -Version 7.0
[CmdletBinding(DefaultParameterSetName='kit')]
param(
    [Parameter(Mandatory,ParameterSetName='kit')] [string] $Kit,
    [Parameter(Mandatory,ParameterSetName='probe')] [string] $Probe,
    [string] $SeedKit,
    [string] $RustDir,
    [Parameter(Mandatory)] [string] $Before,
    [Parameter(Mandatory)] [string] $Out
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $Out) { throw "Output already exists: $Out" }
$run = (New-Item -ItemType Directory -Path $Out).FullName
Copy-Item -Recurse -LiteralPath "$PSScriptRoot/../../../tests/v08/generic-api" -Destination "$run/inputs"
Copy-Item -LiteralPath $PSCommandPath -Destination "$run/verify.ps1"
$Before = (Resolve-Path -LiteralPath $Before).Path
if ($Probe) {
    $cli = $checker = (Resolve-Path -LiteralPath $Probe).Path
} else {
    $Kit = (Resolve-Path -LiteralPath $Kit).Path
    if ($Kit -eq $Before) { throw 'Different kits are required for the IR comparison' }
    $cli = "$Kit/lite.exe"
    $checker = "$Kit/checker.exe"
}
$executables = @($cli,$checker,"$Before/checker.exe")
if ($Kit) { $executables += @("$Before/native.exe","$Kit/native.exe") }
if ($SeedKit) {
    $SeedKit = (Resolve-Path -LiteralPath $SeedKit).Path
    $executables += @("$SeedKit/lite.exe","$SeedKit/checker.exe")
}
if ($RustDir) {
    $RustDir = (Resolve-Path -LiteralPath $RustDir).Path
    $executables += @("$RustDir/lite.exe","$RustDir/checker-reference.exe")
}
Get-FileHash -LiteralPath $executables | ConvertTo-Json > "$run/tools.json"
$records = [Collections.Generic.List[object]]::new()

function Require-GenericApi([bool] $Pass, [string] $Why) {
    if (!$Pass) { throw $Why }
}

function Invoke-GenericCheck([string] $Label, [string] $Bin, [string[]] $Options, [int] $Status) {
    $prefix = "$run/$Label"
    $Options | ConvertTo-Json > "$prefix.args.json"
    & $Bin @Options > "$prefix.out" 2> "$prefix.err"
    $result = $LASTEXITCODE
    $records.Add([ordered]@{id=$Label; tool=$Bin; exit=$result; expected=$Status})
    Require-GenericApi ($Status -eq $result -and !(Get-Item "$prefix.err").Length) "$Label exit $result (expected $Status), check stderr"
    return Get-Content -LiteralPath "$prefix.out" -Encoding utf8
}

function Test-GenericApi([string] $Name, [int] $Version, [bool] $Strict, [string] $Code = '') {
    $file = if ($Name.StartsWith('std.')) { $Name } else { "$run/inputs/$Name.lite" }
    $opts = @('api',$file,'--json')
    if ($Strict) { $opts += '--no-gc' }
    if ($Version -eq 2) { $opts += @('--json-version','2') }
    $label = "$Name-v$Version-$Strict"
    $raw = @(Invoke-GenericCheck $label $cli $opts ([int]($Code -ne '')))
    $doc = $raw[0] | ConvertFrom-Json
    Require-GenericApi ($raw.Count -eq 1 -and $doc.version -eq $Version -and $doc.ok -eq ($Code -eq '')) "$label document"
    if ($Code) {
        $diag = $doc.diagnostics[0]
        Require-GenericApi ($doc.diagnostics.Count -eq 1 -and $diag.code -ceq $Code) "$label diagnostic"
        $source = [IO.File]::ReadAllBytes($file)
        $site = $diag.primary
        $text = [Text.Encoding]::UTF8.GetString($source,$site.start,$site.end - $site.start)
        $expected = if ($Name -eq 'bad') { 'Write' } elseif ($Name -in 'callback','indirect','returned') { 'f()' } else { 'shared Node(null)' }
        Require-GenericApi ($text -ceq $expected) "$label wrongly blamed $text"
        if ($Code -eq 'E0501') {
            $reason = if ($expected -eq 'f()') { 'unknown_target' } else { 'gc_dependency' }
            Require-GenericApi ($diag.related.reason -contains $reason) "$label wrong E0501 evidence"
        }
        return
    }
    Require-GenericApi ($doc.diagnostics.Count -eq 0) "$label extra diagnostics"
    if ($Version -eq 2) {
        Require-GenericApi ($doc.resolution -eq 'resolved' -and $doc.coverage.complete -and !$doc.page.truncated) "$label incomplete"
        return $doc.result
    }
    return $doc
}

function Test-GenericEvents([string] $Name, [bool] $Library, [bool] $Strict, [int] $Status) {
    $label = "$Name-events-$Strict"
    $opts = @("$run/inputs/$Name.lite")
    if ($Library) { $opts += '--library' }
    if ($Strict) { $opts += '--no-gc' }
    $raw = @(Invoke-GenericCheck $label $checker $opts $Status)
    $summary = @(Invoke-GenericCheck "$label-count" $checker ($opts + '--count-only') $Status)
    Require-GenericApi ($summary.Count -eq 1 -and $raw[-1] -ceq $summary[0]) "$label inconsistent count-only"
    if (!$Library) {
        $prior = @(Invoke-GenericCheck "$label-before" "$Before/checker.exe" $opts $Status)
        Require-GenericApi (($raw -join [char]10) -ceq ($prior -join [char]10)) "$label executable graph changed"
    }
    $events = @($raw | ForEach-Object { $_ | ConvertFrom-Json })
    $tail = $events[-1]
    Require-GenericApi ($tail.event -eq 'Summary' -and !$tail.truncated -and $tail.blocked -eq 0) "$label bad summary"
    return $events
}

function Get-GenericIr([string] $Sdk, [string] $Tag) {
    $dir = (New-Item -ItemType Directory -Path "$run/ir-$Tag").FullName
    Copy-Item "$run/inputs/concrete.lite" "$dir/main.lite"
    $old = $env:LITE_TOOLCHAIN
    Push-Location $dir
    try {
        $env:LITE_TOOLCHAIN = "$Sdk/toolchain"
        $opts = @('build','main.lite','--emit','llvm-ir','--debug','none','--no-gc','--jobs','1','--no-cache','--json')
        $build = Invoke-GenericCheck "ir-$Tag" "$Sdk/native.exe" $opts 0 | ConvertFrom-Json
        Require-GenericApi ($build.ok -and $build.cache -eq 'disabled' -and $build.config.no_gc) "$Tag native build"
        $hash = (Get-FileHash -LiteralPath $build.artifacts.ir).Hash
        Require-GenericApi ($hash -eq $build.sha256.ir) "$Tag stale IR"
        return $hash
    } finally {
        $env:LITE_TOOLCHAIN = $old
        Pop-Location
    }
}

$expected = [ordered]@{
    'std.io' = @{Read='Reader.ReadChunk'; WriteAll='Writer.Write'}
    'std.time' = @{ReadMonotonic='MonotonicClock.MonotonicNow'; ReadUtc='WallClock.UtcNow'}
    open = @{Read='Source.Read'}
    mixed = @{Read='Source.Read'; Wrapped='Source.Read'; Actual=''}
    forwarded = @{Forward='Source.Read'}
    multi = @{Read='A.Read,B.Read'}
    owner = @{Run='Source.Read'}
}
$ir = $null
try {
    # Historical comparisons are opt-in. Neither program supplies an answer
    # to the candidate. Preserve their different treatment of open contracts.
    foreach ($strict in $false,$true) {
        $opts = @('api',"$run/inputs/open.lite",'--json')
        $library = @("$run/inputs/open.lite",'--library')
        if ($strict) { $opts += '--no-gc'; $library += '--no-gc' }
        if ($SeedKit) {
            $old = Invoke-GenericCheck "c0-api-$strict" "$SeedKit/lite.exe" $opts 1 | ConvertFrom-Json
            $oldEvents = @(Invoke-GenericCheck "c0-events-$strict" "$SeedKit/checker.exe" $library 1 |
                ForEach-Object { $_ | ConvertFrom-Json })
            $oldCode = if ($strict) { 'E0501' } else { 'E0108' }
            $reject = @($oldEvents | Where-Object event -eq Diagnostic)
            Require-GenericApi ($old.diagnostics[0].code -eq $oldCode -and $reject.Count -eq 1 -and
                $reject[0].code -eq $oldCode -and $reject[0].start -eq 94 -and $reject[0].end -eq 107) 'C0 reproduction'
        }
        if ($RustDir) {
            $reference = Invoke-GenericCheck "rust-api-$strict" "$RustDir/lite.exe" $opts 0 | ConvertFrom-Json
            $referenceRows = @(Invoke-GenericCheck "rust-events-$strict" "$RustDir/checker-reference.exe" $library 1 |
                ForEach-Object { $_ | ConvertFrom-Json })
            $effects = @($referenceRows | Where-Object event -eq Effects)
            Require-GenericApi (($reference.conditional_effects -join ',') -ceq 'Source.Read' -and
                $effects.Count -eq 1 -and $effects[0].status -eq 'blocked' -and
                $referenceRows[-1].errors -eq 0 -and $referenceRows[-1].counts.CallEdge -eq 0) 'Rust reference'
        }
    }
    foreach ($version in 1,2) {
        foreach ($strict in $false,$true) {
            foreach ($name in $expected.Keys) {
                $api = Test-GenericApi $name $version $strict
                $functions = if ($name -eq 'owner') { $api.types[0].methods } else { $api.functions }
                $contracts = @($expected[$name].Values | ForEach-Object { $_.Split(',') } | Where-Object { $_ } | Sort-Object -Unique)
                Require-GenericApi (($api.conditional_effects -join ',') -ceq ($contracts -join ',')) "$($name): module lost conditional effects"
                foreach ($fn in $expected[$name].Keys) {
                    $selected = @($functions | Where-Object name -CEQ $fn)
                    Require-GenericApi ($selected.Count -eq 1 -and $selected[0].conditional_effects -is [array] -and
                        ($selected[0].conditional_effects -join ',') -ceq $expected[$name][$fn]) "$name.$($fn): conditional effects"
                }
                if ($name -eq 'forwarded') { Require-GenericApi ($api.io -contains 'stdout') 'forwarding lost stdout' }
            }
            foreach ($name in 'callback','indirect','returned') {
                $code = if ($strict) { 'E0501' } else { 'E0108' }
                Test-GenericApi $name $version $strict $code
            }
            $safe = Test-GenericApi concrete $version $strict
            Require-GenericApi ($safe.requires_gc -eq $false -and $safe.conditional_effects.Count -eq 0) 'unselected GC provider'
        }
        foreach ($name in 'open-gc','mixed-gc','address','concrete-gc','callback-gc') {
            Test-GenericApi $name $version $true E0501
        }
        Test-GenericApi bad $version $true E1502
        foreach ($name in 'concrete-gc','callback-gc','open-gc','mixed-gc') {
            $api = Test-GenericApi $name $version $false
            Require-GenericApi ($api.requires_gc -and $api.gc_path.Count -gt 0) "$($name): missing reachable GC witness"
        }
    }
    foreach ($strict in $false,$true) {
        foreach ($name in 'open','mixed','owner','multi','forwarded') {
            $rows = @(Test-GenericEvents $name $true $strict 1)
            $blocked = @($rows | Where-Object { $_.event -eq 'Effects' -and $_.status -eq 'blocked' })
            $edges = @($rows | Where-Object { $_.event -eq 'CallEdge' -and $_.kind -eq 'dispatch' })
            $calls = @($rows | Where-Object { $_.event -eq 'Call' -and $_.valid -and $_.contracts.Count -gt 0 })
            $sources = if ($name -eq 'multi') { 2 } else { 1 }
            Require-GenericApi ($rows[-1].errors -eq 0 -and $rows[-1].status -eq 'error' -and $blocked.Count -gt 0 -and
                $calls.Count -eq 1 -and $calls[0].contracts.Count -eq $sources) "$($name): lost blocked contract"
            if ($name -eq 'mixed') {
                Require-GenericApi ($edges.Count -eq 1 -and ($edges[0].caller_arguments -join ',') -ceq 'Local') 'mixed: open instance dispatched'
            } else { Require-GenericApi ($edges.Count -eq 0) "$($name): invented dispatch" }
        }
        foreach ($name in 'concrete','concrete-gc','callback-gc') {
            $exit = [int]($strict -and $name -ne 'concrete')
            $rows = @(Test-GenericEvents $name $false $strict $exit)
            $edges = @($rows | Where-Object { $_.event -eq 'CallEdge' -and $_.kind -eq 'dispatch' })
            $provider = if ($name -eq 'concrete-gc') { 'Other' } else { 'Local' }
            Require-GenericApi ($edges.Count -eq 1 -and ($edges[0].caller_arguments -join ',') -ceq $provider) "$($name): dispatch"
        }
    }
    if ($Kit) {
        $ir = Get-GenericIr $Kit 'candidate'
        Require-GenericApi ($ir -ceq (Get-GenericIr $Before 'before')) 'executable IR differs'
    }
    [ordered]@{ok=$true; commands=$records.Count; ir=$ir; runs=$records} | ConvertTo-Json -Depth 5 > "$run/result.json"
    "Generic API passed $($records.Count) commands, IR=$ir"
} catch {
    [ordered]@{ok=$false; first=$_.Exception.Message; trace=$_.ScriptStackTrace; runs=$records} |
        ConvertTo-Json -Depth 5 > "$run/result.json"
    throw
}
