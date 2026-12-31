#requires -Version 7.4
# Verify a trusted, unpacked SDK. -ProbeCompiler uses a separate C0 compiler for
# development and cannot establish an integrated SDK result.
param(
    [Parameter(Mandatory)][string]$Kit,
    [Parameter(Mandatory)][string]$Destination,
    [string]$ProbeCompiler
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$kitPath = (Resolve-Path -LiteralPath $Kit).Path
$query = Join-Path $kitPath lite.exe
$lite = $query
if ($ProbeCompiler) { $lite = (Resolve-Path -LiteralPath $ProbeCompiler).Path }
if (Test-Path -LiteralPath $Destination) { throw 'Destination already exists' }
$dir = (New-Item -ItemType Directory -Path $Destination).FullName
$utf8 = [Text.UTF8Encoding]::new($false,$true)
Copy-Item $PSCommandPath $dir
Copy-Item "$PSScriptRoot/../../../tests/v08/knowledge/oracle.json" $dir
function Invoke-Record([string]$name,[string]$tool,[int]$code,[string[]]$arguments) {
    @($tool) + $arguments | ConvertTo-Json -AsArray -Compress | Add-Content commands.jsonl
    & $tool @arguments > "$name.json" 2> "$name.err"
    $actual = $LASTEXITCODE
    if ($actual -ne $code -or (Get-Item "$name.err").Length) { throw "$name exit $actual (expected $code)" }
    return Get-Content "$name.json" -Raw -Encoding utf8 | ConvertFrom-Json
}
function Assert-SameBytes([string]$file,[string]$text) {
    $raw = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $file).Path)
    if ([Convert]::ToHexString($raw) -cne [Convert]::ToHexString($utf8.GetBytes($text))) { throw "Bytes $file" }
}
function Assert-Failure([string]$name,[string]$reason) {
    $record = Invoke-Record $name $copy 2 @('learn','--topic','binary-io','--json')
    if ($record.ok -or $record.records -or $record.status -cne $reason) { throw "Accepted $name" }
}
Push-Location $dir
try {
    Get-FileHash $query,$lite | ConvertTo-Json > tools.json
    & $lite --version > version.txt
    $version = if ($ProbeCompiler) {'lite 0.7.0'} else {'lite 0.8.0'}
    if ($LASTEXITCODE -or (Get-Content version.txt) -cne $version) { throw 'Unexpected version' }
    if (!$ProbeCompiler) {
        & $lite --help > help.txt
        if ($LASTEXITCODE -or !(Select-String -Quiet -Path help.txt -Pattern 'first-program') -or
            !(Select-String -Quiet -Path help.txt -Pattern 'capabilities')) { throw 'Discovery' }
        $null = Invoke-Record capabilities $lite 0 @('capabilities','--json')
    }
    foreach ($page in 'docs/spec/README.md','docs/guide/README.md','knowledge/bootstrap.md') {
        $source = Join-Path $kitPath $page
        foreach ($link in [regex]::Matches([IO.File]::ReadAllText($source),'\]\(([^)]+)\)')) {
            $relative = $link.Groups[1].Value
            $target = [IO.Path]::GetFullPath($relative,(Split-Path $source))
            if (!$target.StartsWith("$kitPath\",[StringComparison]::OrdinalIgnoreCase) -or
                !(Test-Path -LiteralPath $target -PathType Leaf)) { throw "Broken link $relative" }
        }
    }
    $index = Invoke-Record index $query 0 @('learn','--index','--json')
    $null = Invoke-Record export $query 0 @('learn','--export','--json')
    $manifest = (Get-FileHash "$kitPath/knowledge/manifest.json").Hash.ToLowerInvariant()
    if ($index.entries.Count -ne 26 -or $index.verification -cne 'unverified' -or
        (Get-FileHash index.json).Hash -ne $manifest -or (Get-FileHash export.json).Hash -ne $manifest) {
        throw 'Index rebuild'
    }
    foreach ($link in $index.attachments) {
        if ((Get-FileHash "$kitPath/$($link.file)").Hash -ne $link.sha256) { throw "Attachment $($link.file)" }
    }
    foreach ($rule in Get-Content -Raw oracle.json | ConvertFrom-Json) {
        $id = $rule.id
        $doc = Invoke-Record $id $query 0 @('spec',$id,'--json')
        $item = $doc.records[0]
        if ($doc.records.Count -ne 1 -or !$doc.ok -or $doc.summaries -or $doc.manifest_sha256 -cne $manifest -or
            $item.rule.id -cne $id -or $item.rule.topic -cne $rule.topic -or !$item.rule.migration) { throw "Rule $id" }
        foreach ($kind in 'positive','negative') {
            $sample = $item.$kind
            $source = Join-Path $kitPath $sample.file
            Assert-SameBytes $source $sample.source
            if ($sample.sha256 -ne (Get-FileHash $source).Hash -or
                ($item.rule.$kind | ConvertTo-Json -Compress) -cne ($rule.$kind | ConvertTo-Json -Compress)) { throw "Rule $kind $id" }
        }
    }
    foreach ($id in 'binary.read-u16','binary.subview','binary.unhandled','ast.cross-tree','arithmetic.divide',
        'binary.checked','io.linked','binary.boundary','migration.program.entry','evidence.library.read-u16',
        'program.entry.ok','program.entry.fail','status.historical','status.unsupported','status.experimental',
        'status.unverified','status.conflict','status.stale','std.binary.ReadU16LE','E0801','unhandled_error') {
        $set = Invoke-Record "id-$id" $query 0 @('learn','--id',$id,'--json')
        if (!$set.ok -or $set.verification -cne 'unverified' -or !$set.records.Count) { throw "Missing $id" }
        if ($id -in 'E0801','unhandled_error' -and $set.records.Count -ne 3) { throw 'Diagnostic cardinality' }
        if ($set.records[0].example) {
            if ($id -cne $set.records[0].example.id) { throw "Wrong ID $id" }
            Assert-SameBytes "$kitPath/$($set.records[0].file)" $set.records[0].source
        }
    }
    $hits = Invoke-Record search $query 0 @('learn','--search','借用','--json')
    if (!$hits.summaries -or 'ownership.moved' -cnotin $hits.records.id) { throw 'Keyword' }
    $unknown = Invoke-Record unknown $query 1 @('spec','historical.unknown','--json')
    if ($unknown.status -cne 'not_found') { throw 'Unknown identity' }
    $null = Invoke-Record overflow $query 2 @('learn','--id','Main','--max-bytes','2147483648')
    $null = Invoke-Record duplicate $query 2 @('learn','--id','Main','--index')
    $bin = @('learn','--topic','binary-io','--json','--max-bytes')
    $answer = Invoke-Record binary $query 0 ($bin + '4096')
    $size = (Get-Item binary.json).Length
    $null = Invoke-Record exact $query 0 ($bin + "$size")
    $short = Invoke-Record short $query 1 ($bin + "$($size-1)")
    if ($size -gt 4096 -or $short.ok -or $short.required -ne $size -or $short.next -cne 'library.read-u16' -or
        $short.records -or (Get-FileHash binary.json).Hash -ne (Get-FileHash exact.json).Hash) { throw 'Byte boundary' }
    & $query learn --topic binary-io --max-bytes 1 --json > tiny.out 2> tiny.err
    if ($LASTEXITCODE -ne 1 -or (Get-Item tiny.out).Length -or !(Get-Item tiny.err).Length) { throw 'Tiny budget' }

    # Reproduce -> explain -> repair -> recheck -> build -> run the reported executable.
    $first = Invoke-Record first $query 0 @('learn','--topic','first-program','--json')
    $lesson = $first.records[0]
    [IO.File]::WriteAllText("$dir/main.lite",$lesson.negative.source,$utf8)
    $check = @('check','main.lite','--no-gc','--json','--json-version','2')
    $bad = Invoke-Record before $lite 1 $check
    $d = $bad.diagnostics[0]
    if ($d.code -cne 'E0102' -or !$d.diagnostic_ref -or $bad.diagnostics_total -ne 1) { throw 'Broken entrance' }
    $refArgs = @('main.lite','--no-gc','--diagnostic',$d.diagnostic_ref,'--json')
    $explain = Invoke-Record explain $lite 1 (@('explain') + $refArgs)
    $context = Invoke-Record context $lite 1 (@('context') + $refArgs + @('--intent','fix','--max-bytes','8192'))
    foreach ($view in $explain,$context) {
        if ($view.result.diagnostic.diagnostic_ref -cne $d.diagnostic_ref -or
            $view.result.selected.start -ne 5 -or $view.result.selected.end -ne 9 -or $view.result.behavior_verified) {
            throw 'Inconsistent diagnosis'
        }
    }
    [IO.File]::WriteAllText("$dir/main.lite",$lesson.positive.source,$utf8)
    $stale = Invoke-Record stale-ref $lite 2 (@('explain') + $refArgs)
    if ($stale.ok -or $stale.result.diagnostic -or $stale.diagnostics[0].reason -cne 'stale_reference') { throw 'Accepted stale diagnostic' }
    $after = Invoke-Record after $lite 0 $check
    if (!$after.coverage.complete -or !$after.ok) { throw 'Incomplete' }
    $build = Invoke-Record build $lite 0 @('build','main.lite','--no-gc','--jobs','1','--no-cache','--linker','lld','--json')
    if (!$build.ok -or $build.publication -cne 'published' -or $build.output -cne $build.artifacts.exe -or
        !(Resolve-Path -LiteralPath $build.output).Path.StartsWith("$dir\",[StringComparison]::OrdinalIgnoreCase)) { throw 'Publication' }
    if ((Get-FileHash $build.output).Hash -ne $build.sha256.exe) { throw 'Artifact digest' }
    & $build.output > first.out 2> first.err
    $exit = $LASTEXITCODE
    $exit | Set-Content first.exit
    if ($exit -ne 42 -or (Get-Item first.out).Length -or (Get-Item first.err).Length) { throw 'Wrong program' }

    if (!$ProbeCompiler) {
        foreach ($id in 'binary.read-u16','binary.subview','binary.unhandled','ast.cross-tree') {
            $report = Invoke-Record "run-$id" $lite 0 @('test','--doc','--example',$id,'--json')
            if (!$report.ok -or $report.id -cne $id -or $report.status -cne 'passed' -or !$report.counted -or
                $report.firstDifference) { throw "Unverified doc $id" }
            $record = Get-Content "id-$id.json" -Raw | ConvertFrom-Json
            $example = $record.records[0].example
            if ($report.entry.digest -cne $example.digest) { throw "Wrong input $id" }
            if ($example.mode -eq 'run') {
                $p = $report.observed.process
                if ($p.exit -ne $example.expect.exit -or $p.truncated -or
                    $p.stdoutHex -ne [Convert]::ToHexString($utf8.GetBytes($example.expect.stdout)) -or
                    $p.stderrHex -ne [Convert]::ToHexString($utf8.GetBytes($example.expect.stderr))) { throw "Run $id" }
            }
        }
    }

    # Only damage the explicitly copied public members in a new location.
    $sandbox = (New-Item -ItemType Directory "离线 SDK").FullName
    $copy = "$sandbox/lite.exe"
    foreach ($file in @($index.attachments.file) + @('knowledge/manifest.json')) {
        $parent = Split-Path "$sandbox/$file"
        if (!(Test-Path -LiteralPath $parent)) { New-Item -ItemType Directory $parent | Out-Null }
        Copy-Item -LiteralPath "$kitPath/$file" "$sandbox/$file"
    }
    foreach ($rule in Get-Content -Raw oracle.json | ConvertFrom-Json) {
        $topic = $rule.topic
        foreach ($suffix in '.lite','.fail.lite') {
            $file = "knowledge/examples/$topic$suffix"
            if (!(Test-Path "$sandbox/knowledge/examples")) { New-Item -ItemType Directory "$sandbox/knowledge/examples" | Out-Null }
            Copy-Item "$kitPath/$file" "$sandbox/$file"
        }
    }
    Assert-Failure missing 'missing_attachment'
    New-Item -ItemType Directory "$sandbox/examples/docs" | Out-Null
    foreach ($entry in (Get-Content "$kitPath/docs/examples/manifest.json" -Raw | ConvertFrom-Json).examples) {
        Copy-Item -LiteralPath "$kitPath/examples/docs/$($entry.file)" "$sandbox/examples/docs/"
    }
    $ruleFile = "$sandbox/docs/spec/rules.json"
    $rulesText = [IO.File]::ReadAllText($ruleFile)
    [IO.File]::WriteAllText($ruleFile,$rulesText.Replace('"id":"program.entry"','"id":"historical.entry"'),$utf8)
    Assert-Failure historical 'rule_identity'
    [IO.File]::WriteAllText($ruleFile,$rulesText.Replace('"id":"program.entry"','"id":"program.entry","experimental":true'),$utf8)
    Assert-Failure experimental 'rule_identity'
    [IO.File]::WriteAllText($ruleFile,$rulesText,$utf8)
    'PRIVATE_CANARY_K' | Set-Content "$sandbox/knowledge/private.txt"
    $null = Invoke-Record relocated $copy 0 @('learn','--export','--json')
    if ((Get-FileHash relocated.json).Hash -ne $manifest) { throw 'Path or ambient data leaked' }
    $null = Invoke-Record private $copy 1 @('learn','--search','PRIVATE_CANARY_K','--json')
    $changed = "$sandbox/std/binary.lite"
    $original = [IO.File]::ReadAllText($changed)
    $note = "// annotation changed" + [char]10
    [IO.File]::WriteAllText($changed,$note + $original,$utf8)
    Assert-Failure annotation 'stale_or_digest_mismatch'
    $edited = Invoke-Record comment $copy 0 @('learn','--export','--json')
    $span = $answer.records[0].declaration
    $newSpan = $edited.attachments | Where-Object file -CEQ 'std/binary.lite'
    if ($utf8.GetString($utf8.GetBytes($original),$span.start,$span.end-$span.start) -cne 'ReadU16LE' -or
        $newSpan.start -ne $span.start + $utf8.GetByteCount($note)) { throw 'Stale declaration position' }
    $body = $original.Replace('256 * data[offset + 1]','255 * data[offset + 1]')
    if ($body -ceq $original) { throw 'Review the implementation mutation' }
    [IO.File]::WriteAllText($changed,$body,$utf8)
    Assert-Failure implementation 'stale_or_digest_mismatch'
    $new = Invoke-Record changed $copy 0 @('learn','--export','--json')
    if ((Get-FileHash changed.json).Hash -eq $manifest -or $new.verification -cne 'unverified') { throw 'Reused result' }
    $delta = foreach ($item in $new.entries) {
        $prior = $index.entries | Where-Object { $_.index.id -ceq $item.index.id }
        if ($prior.sha256 -cne $item.sha256) { $item.index.id }
    }
    if (@($delta).Count -ne 1 -or $delta -cne 'library.read-u16') { throw 'Dependency invalidation' }
    [IO.File]::WriteAllText($changed,$original.Replace('ReadU16LE','StaleRead'),$utf8)
    Assert-Failure signature 'conflict'
    [IO.File]::WriteAllText($changed,$original,$utf8)
    Add-Content "$sandbox/examples/docs/read-u16.lite" '// stale'
    Assert-Failure digest 'digest_mismatch'
    Copy-Item "$kitPath/examples/docs/read-u16.lite" "$sandbox/examples/docs/read-u16.lite" -Force
    Add-Content "$sandbox/knowledge/manifest.json" ' '
    Assert-Failure corrupt 'stale_or_digest_mismatch'
    [ordered]@{probe=[bool]$ProbeCompiler; manifest=$manifest; rules=18; documents=8; binaryBytes=$size; exit=$exit} |
        ConvertTo-Json > result.json
} catch {
    $_ | Out-String | Set-Content first-difference.txt
    throw
} finally { Pop-Location }
