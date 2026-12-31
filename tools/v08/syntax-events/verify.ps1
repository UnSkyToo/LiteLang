#requires -Version 7.4
# This independent harness compares real stdin/stdout bytes and hand-authored
# trees. It never uses either parser to regenerate a golden file.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Parser,
    [Parameter(Mandatory)] [string] $Previous,
    [Parameter(Mandatory)] [string] $Out
)
$ErrorActionPreference = 'Stop'
$Parser = (Resolve-Path -LiteralPath $Parser).Path
$Previous = (Resolve-Path -LiteralPath $Previous).Path
if ($Parser -eq $Previous) { throw 'Supply separate candidate and v0.7.0 parser executables' }
if (Test-Path -LiteralPath $Out) { throw "Output already exists: $Out" }
$run = (New-Item -ItemType Directory -Path $Out).FullName
Copy-Item -Recurse -LiteralPath "$PSScriptRoot/../../../tests/v08/syntax-events" -Destination "$run/fixtures"
Copy-Item -LiteralPath $PSCommandPath -Destination "$run/verify.ps1"
Get-FileHash -LiteralPath $Parser,$Previous | ConvertTo-Json > "$run/tools.json"
$utf8 = [Text.UTF8Encoding]::new($false,$true)
$stats = [Collections.Generic.List[object]]::new()

function Assert-Event([bool] $Condition, [string] $Detail) {
    if (!$Condition) { throw $Detail }
}

function Compare-Events([object[]] $Rows, [object[]] $Expected) {
    Assert-Event ($Rows.Count -eq $Expected.Count) "Expected $($Expected.Count) rows, got $($Rows.Count)"
    for ($i = 0; $i -lt $Rows.Count; $i++) {
        $a = ConvertTo-Json -InputObject $Rows[$i] -Depth 20 -Compress
        $b = ConvertTo-Json -InputObject $Expected[$i] -Depth 20 -Compress
        Assert-Event ([System.Text.Json.Nodes.JsonNode]::DeepEquals(
            [System.Text.Json.Nodes.JsonNode]::Parse($a),
            [System.Text.Json.Nodes.JsonNode]::Parse($b))) "Row $i expected $b, got $a"
    }
}

function Read-Projection([string] $Id, [byte[]] $Data, [int] $Version, [int] $Exit,
                         [string[]] $Options = @(), [string] $Tool = $Parser, [string] $ErrorText = '') {
    $dir = (New-Item -ItemType Directory -Path "$run/$Id").FullName
    [IO.File]::WriteAllBytes("$dir/input.bin", $Data)
    [ordered]@{ tool=$Tool; args=$Options; version=$Version; exit=$Exit } | ConvertTo-Json > "$dir/command.json"
    $start = @{
        FilePath=$Tool; WindowStyle='Hidden'; PassThru=$true
        RedirectStandardInput="$dir/input.bin"; RedirectStandardOutput="$dir/output.jsonl"
        RedirectStandardError="$dir/stderr.bin"
    }
    if ($Options.Count) { $start.ArgumentList = $Options }
    $proc = Start-Process @start
    if (!$proc.WaitForExit(15000)) {
        $proc.Kill($true)
        throw "$Id timed out"
    }
    $proc.WaitForExit()
    $status = $proc.ExitCode
    $status > "$dir/exit.txt"
    $proc.Dispose()
    $stderr = $utf8.GetString([IO.File]::ReadAllBytes("$dir/stderr.bin"))
    $outputText = $utf8.GetString([IO.File]::ReadAllBytes("$dir/output.jsonl"))
    Assert-Event ($status -eq $Exit) "$Id exit $status, expected $Exit. $stderr"
    Assert-Event ($stderr -ceq $ErrorText) "$Id stderr differs. $stderr"
    $stats.Add([ordered]@{ id=$Id; version=$Version; exit=$status; bytes=$Data.Length })
    if ($Exit -eq 2) {
        Assert-Event ($outputText.Length -eq 0) "$Id emitted a partial stream before refusal"
        return
    }
    Assert-Event ($outputText.EndsWith([char]10) -and !$outputText.Contains([char]13) -and
        !$outputText.StartsWith([char]0xfeff)) "$Id requires LF without BOM"
    $rows = @($outputText.Substring(0,$outputText.Length - 1).Split([char]10) |
        ForEach-Object { ConvertFrom-Json -InputObject $_ -AsHashtable -NoEnumerate })
    $sum = $rows[-1]
    $nodes = @($rows | Where-Object event -eq Node)
    $errors = @($rows | Where-Object event -eq Diagnostic)
    $expectedStatus = if ($Exit -eq 0) {'ok'} else {'error'}
    Assert-Event ($sum.event -ceq 'Summary' -and $sum.version -eq $Version -and $sum.status -ceq $expectedStatus -and
        $sum.bytes -eq $Data.Length -and $sum.nodes -eq $nodes.Count -and $sum.errors -eq $errors.Count -and
        !$sum.truncated -and $rows.Count -eq 1 + $nodes.Count + $errors.Count) "$Id inconsistent Summary"
    $pending = [int]($nodes.Count -gt 0)
    $inErrors = $false
    foreach ($row in $rows) {
        if ($row.event -eq 'Diagnostic') { $inErrors = $true }
        if ($row.event -eq 'Summary') { continue }
        Assert-Event ($row.start -ge 0 -and $row.start -le $row.end -and $row.end -le $Data.Length) "$Id bad span"
        if ($row.event -eq 'Node') {
            Assert-Event (!$inErrors -and $pending -gt 0 -and $row.children -ge 0) "$Id invalid subtree"
            $pending += $row.children - 1
        }
    }
    Assert-Event ($pending -eq 0) "$Id unfinished subtree"
    return $rows
}

function Test-NewProjection([string] $Id, [byte[]] $Data, [int] $Exit = 0) {
    $auto = @(Read-Projection "$Id-auto" $Data 4 $Exit)
    $v4 = @(Read-Projection "$Id-v4" $Data 4 $Exit @('--events-version','4'))
    Compare-Events $v4 $auto
    Read-Projection "$Id-refuse" $Data 3 2 @('--events-version','3') $Parser ("parser: syntax requires --events-version 4" + [char]10)
    return $auto
}

function Test-LegacyProjection([string] $Id, [byte[]] $Data, [int] $Exit = 0) {
    $old = @(Read-Projection "$Id-c0" $Data 3 $Exit @() $Previous)
    $auto = @(Read-Projection "$Id-auto" $Data 3 $Exit)
    $v3 = @(Read-Projection "$Id-v3" $Data 3 $Exit @('--events-version','3'))
    Compare-Events $auto $old
    Compare-Events $v3 $old
    $old[-1].version = 4
    $v4 = @(Read-Projection "$Id-v4" $Data 4 $Exit @('--events-version','4'))
    Compare-Events $v4 $old
    return $v4
}

try {
    foreach ($id in 'declarations','recovery') {
        $data = [IO.File]::ReadAllBytes("$run/fixtures/$id.lite")
        $expected = Get-Content "$run/fixtures/$id.json" -Raw -Encoding utf8 | ConvertFrom-Json -AsHashtable
        $rows = @(Test-NewProjection $id $data ([int]($id -eq 'recovery')))
        Compare-Events $rows $expected
    }
    $legacy = [IO.File]::ReadAllBytes("$run/fixtures/legacy.lite")
    Test-LegacyProjection legacy $legacy | Out-Null
    Test-LegacyProjection empty ([byte[]]@()) | Out-Null
    Test-LegacyProjection old-error ($utf8.GetBytes('int Main() { return 1 + ; }')) 1 | Out-Null
    $bad = @(Test-LegacyProjection invalid-utf8 ([byte[]]@(47,47,255,13,10,65)) 1)
    Compare-Events $bad @(
        @{event='Diagnostic';code='E0000';start=2;end=3;recovery='stop'},
        @{event='Summary';version=4;status='error';bytes=6;nodes=0;errors=1;truncated=$false}
    )
    $samples = [ordered]@{
        'const'='const int N = 4;'
        'local'='void F() { const int X = 2; }'
        'metadata'='@Derive(EnumName) enum E { A }'
        'case'='case a(1) test void Check(int x) {}'
        'test'='test void Check() {}'
        'property'='property void Check() {}'
        'bench'='bench void Check() {}'
        'integer'='int F() { return 1_000; }'
        'suffix'='u64 F() { return 42u64; }'
        'base'='int F() { return 0xff; }'
        'bits'='int F() { return ~1 | 2 ^ 3 & 4 >> 1 << 2; }'
    }
    foreach ($item in $samples.GetEnumerator()) {
        Test-NewProjection $item.Key ($utf8.GetBytes($item.Value)) | Out-Null
    }
    $prefix = '/// 中文 @Derive(EnumName)' + [char]13 + [char]10
    $rows = @(Test-NewProjection 'crlf' ($utf8.GetBytes($prefix + 'const int X = 1;')))
    Assert-Event ($rows[1].start -eq $utf8.GetByteCount($prefix) -and $rows[1].kind -ceq 'Const') 'documentation span'
    Test-NewProjection 'late' ($utf8.GetBytes(('void F() {}' * 512) + 'const int N = 1;')) | Out-Null
    $fatal = @(Test-NewProjection 'bad-number' ($utf8.GetBytes('int F() { return 42u33; }')) 1)
    Assert-Event ($fatal[-2].code -ceq 'E0015' -and $fatal[-2].recovery -ceq 'stop') 'numeric lexical error'
    $i = 0
    foreach ($badArgs in '--events-version','--events-version 2','--events-version 5','--events-version 04',
             '--events-version 3 --events-version 4','--unknown 4') {
        Read-Projection "usage-$i" $legacy 0 2 $badArgs.Split(' ') $Parser ('usage: parser [--events-version 3|4]' + [char]10)
        $i++
    }
    [ordered]@{ok=$true; invocations=$stats.Count; cases=$stats} | ConvertTo-Json -Depth 5 > "$run/result.json"
    "Syntax events passed $($stats.Count) invocations"
} catch {
    [ordered]@{ok=$false; first=$_.Exception.Message; trace=$_.ScriptStackTrace; cases=$stats} |
        ConvertTo-Json -Depth 5 > "$run/result.json"
    throw
}
