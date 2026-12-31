#requires -Version 7.4
# Independent review driver. Every run gets fresh inputs, stdout and first failure.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Tool,
    [Parameter(Mandatory)][string]$Kit,
    [string]$Project,
    [switch]$Native,
    [string]$Run = [guid]::NewGuid().ToString('N')
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. "$PSScriptRoot/cases.ps1"
$repository = (Get-Item "$PSScriptRoot/../../..").FullName
$tool = (Get-Item -LiteralPath $Tool).FullName
$kit = (Get-Item -LiteralPath $Kit).FullName
$baseline = !$Project
if ($baseline) { $Project = "$kit/selfhost" }
$Project = (Get-Item -LiteralPath $Project).FullName
if ($Run -notmatch '^[a-zA-Z0-9_-]+$') { throw 'Invalid run identifier' }
$out = (New-Item -ItemType Directory "$repository/target/v08/M/verify/$Run").FullName
Copy-Item "$repository/tests/v08/quality/oracle.json" $out
$expect = Get-Content "$out/oracle.json" -Raw | ConvertFrom-Json -AsHashtable
$history = [Collections.Generic.List[object]]::new()
$record = [ordered]@{ tool=(Get-FileHash $tool).Hash; baseline=$baseline; native=[bool]$Native; actions=$history; status='failed' }

function Assert-QualityCase([bool]$Value,[string]$Message) {
    if (!$Value) { throw $Message }
}
function Invoke-QualityTool([string]$Label,[string]$Program,[string[]]$Arguments,[int]$Exit) {
    $row = [ordered]@{ label=$Label; arguments=$Arguments; expected=$Exit; executor=(Get-FileHash $Program).Hash }
    $history.Add($row)
    & $Program @Arguments > "$out/$Label.json" 2> "$out/$Label.err"
    $row.observed = $LASTEXITCODE
    Assert-QualityCase ($row.observed -eq $Exit) "$Label expected exit $Exit got $($row.observed)"
    return (Get-Content -Raw "$out/$Label.json" | ConvertFrom-Json -AsHashtable -Depth 100)
}
function Compare-QualityPair([string]$Command,[string]$From,[string]$To,[int]$Exit) {
    $options = @($Command,'--project',"$out/$To/lite.toml",'--json')
    if ($Command -eq 'arch') { $options += '--check' }
    if ($From) {
        $option = if ($Command -in 'diff','arch') { '--base' } else { '--compare' }
        $options += @($option,"$out/$From/lite.toml")
    }
    $r = Invoke-QualityTool "$Command-$From-$To" $tool $options $Exit
    Assert-QualityCase ($r.schema -ceq $expect.schema -and $r.ok -eq ($Exit -eq 0)) "$Command $To envelope"
    return $r
}
function Test-QualityLexer([string]$Variant) {
    $argsList = @('build','--project',"$out/$Variant/lite.toml",'--target','lexer','--jobs','1',
        '--profile','dev','--optimize','fast-build','--linker','lld','--no-cache','--no-gc','--json','--json-version','2')
    if ($baseline) {
        Copy-Item "$repository/bootstrap/L0-v08.txt" "$out/$Variant/lite.toolchain.lock"
        $argsList += '--locked'
    }
    $result = Invoke-QualityTool "build-$Variant" "$kit/native.exe" $argsList 0
    $program = $result.artifacts.exe
    $start = [Diagnostics.ProcessStartInfo]::new($program)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.WorkingDirectory = "$out/$Variant"
    $process = [Diagnostics.Process]::Start($start)
    try {
        $output = [IO.MemoryStream]::new()
        $read = $process.StandardOutput.BaseStream.CopyToAsync($output)
        $err = $process.StandardError.ReadToEndAsync()
        $process.StandardInput.BaseStream.Write([byte[]]$expect.input)
        $process.StandardInput.Close()
        if (!$process.WaitForExit(30000)) { $process.Kill($true); throw "$Variant timeout" }
        $read.GetAwaiter().GetResult() | Out-Null
        $actual = $output.ToArray()
        [IO.File]::WriteAllBytes("$out/lexer-$Variant.bin",$actual)
        $history.Add(@{ label="lexer-$Variant"; executor=(Get-FileHash $program).Hash; observed=$process.ExitCode })
        $wanted = $expect.lexer[$Variant]
        Assert-QualityCase ($process.ExitCode -eq $wanted[0] -and $err.Result -ceq '' -and
            [Convert]::ToHexString($actual) -ceq [Convert]::ToHexString([Text.Encoding]::UTF8.GetBytes($wanted[1]))) "$Variant protocol bytes"
    } finally { $process.Dispose() }
}

try {
    $arch = "$repository/selfhost/lite.arch.toml"
    Assert-QualityCase ((Get-FileHash $arch).Hash -eq $expect.b0.arch) 'Frozen policy changed'
    if ($baseline) {
        Assert-QualityCase ((Get-FileHash "$kit/SHA256SUMS").Hash -eq $expect.b0.inventory) 'Wrong SDK'
        foreach ($line in [IO.File]::ReadAllLines("$kit/SHA256SUMS")) {
            $sha,$path = $line.Split('  ',2,[StringSplitOptions]::None)
            if ($path.StartsWith('selfhost/') -or $path -in 'lite.exe','native.exe') {
                Assert-QualityCase ((Get-FileHash "$kit/$path").Hash -eq $sha) "Modified $path"
            }
        }
    }
    New-QualityPairs $out
    New-QualityInputs $Project $out $arch
    $null = Compare-QualityPair diff absent ok 2
    $r = Compare-QualityPair diff one two 0
    $calls = @($r.changes | Where-Object { $_.kind -eq 'call' -and $_.change -eq 'changed' })
    Assert-QualityCase ($calls.Count -eq 1 -and $calls[0].before.declaration -eq 'one.Value' -and
        $calls[0].after.declaration -eq 'two.Value') 'Unedited call rebound'
    $r = Compare-QualityPair arch ok bridge 1
    Assert-QualityCase ($r.policy.archChanged -and 'import.cycle' -in $r.findings.id -and
        ($r.findings | Where-Object id -eq 'frontend.platform').path -join '/' -eq 'syntax.scanner/relay/std.fs') 'Alias and transitive path'
    $r = Compare-QualityPair arch old old 0
    Assert-QualityCase ($r.findings[0].waived -and $r.exceptions[0].state -eq 'active') 'Exact exception'
    foreach ($name in 'replacement','broader','stale','expired') {
        $from = if ($name -eq 'expired') { 'expired' } else { 'old' }
        $r = Compare-QualityPair arch $from $name 1
        if ($name -eq 'expired') { Assert-QualityCase ($r.exceptions[0].state -eq 'expired') 'Expired exception' }
        else { Assert-QualityCase ($r.exceptions[0].state -eq 'stale') 'Stale exception' }
        if ($name -in 'replacement','broader') {
            Assert-QualityCase ($r.resolved[0].reason -eq 'std.io' -and @($r.findings | Where-Object {
                $_.reason -eq 'std.fs' -and $_.new -and $_.blocking }).Count -gt 0) 'Replacement violation'
        }
    }
    foreach ($name in 'reordered','private') {
        $r = Compare-QualityPair api api $name 1
        Assert-QualityCase ($r.publicRisk -and $r.changes[0].kind -eq 'api') 'Constructor or tag order lost'
    }
    $r = Compare-QualityPair api api default 0
    Assert-QualityCase (!$r.publicRisk -and $r.behavior -eq 'not_run' -and $r.changedFiles.Count -eq 1) 'Body-only default'
    $r = Compare-QualityPair quality api default 1
    Assert-QualityCase ($r.release -eq 'blocked' -and 'behavior' -in $r.gaps) 'Quality gap'
    $r = Compare-QualityPair arch '' base 0
    Assert-QualityCase (($r.inventory.targets -join ',') -ceq ($expect.targets -join ',')) 'Target inventory'
    $deps = Invoke-QualityTool deps "$kit/lite.exe" @('deps','--project',"$out/base/lite.toml",'--all-targets','--json','--json-version','2') 0
    $expectedEdges = @($deps.result.modules | ForEach-Object {
        $src=$_.module
        foreach ($edge in $_.imports) { "$src/$($edge.path)/$($edge.file)/$($edge.start)/$($edge.targets -join ',')" }
    })
    $observedEdges = @($r.imports | ForEach-Object { "$($_.from)/$($_.to)/$($_.site.file)/$($_.site.start)/$($_.targets -join ',')" })
    Assert-QualityCase (!(Compare-Object $expectedEdges $observedEdges -CaseSensitive)) 'Import mismatch'
    if ($baseline) {
        Assert-QualityCase ($r.inventory.modules -eq $expect.b0.modules -and $r.inventory.importCount -eq $expect.b0.imports -and
            $r.inventory.directCount -eq $expect.b0.distinct) 'Published graph'
    }
    $single = Invoke-QualityTool lexer-check "$kit/lite.exe" @('check','--project',"$out/variant/lite.toml",'--target','lexer','--json','--json-version','2') 1
    $all = Invoke-QualityTool all-check "$kit/lite.exe" @('check','--project',"$out/variant/lite.toml",'--all-targets','--json','--json-version','2') 1
    Assert-QualityCase ($single.diagnostics.Count -ge 1 -and $single.diagnostics.Count -lt $all.diagnostics.Count -and
        @($single.diagnostics | Where-Object code -ne 'E0701').Count -eq 0 -and
        @($all.diagnostics | Where-Object code -ne 'E0701').Count -eq 0) 'Old clients'
    if ($baseline) {
        Assert-QualityCase ($single.diagnostics.Count -eq $expect.b0.lexerE0701 -and
            $all.diagnostics.Count -eq $expect.b0.mergedE0701) 'Published consumers'
    }
    $r = Compare-QualityPair api base variant 1
    $clientSites = @($all.diagnostics | ForEach-Object { "$($_.primary.file)@$($_.primary.start)..$($_.primary.end)" })
    $reportedSites = @($r.diagnostics | ForEach-Object { "$($_.primary.file)@$($_.primary.start)..$($_.primary.end)" })
    Assert-QualityCase (!(Compare-Object $clientSites $reportedSites -CaseSensitive)) 'Old client locations'
    Assert-QualityCase ($r.publicRisk -and $r.diagnostics.Count -eq $all.diagnostics.Count -and
        'syntax.scanner.LexStep.NeedMore' -in $r.changes.subject) 'Extra variant'
    $r = Compare-QualityPair arch base import 1
    Assert-QualityCase ($r.changedFiles -join ',' -eq 'src/syntax/scanner/scan.lite') 'Unrelated changes'
    Assert-QualityCase ($r.findings.Count -eq 6 -and @($r.findings | Where-Object id -ne 'scanner.imports').Count -eq 0) 'Unused import acquired effects'
    $r = Compare-QualityPair diff base output 1
    $steps = @($r.findings | Where-Object { $_.id -eq 'scanner.output' -and $_.subject -eq 'syntax.scanner.Next' -and
        $_.reason -eq 'stdout' -and 'syntax.scanner.SkipTrivia' -in $_.path -and 'std.io.RawWrite' -in $_.path })
    Assert-QualityCase ($steps.Count -eq 6 -and !$r.publicRisk) 'Missing stdout propagation'
    $r = Compare-QualityPair diff base bom 0
    Assert-QualityCase (!$r.publicRisk -and $r.behavior -eq 'not_run' -and $r.protocol -eq 'not_run' -and
        $r.predictedTargets.Count -eq 6 -and $r.skippedTests -eq 0) 'BOM behavior or affected targets'
    if ($Native) {
        . "$repository/tools/toolchain/common.ps1"
        Enter-LiteMsvc | Out-Null
        foreach ($name in 'base','import','output','bom') { Test-QualityLexer $name }
    }
    $record.status='passed'
} catch {
    $record.first_difference=$_.Exception.Message
    $record.location=$_.ScriptStackTrace
    throw
} finally {
    $record | ConvertTo-Json -Depth 10 | Set-Content "$out/record.json"
}
$out
