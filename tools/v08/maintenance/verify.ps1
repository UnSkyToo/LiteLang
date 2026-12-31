#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Lite,
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9_-]+$')][string]$Run,
    [switch]$ProductOnly
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$exe = (Get-Item -LiteralPath $Lite).FullName
$out = (New-Item -ItemType Directory -Path "$root/target/v08/F/replay/$Run").FullName
Copy-Item -LiteralPath "$root/tests/v08/maintenance/cases.json" -Destination $out
Copy-Item -LiteralPath "$root/selfhost/lite.quality.toml" -Destination $out
$cases = Get-Content -LiteralPath "$out/cases.json" -Raw -Encoding utf8 | ConvertFrom-Json -AsHashtable
$record = [ordered]@{
    executor = (Get-FileHash -LiteralPath $exe).Hash
    expected = (Get-FileHash -LiteralPath "$out/cases.json").Hash
    policy = (Get-FileHash -LiteralPath "$out/lite.quality.toml").Hash
    productOnly = [bool]$ProductOnly
    checks = [Collections.Generic.List[object]]::new()
    first_difference = $null
}
function Assert-Probe([string]$Name, [bool]$Ok) {
    $record.checks.Add(@{name=$Name;ok=$Ok})
    if (!$Ok -and !$record.first_difference) { $record.first_difference = $Name }
    if (!$Ok) { Write-Warning $Name }
}
function Invoke-Probe([string]$Name, [string[]]$Command, [int]$Code) {
    $Command += '--json'
    $Command | ConvertTo-Json -AsArray | Set-Content -LiteralPath "$out/$Name.argv"
    & $exe @Command > "$out/$Name.json" 2> "$out/$Name.stderr"
    $status = $LASTEXITCODE
    Assert-Probe "$Name exit $status expected $Code" ($status -eq $Code)
    $result = Get-Content -LiteralPath "$out/$Name.json" -Raw -Encoding utf8 | ConvertFrom-Json
    Assert-Probe "$Name complete JSON" ($null -ne $result)
    if ($Code -eq 2) { Assert-Probe "$Name explicit gap" ($result.unanalysed.Count -gt 0) }
    return $result
}
function Write-Probe([string]$Path, [string]$Text) {
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Path)) | Out-Null
    [IO.File]::WriteAllText($Path, $Text)
}
function Assert-Bytes([string]$Name, [string]$Path, [string]$Expected) {
    $actual = [IO.File]::ReadAllBytes($Path)
    Assert-Probe $Name ([Linq.Enumerable]::SequenceEqual[byte]($actual,[Text.Encoding]::UTF8.GetBytes($Expected)))
}
try {
    $file = "$out/source/main.lite"
    Write-Probe $file $cases.format.before
    Copy-Item -LiteralPath "$out/lite.quality.toml" -Destination "$out/source/"
    $diff = Invoke-Probe format @('fmt',$file,'--diff') 1
    Assert-Bytes 'diff is read-only' $file $cases.format.before
    Assert-Probe 'original edit groups' ($diff.changeSet.files.Count -eq 1 -and $diff.changeSet.files[0].edits.Count -gt 0)
    $null = Invoke-Probe check @('fmt',$file,'--check') 1
    $applied = Invoke-Probe apply @('fmt',$file,'--apply') 0
    Assert-Probe 'new format snapshot' ($applied.applied -and $applied.snapshot -ne $applied.resultSnapshot)
    Assert-Bytes 'formatted UTF-8 BOM, CRLF, comments, spelling' $file $cases.format.after
    $again = Invoke-Probe again @('fmt',$file,'--apply') 0
    Assert-Probe 'format fixed point' (!$again.applied -and $again.changeSet.files.Count -eq 0)
    foreach ($item in $cases.blocked.GetEnumerator()) {
        $f = "$out/$($item.Key)/main.lite"
        Write-Probe $f $item.Value
        $null = Invoke-Probe $item.Key @('fmt',$f,'--apply') 2
        Assert-Bytes "$($item.Key) unchanged" $f $item.Value
    }
    $f = "$out/frozen/main.lite"
    Write-Probe $f 'int Main(){return 0;}'
    $null = Invoke-Probe frozen @('fmt',$f,'--apply') 2
    Assert-Bytes 'frozen unchanged' $f 'int Main(){return 0;}'
    $f = "$out/bad.lite"
    [IO.File]::WriteAllBytes($f,[byte[]]@(255,128))
    $null = Invoke-Probe bad @('fmt',$f,'--apply') 2
    Assert-Probe 'invalid bytes unchanged' ([Convert]::ToHexString([IO.File]::ReadAllBytes($f)) -eq 'FF80')
    foreach ($item in $cases.rules.GetEnumerator()) {
        $id = $item.Key
        $desc = Invoke-Probe "$id-info" @('explain',$id) 0
        Assert-Probe "$id catalog" ($desc.rule -eq $id -and $desc.version -eq 1 -and $desc.scope)
        $testRule = $id.StartsWith('L4')
        if ($testRule -and $ProductOnly) { continue }
        foreach ($i in 0..2) {
            $dir = "$out/$id-$i"
            $f = "$dir/main.lite"
            if ($testRule) {
                Write-Probe "$dir/src/app/main.lite" 'int Main(){return 0;}'
                Write-Probe "$dir/lite.toml" "[project]`nname = `"cases`"`nsource = `"src`"`n[targets]`napp = `"app`"`n"
                Write-Probe "$dir/lite.test.toml" "[test]`nroot = `"tests`"`ntarget = `"app`"`n[integration]`n`"integration/sample.test.lite`" = `"sample`"`n"
                $f = "$dir/tests/integration/sample.test.lite"
                $inputText = "import std.test as testing;`n" + $item.Value[$i]
                $cmd = @('lint','--project',"$dir/lite.toml")
            } else {
                $inputText = $item.Value[$i]
                $cmd = @('lint',$f)
            }
            Write-Probe $f $inputText
            $expected = @(1,0,2)[$i]
            if ($id -eq 'L5001' -and $i -eq 1) { $expected = 1 }
            $r = Invoke-Probe "$id-$i" $cmd $expected
            Assert-Bytes "$id-$i read only" $f $inputText
            $hits = @($r.findings | Where-Object rule -eq $id)
            Assert-Probe "$id-$i trigger" ($hits.Count -eq [int]($i -eq 0))
            if ($i -eq 0) {
                Assert-Probe "$id bytes" ($hits[0].end -gt $hits[0].start -and $hits[0].end -le [Text.Encoding]::UTF8.GetByteCount($inputText))
                if ($testRule) {
                    Assert-Probe "$id test ownership" ($hits[0].file -eq 'tests/integration/sample.test.lite' -and $hits[0].targets[0] -eq 'app')
                    $product = "$dir/src/app/main.lite"
                    Write-Probe $product 'int Main(){var n=1;return n;}'
                    $review = Invoke-Probe "$id-apply" ($cmd + @('--fix','--apply')) 1
                    Assert-Probe "$id unresolved warning remains" ($review.applied -and $review.remaining -eq 1)
                    Assert-Bytes "$id test unchanged" $f $inputText
                    Assert-Bytes "$id product only" $product 'int Main(){let n=1;return n;}'
                }
            }
        }
    }
    Write-Probe $file $cases.batch.before
    $preview = Invoke-Probe preview @('lint',$file,'--fix') 1
    Assert-Probe 'two automatic edits' ($preview.changeSet.files[0].edits.Count -eq 2)
    Assert-Bytes 'preview read only' $file $cases.batch.before
    $null = Invoke-Probe batch @('lint',$file,'--fix','--apply') 0
    Assert-Bytes 'only redundant scalar permissions removed' $file $cases.batch.after
    $again = Invoke-Probe repeat @('lint',$file,'--fix','--apply') 0
    Assert-Probe 'batch fixed point' (!$again.applied -and $again.changeSet.files.Count -eq 0)
    Write-Probe $file $cases.resource.before
    $null = Invoke-Probe resource @('lint',$file,'--fix','--apply') 0
    Assert-Bytes 'pub, move, throws, mutable receiver and error branch retained' $file $cases.resource.after
    $null = Invoke-Probe fmtresource @('fmt',$file,'--apply') 0
    $first = (Get-FileHash -LiteralPath $file).Hash
    foreach ($round in 1..3) {
        $null = Invoke-Probe "cycle-$round-lint" @('lint',$file,'--fix','--apply') 0
        $null = Invoke-Probe "cycle-$round-fmt" @('fmt',$file,'--apply') 0
        Assert-Probe "no oscillation $round" ((Get-FileHash -LiteralPath $file).Hash -eq $first)
    }
    $manifest = "$out/pair/lite.toml"
    $left = "$out/pair/src/left/main.lite"
    $right = "$out/pair/src/right/main.lite"
    $common = "$out/pair/src/common/value.lite"
    Write-Probe $manifest "[project]`nname = `"pair`"`nsource = `"src`"`n[targets]`nleft = `"left`"`nright = `"right`"`n"
    Write-Probe $left 'import common; int Main(){return common.Value();}'
    Write-Probe $right 'import common; int Main(){return common.Value()+1;}'
    Write-Probe $common 'pub int Value(){var n=4; return n;}'
    $pair = Invoke-Probe pair @('lint','--project',$manifest,'--fix','--apply') 0
    Assert-Probe 'two owners one original edit' ($pair.targets.Count -eq 2 -and $pair.findings[0].targets.Count -eq 2 -and $pair.changeSet.files.Count -eq 1)
    Assert-Bytes 'shared file repaired once' $common 'pub int Value(){let n=4; return n;}'
    $null = Invoke-Probe partial @('fmt','--project',$manifest,'--target','left','--apply') 2
    $broken = 'int Main(){return Unknown();}'
    Write-Probe $right $broken
    $null = Invoke-Probe otherTarget @('fmt','--project',$manifest,'--apply') 2
    Assert-Bytes 'broken sibling prevents all writes' $left 'import common; int Main(){return common.Value();}'
    Write-Probe $right 'import common; int Main(){return common.Value()+1;}'
    $pairFmt = Invoke-Probe pairFmt @('fmt','--project',$manifest,'--all-targets','--apply') 0
    Assert-Probe 'multi-file transaction' ($pairFmt.applied -and $pairFmt.changeSet.files.Count -eq 3)
    $null = Invoke-Probe pairStable @('fmt','--project',$manifest,'--check') 0
    $expired = "int Main(){`nvar n=1; // lite:allow L1002 owner=team review=0 reason=expired`nreturn n;}"
    Write-Probe $file $expired
    $x = Invoke-Probe expired @('lint',$file) 1
    Assert-Probe 'expired review cannot mask the original risk' ($x.findings.rule -contains 'L1002' -and $x.findings.rule -contains 'L5001')
    Write-Probe $file $cases.batch.after
    Write-Probe "$out/source/lite.quality.toml" 'version = 0'
    $null = Invoke-Probe weakened @('fmt',$file,'--apply') 2
    Assert-Bytes 'changed policy cannot grant permission' $file $cases.batch.after
} finally {
    $record | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath "$out/record.json"
}
if ($record.first_difference) { throw "First difference $($record.first_difference)" }
Write-Output "$($record.checks.Count) checks passed, ProductOnly=$ProductOnly"
