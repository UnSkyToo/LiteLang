#requires -Version 7.4
param([Parameter(Mandatory)][string]$Lite, [string]$Reader, [ValidateSet('dev','release')][string]$Profile='dev')
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$compiler = (Resolve-Path -LiteralPath $Lite).Path
$work = (New-Item -ItemType Directory "$root/target/v08/COV/edges/$([guid]::NewGuid().ToString('N'))").FullName
Write-Host $work
$inputs = "$root/tests/v08/coverage"
$source = "$work/edges.lite"
Copy-Item "$inputs/edges.lite" $source
$expected = [ordered]@{
    ok=@{code=7;output="rhs`nfirst`n";rhs=1;fallback=0;propagate='Ok';choice='Choice.First'}
    '错误'=@{code=17;output="fallback`nsecond`n";rhs=0;fallback=1;propagate='Err';choice='Choice.Second'}
}
$expected | ConvertTo-Json > "$work/expected.json"
$common = @('--profile',$Profile,'--no-gc','--no-cache','--linker','lld','--jobs','1','--json','--json-version','2')
function New-CoverageProgram([string]$name,[string[]]$options) {
    $flags = $common
    if ($name.StartsWith('cycle-')) { $flags = @($common | Where-Object { $_ -ne '--no-gc' }) }
    & $compiler build @options @flags > "$work/$name.json"
    if ($LASTEXITCODE) { throw "build failed, see $name.json" }
    $r = Get-Content "$work/$name.json" -Raw | ConvertFrom-Json
    if (!$r.ok -or !$r.output) { throw "missing output in $name.json" }
    return $r.output
}
if (!$Reader) {
    New-Item -ItemType Directory "$work/src/app" | Out-Null
    Copy-Item -Recurse "$root/sdk/src/coverage" "$work/src"
    Copy-Item "$inputs/reader.lite" "$work/src/app"
    [IO.File]::WriteAllLines("$work/lite.toml", @('[project]','name = "reader"','source = "src"','[targets]','app = "app"'))
    $Reader = New-CoverageProgram 'reader' @('--project',"$work/lite.toml",'--target','app')
}
$Reader = (Resolve-Path -LiteralPath $Reader).Path
Get-FileHash $compiler,$Reader,$source,$PSCommandPath | ConvertTo-Json > "$work/inputs.json"
$plain = New-CoverageProgram 'plain' @($source)
$exe = New-CoverageProgram 'covered' @($source,'--coverage','--mir-opt','off')
$dir = Split-Path $exe
$map = Get-Content "$dir/instances.json" -Raw | ConvertFrom-Json
$points = $map.coverage.points
$bytes = [IO.File]::ReadAllBytes($source)
$unit = -1
for ($i=0; $i -lt $map.coverage.files.Count; $i++) {
    if ($map.coverage.files[$i].path -ceq 'edges.lite') { $unit=$i }
}
if ($unit -lt 0 -or $map.coverage.files[$unit].sha256 -ne (Get-FileHash $source).Hash -or
    $points.Count -ne $map.coverage.count -or !$map.coverage.unreachable.Count) { throw 'incomplete source map' }
if (!@($map.coverage.unreachable | Where-Object {
    $_.file -eq $unit -and $_.kind -eq 'short_circuit' -and $_.outcome -eq 'rhs' -and
    $_.proof -eq 'checked_constant' -and
    [Text.Encoding]::UTF8.GetString($bytes,$_.start,$_.end-$_.start) -ceq 'false && Right()'
}).Count) { throw 'missing proof for unreachable right operand' }
foreach ($point in $points) {
    if ($point.file -ne $unit) { continue }
    $prefix = [Text.UTF8Encoding]::new($false,$true).GetString($bytes,0,$point.start)
    if ($point.line -ne (1 + [regex]::Matches($prefix,"\n").Count)) { throw "line of $($point.id)" }
    $text = [Text.UTF8Encoding]::new($false,$true).GetString($bytes,$point.start,$point.end-$point.start)
    $point | Add-Member -NotePropertyName snippet -NotePropertyValue $text
}
if ((Get-Content "$(Split-Path $plain)/program.ll" -Raw) -match 'lite[._]coverage' -or
    (Get-Content "$(Split-Path $plain)/program.map" -Raw) -match 'lite_coverage_finish' -or
    (Get-Content "$dir/program.ll" -Raw) -notmatch 'store volatile i8 1') { throw 'probe isolation' }
function Invoke-EdgeCase([string]$program, [string]$id, [string]$folder) {
    New-Item -ItemType Directory $folder | Out-Null
    Push-Location $folder
    try {
        & $program $id > stdout 2> stderr
        $code = $LASTEXITCODE
        if (Get-ChildItem -Force -Directory) { throw "leaked temp directory $folder" }
        return @{code=$code;out=[IO.File]::ReadAllText("$folder/stdout");err=[IO.File]::ReadAllText("$folder/stderr")}
    } finally { Pop-Location }
}
function Test-Collection([string]$id,[string]$folder,[string]$status,[string]$state,[string]$label) {
    & $Reader $id $status $exe $folder > "$work/$label.json"
    $code = $LASTEXITCODE
    $row = Get-Content "$work/$label.json" -Raw | ConvertFrom-Json
    if ($row.state -cne $state -or $row.case -cne $id -or ($code -eq 0) -ne ($state -eq 'collected')) {
        throw "collection $label"
    }
    if ($state -ne 'collected' -and ($null -ne $row.hits -or $null -ne $row.misses)) { throw "invented zero $label" }
}
function Test-Hits($rows,[int]$wanted,[string]$label) {
    $ids = @($rows | ForEach-Object { $_.id })
    if (!$ids.Count) { throw "missing point $label" }
    foreach ($index in $ids) {
        if ($bits[$index] -ne [char][string]$wanted) { throw "probe $index $label for $id" }
    }
}
foreach ($id in $expected.Keys) {
    $oracle = $expected[$id]
    $base = Invoke-EdgeCase $plain $id "$work/plain-$id"
    $folder = "$work/covered-$id"
    $trace = Invoke-EdgeCase $exe $id $folder
    if ($base.code -ne $oracle.code -or $trace.code -ne $base.code -or $trace.out -cne $base.out -or
        $base.out -cne $oracle.output -or $base.err -or $trace.err -or
        (Test-Path "$work/plain-$id/lite.coverage")) { throw "observable behavior $id" }
    Test-Collection $id $folder 'passed' 'collected' "result-$id"
    $bits = [IO.File]::ReadAllLines("$folder/lite.coverage")[2]
    $local = @($points | Where-Object file -eq $unit)
    foreach ($fn in 'Right','Fallback','Echo') {
        foreach ($instance in @($map.instances | Where-Object name -ceq $fn)) {
            $wanted = $oracle.rhs
            if ($fn -eq 'Fallback') { $wanted=$oracle.fallback }
            if ($fn -eq 'Echo' -and $instance.type_arguments[0] -eq 'bool') { $wanted=1 }
            $entry = @($local | Where-Object { $_.kind -eq 'function' -and $_.instance -eq $instance.id })
            Test-Hits $entry $wanted "$fn entry"
            Test-Hits @($local | Where-Object { $_.kind -eq 'line' -and $_.line -eq $entry[0].line }) $(if ($fn -eq 'Echo') {1} else {$wanted}) "$fn line"
        }
    }
    if (@($map.instances | Where-Object name -ceq 'Echo').Count -ne 2) { throw 'lost generic instance' }
    Test-Hits @($local | Where-Object { $_.kind -eq 'region' -and $_.snippet -ceq 'Right()' }) $oracle.rhs 'right region'
    Test-Hits @($local | Where-Object { $_.kind -eq 'branch' -and $_.snippet -ceq 'run' -and $_.outcome -eq 'true' }) $oracle.rhs 'left'
    Test-Hits @($local | Where-Object { $_.kind -eq 'propagate' -and $_.snippet -ceq 'Check(n)?' -and $_.outcome -ceq 'Ok' }) $oracle.rhs 'condition propagation'
    Test-Hits @($local | Where-Object { $_.kind -eq 'propagate' -and $_.snippet -ceq 'Check(n)?' -and $_.outcome -ceq 'Err' }) 0 'unobserved error'
    foreach ($outcome in 'skip','rhs') {
        $want = $oracle.rhs
        if ($outcome -eq 'skip') { $want=1-$want }
        Test-Hits @($local | Where-Object { $_.kind -eq 'short_circuit' -and $_.snippet -ceq 'run && Right()' -and $_.outcome -eq $outcome }) $want "and $outcome"
        Test-Hits @($local | Where-Object { $_.kind -eq 'short_circuit' -and $_.snippet -ceq 'run && Right() || Fallback()' -and $_.outcome -eq $outcome }) (1-$want) "or $outcome"
        Test-Hits @($local | Where-Object { $_.kind -eq 'short_circuit' -and $_.snippet -ceq 'Optional(run) ?? false' -and $_.outcome -eq $outcome }) (1-$want) "coalesce $outcome"
    }
    foreach ($result in 'Ok','Err') {
        $want = [int]($oracle.propagate -ceq $result)
        Test-Hits @($local | Where-Object { $_.kind -eq 'propagate' -and $_.snippet -ceq 'Fetch(fail)?' -and $_.outcome -ceq $result }) $want "propagate $result"
        Test-Hits @($local | Where-Object { $_.kind -eq 'match' -and $_.snippet -match '17|=> value' -and $_.outcome -ceq $result }) $want "match $result"
    }
    foreach ($arm in 'Choice.First','Choice.Second') {
        Test-Hits @($local | Where-Object { $_.kind -eq 'match' -and $_.outcome -ceq $arm }) ([int]($oracle.choice -ceq $arm)) $arm
    }
    if (!@($local | Where-Object { $_.kind -eq 'cleanup' -and $bits[$_.id] -eq '1' }).Count) { throw 'cleanup absent' }
}
$crash = Invoke-EdgeCase $exe 'crash' "$work/crash"
$control = Invoke-EdgeCase $plain 'crash' "$work/plain-crash"
if (!$crash.code -or $crash.code -ne $control.code -or $crash.err -cne $control.err -or
    $crash.out -cne $control.out -or (Test-Path "$work/crash/lite.coverage")) { throw 'trap behavior changed' }
Test-Collection 'crash' "$work/crash" 'crashed' 'uncollected' 'crash'
Test-Collection 'ok' "$work/covered-ok" 'crashed' 'uncollected' 'late-crash'
Test-Collection 'ok' "$work/covered-ok" 'failed' 'collected' 'test-failure'
Test-Collection 'ok' "$work/plain-ok" 'passed' 'uncollected' 'missing'
Test-Collection 'ok' "$work/covered-错误" 'passed' 'blocked' 'wrong-case'
$raw = [IO.File]::ReadAllText("$work/covered-ok/lite.coverage")
foreach ($bad in 'truncated','wrong-map','invalid-bit','missing-hit') {
    $folder = (New-Item -ItemType Directory "$work/$bad").FullName
    $badText = switch ($bad) {
        truncated { $raw.Substring(0,$raw.Length-1) }
        wrong-map { $raw.Remove(7,1).Insert(7,'Z') }
        invalid-bit { $raw.Remove(73,1).Insert(73,'X') }
        missing-hit { $raw.Remove(72,1).Insert(72,'0') }
    }
    [IO.File]::WriteAllText("$folder/lite.coverage",$badText)
    Test-Collection 'ok' $folder 'passed' 'blocked' $bad
}
& $compiler build $source --coverage --mir-opt on @common > "$work/folded.json"
if (!$LASTEXITCODE) { throw 'unexpected folded build' }
Copy-Item "$root/examples/cycle.lite" "$work/cycle.lite"
$normalGc = New-CoverageProgram 'cycle-plain' @("$work/cycle.lite")
$coveredGc = New-CoverageProgram 'cycle-covered' @("$work/cycle.lite",'--coverage','--mir-opt','off')
$control = Invoke-EdgeCase $normalGc 'cycle' "$work/no-probe"
$trace = Invoke-EdgeCase $coveredGc 'cycle' "$work/probe"
$module = Get-Content "$(Split-Path $coveredGc)/program.ll" -Raw
if ($control.code -or $trace.code -or $control.err -or $trace.err -or $trace.out -cne $control.out -or
    $module -notmatch 'call void @lite_gc_' -or !(Test-Path "$work/probe/lite.coverage") -or
    (Test-Path "$work/no-probe/lite.coverage")) { throw 'GC behavior changed' }
Write-Output "A30 $Profile, $($points.Count) probes, normal/error/trap, invalid records and GC checked"
