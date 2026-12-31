#requires -Version 7.4
# X04/X12 only. Predictions are observed before running every case.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Tool,
    [Parameter(Mandatory)][string]$Kit,
    [string]$Run = [guid]::NewGuid().ToString('N')
)
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
. "$PSScriptRoot/cases.ps1"
$repo = (Get-Item "$PSScriptRoot/../../..").FullName
$tool = (Get-Item -LiteralPath $Tool).FullName
$kit = (Get-Item -LiteralPath $Kit).FullName
if ($Run -notmatch '^[a-zA-Z0-9_-]+$') { throw 'Invalid run identifier' }
$out = (New-Item -ItemType Directory "$repo/target/v08/M/extra/$Run").FullName
$history = [Collections.Generic.List[object]]::new()
$record = [ordered]@{tool=(Get-FileHash $tool).Hash; native=(Get-FileHash "$kit/native.exe").Hash; actions=$history; status='failed'}

function Test-QualityExtra([string]$From,[string]$To,[int]$Exit) {
    $file = "$out/$From-$To.json"
    $params = @('diff','--base',"$out/$From/lite.toml",'--project',"$out/$To/lite.toml",'--json')
    & $tool @params > $file
    $status = $LASTEXITCODE
    $history.Add(@{arguments=$params; exit=$status; expected=$Exit})
    if ($status -ne $Exit) { throw "$From-$To exit $status" }
    return (Get-Content $file -Raw | ConvertFrom-Json -AsHashtable)
}

function Test-QualityClient([string]$Label,[string]$Target,[int]$Expected) {
    $params=@('build','--project',"$out/$Label/lite.toml",'--target',$Target,'--jobs','1',
        '--profile','dev','--optimize','fast-build','--linker','lld','--no-cache','--no-gc','--json','--json-version','2')
    $file = "$out/build-$Label-$Target.json"
    & "$kit/native.exe" @params > $file
    if ($LASTEXITCODE -ne 0) { throw "$Label/$Target build" }
    $exe = (Get-Content $file -Raw | ConvertFrom-Json -AsHashtable).artifacts.exe
    & $exe > "$out/$Label-$Target.stdout" 2> "$out/$Label-$Target.stderr"
    $status = $LASTEXITCODE
    $history.Add(@{arguments=$params; expected=$Expected; exit=$status; executable=(Get-FileHash $exe).Hash})
    if ($status -ne $Expected -or (Get-Item "$out/$Label-$Target.stdout").Length -or
        (Get-Item "$out/$Label-$Target.stderr").Length) { throw "$Label/$Target contract" }
    return $status
}

try {
    $app = 'import api; int Main() { return api.Default(); }'
    $fixed = [datetime]::new(2025,1,1,0,0,0,[DateTimeKind]::Utc)
    foreach ($id in 'before','after','missing') {
        $files=@{'app/main'=$app; 'other/main'='int Main() { return 3; }'}
        if ($id -eq 'before') { $files['api/lib']='pub int Default() { return 1; }' }
        if ($id -eq 'after') { $files['api/lib']='pub int Default() { return 2; }' }
        New-QualityFixture "$out/$id" $files
        Add-Content "$out/$id/lite.toml" "`nother = `"other`""
        if ($id -ne 'missing') { [IO.File]::SetLastWriteTimeUtc("$out/$id/src/api/lib.lite",$fixed) }
    }
    $x = Get-Item "$out/before/src/api/lib.lite"
    $y = Get-Item "$out/after/src/api/lib.lite"
    if ($x.Length -ne $y.Length -or $x.LastWriteTimeUtc -ne $y.LastWriteTimeUtc) { throw 'Fixture timestamps' }
    $r = Test-QualityExtra missing after 1
    if ('api' -notin $r.baseline.missing -or !$r.inventory.complete -or
        $r.predictedTargets -join ',' -ne 'app') { throw 'Missing module recovery' }
    $r = Test-QualityExtra before after 0
    if ($r.baseline.content -eq $r.inventory.content -or $r.predictedTargets -join ',' -ne 'app' -or
        $r.skippedTests -ne 0 -or $r.publicRisk) { throw 'Equal length/mtime mutation' }
    $record.predicted = $r.predictedTargets
    . "$repo/tools/toolchain/common.ps1"
    Enter-LiteMsvc | Out-Null
    $observed = [Collections.Generic.List[string]]::new()
    foreach ($target in 'app','other') {
        $a = if ($target -eq 'app') {1} else {3}
        $b = if ($target -eq 'app') {2} else {3}
        $old = Test-QualityClient before $target $a
        $new = Test-QualityClient after $target $b
        if ($old -ne $new) { $observed.Add($target) }
    }
    $record.observed = $observed
    $record.missed = @($observed | Where-Object { $_ -notin $record.predicted })
    if ($record.missed.Count) { throw 'Shadow prediction missed a real change' }
    $policy = @"
version = 1
[[rule]]
id = "api.types"
modules = ["api"]
forbid_public_types = ["privateimpl"]
"@
    foreach ($id in 'internal','leak') {
        $prefix = if ($id -eq 'leak') {'pub '} else {''}
        New-QualityFixture "$out/$id" @{
            'app/main'=$app
            'api/lib'="import privateimpl as impl; pub int Default() { return 1; } $($prefix)void Take(List<impl.Item> items) {}"
            'privateimpl/lib'='pub type Item { pub int Id; pub constructor; }'
        } $policy
    }
    $r = Test-QualityExtra internal leak 1
    if ($r.findings.Count -ne 1 -or $r.findings[0].subject -ne 'api.Take' -or
        !$r.findings[0].new -or $r.findings[0].reason -ne 'privateimpl') { throw 'Nested public type' }
    $policy = @"
version = 1
[[rule]]
id = "api.effects"
modules = ["api"]
forbid_effects = ["stderr"]
"@
    foreach ($id in 'address','call') {
        $value = if ($id -eq 'address') {'1'} else {'f()'}
        $lib = 'import std.io; int Log() { match (io.WriteErrorLine("hi")) { Ok => {} Err(_) => {} } return 1; }'
        New-QualityFixture "$out/$id" @{
            'app/main'=$app
            'api/lib'="$lib pub int Default() { let f = Log; return $value; }"
        } $policy
    }
    $r = Test-QualityExtra address call 1
    if (!$r.baseline.complete -or !$r.inventory.complete -or $r.baseline.addressEdges -ne 1 -or
        !$r.baseline.linkOnlyEdges -or $r.findings.Count -ne 2 -or $false -in $r.findings.new) { throw 'Address mistaken for execution' }
    $record.status='passed'
} catch {
    $record.first_difference=$_.Exception.Message
    $record.location=$_.ScriptStackTrace
    throw
} finally {
    $record | ConvertTo-Json -Depth 8 | Set-Content "$out/record.json"
}
$out
