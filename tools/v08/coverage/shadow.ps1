#requires -Version 7.3
# X04 is an external, bounded experiment. No test runner imports this file.
param([Parameter(Mandatory)][string]$Lite, [switch]$Instrument)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$compiler = (Resolve-Path -LiteralPath $Lite).Path
$work = (New-Item -ItemType Directory "$root/target/v08/COV/shadow/$([guid]::NewGuid().ToString('N'))").FullName
Write-Host $work
$clock = [Diagnostics.Stopwatch]::StartNew()
$expected = [ordered]@{Equal=0;Forward=0;Backward=0;Earlier=0;Later=1;Independent=3}
$expected | ConvertTo-Json > "$work/expected.json"
$version = (Get-FileHash -LiteralPath $compiler).Hash
$manifest = Get-Content -LiteralPath "$root/selfhost/src/semantics/check/report_order.lite" -Raw
$start = $manifest.IndexOf('type ReportKey {', [StringComparison]::Ordinal)
$end = $manifest.IndexOf('List<ReportKey> ReportSorted(', [StringComparison]::Ordinal)
if ($start -lt 0 -or $end -le $start) { throw 'ReportLess source moved' }
$fixture = Get-Content "$root/tests/v08/coverage/order.lite" -Raw
$plain = $manifest.Substring($start, $end - $start) + $fixture
$variant = $plain.Replace('a.End < b.End;', 'a.End <= b.End;').Replace('ReportLess(', 'ChangedLess(')
if (!$variant.Contains('a.End <= b.End;')) { throw 'mutation absent' }
function New-OrderSnapshot([string]$name, [string]$text, [string]$changed) {
    $dir = (New-Item -ItemType Directory "$work/$name").FullName
    [IO.File]::WriteAllText("$dir/order.lite", $text)
    $flags = @()
    if ($Instrument) { $flags = @('--coverage','--mir-opt','off') }
    & $compiler build "$dir/order.lite" @flags --profile dev --no-gc --no-cache --jobs 1 --linker lld --json --json-version 2 > "$dir/build.json"
    if ($LASTEXITCODE) { throw "build $name" }
    $build = Get-Content "$dir/build.json" -Raw | ConvertFrom-Json
    $graph = Get-Content -LiteralPath (Join-Path (Split-Path $build.output) 'instances.json') -Raw | ConvertFrom-Json
    # Each walk uses only IDs from its own graph. Cross the snapshot
    # boundary by stable case name after following all reverse call edges.
    $seen = [Collections.Generic.HashSet[int]]::new()
    foreach ($item in $graph.instances) {
        if ($item.name -ceq $changed) { [void]$seen.Add($item.id) }
    }
    if ($seen.Count -ne 1) { throw "ambiguous change in $name" }
    do {
        $prior = $seen.Count
        foreach ($edge in $graph.edges) {
            if ($seen.Contains($edge.to)) { [void]$seen.Add($edge.from) }
        }
    } while ($seen.Count -ne $prior)
    $predicted = @($graph.instances | Where-Object { $seen.Contains($_.id) -and $expected.Contains($_.name) } | ForEach-Object name)
    $functions = @{}
    if ($Instrument) {
        foreach ($point in $graph.coverage.points) {
            if ($point.kind -eq 'function') {
                $functions[$graph.instances[$point.instance].name] = $point.id
            }
        }
    }
    return @{dir=$dir;exe=$build.output;sha256=(Get-FileHash "$dir/order.lite").Hash;changed=$changed
        predicted=$predicted;functions=$functions;map=(Get-FileHash (Join-Path (Split-Path $build.output) 'instances.json')).Hash}
}
function Invoke-OrderCase($snapshot,[string]$id) {
    $folder = New-Item -ItemType Directory "$($snapshot.dir)/$id"
    Push-Location $folder.FullName
    try {
        & $snapshot.exe $id
        $result = @{value=$LASTEXITCODE;instances=$null}
        if ($Instrument) {
            $raw = [IO.File]::ReadAllLines("$($folder.FullName)/lite.coverage")
            if ($raw.Count -ne 5 -or $raw[0] -cne 'LLCOV1' -or $raw[1] -ne $snapshot.map -or
                $raw[3] -cne $id -or $raw[4] -cne 'END' -or $raw[2] -notmatch '^1[01]*$') { throw "bad report $id" }
            $hits = @($snapshot.functions.Keys | Where-Object { $raw[2][$snapshot.functions[$_]] -eq '1' } | Sort-Object)
            if ($id -cnotin $hits -or ($snapshot.changed -cin $hits) -ne ($id -cne 'Independent')) {
                throw "instance mismatch $id"
            }
            $result.instances = $hits
        }
        return $result
    } finally { Pop-Location }
}
$before = New-OrderSnapshot 'before' $plain 'ReportLess'
$after = New-OrderSnapshot 'after' $variant 'ChangedLess'
$predicted = @(($before.predicted + $after.predicted) | Sort-Object -Unique)
@{before=$before;after=$after;union=$predicted} | ConvertTo-Json -Depth 5 > "$work/prediction.json"
$observed = @()
$missed = @()
$found = @()
foreach ($id in $expected.Keys) {
    $a = Invoke-OrderCase $before $id
    $b = Invoke-OrderCase $after $id
    $old = $a.value
    $new = $b.value
    $selected = $id -cin $predicted
    $detected = $old -eq $expected[$id] -and $new -ne $expected[$id]
    if ($detected) {
        $found += $id
        if (!$selected) { $missed += $id }
    }
    $contract = 'non_ordering_control'
    if ($id -eq 'Equal') { $contract = 'irreflexive' }
    if ($id -in 'Forward','Backward') { $contract = 'row_independent' }
    if ($id -in 'Earlier','Later') { $contract = 'file_order' }
    $observed += [ordered]@{case=$id;behavior=$id;contract=$contract;predicted=$selected;executed=$true
        instancesBefore=$a.instances;instancesAfter=$b.instances;reached=$(if ($Instrument) { $true } else { $null })
        observed=@($old,$new);expected=$expected[$id]
        baselineChecked=($old -eq $expected[$id]);detected=$detected}
}
# Equal timestamps and lengths are intentionally insufficient. Also
# distinguish a missing dependency from one that appeared empty.
function Get-CandidateInput([string]$file) {
    if (!(Test-Path -LiteralPath $file)) { return 'missing' }
    return 'present:' + (Get-FileHash -LiteralPath $file).Hash
}
$probe = "$work/input"
$missing = Get-CandidateInput $probe
[IO.File]::WriteAllText($probe, '')
$empty = Get-CandidateInput $probe
[IO.File]::WriteAllText($probe, 'left')
$stamp = [IO.File]::GetLastWriteTimeUtc($probe)
$left = Get-CandidateInput $probe
$unchanged = Get-CandidateInput $probe
[IO.File]::WriteAllText($probe, 'leFt')
[IO.File]::SetLastWriteTimeUtc($probe, $stamp)
$right = Get-CandidateInput $probe
$cache = @{missing=$missing;appeared=$empty;before=$left;repeat=$unchanged;after=$right
    equalTime=($stamp -eq [IO.File]::GetLastWriteTimeUtc($probe));reused=0}
$clock.Stop()
@{compiler=$version;results=$observed;skipped=0;missed=$missed;cache=$cache;milliseconds=$clock.ElapsedMilliseconds} |
    ConvertTo-Json -Depth 6 > "$work/observed.json"
if ($observed.baselineChecked -contains $false -or ($found -join ',') -cne 'Equal,Forward,Backward' -or
    $missed.Count -or $predicted.Count -ne 5 -or 'Independent' -in $predicted -or
    !$cache.equalTime -or $missing -eq $empty -or $left -eq $right -or $left -ne $unchanged) {
    throw 'X04 first difference, see expected.json, prediction.json and observed.json'
}
Write-Output "X04 executed $($observed.Count * 2), detected $($found.Count), missed $($missed.Count), skipped 0"
