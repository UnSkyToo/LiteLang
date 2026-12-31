#requires -Version 7.4
# Reconcile each target with one existing verify.ps1 run. Never mix runs.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Kit,
    [Parameter(Mandatory)][string]$InputRun,
    [string]$Run = [guid]::NewGuid().ToString('N')
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repository = (Get-Item "$PSScriptRoot/../../..").FullName
$kit = (Get-Item -LiteralPath $Kit).FullName
foreach ($label in $Run,$InputRun) {
    if ($label -notmatch '^[a-zA-Z0-9_-]+$') { throw 'Invalid run identifier' }
}
$src = "$repository/target/v08/M/verify/$InputRun"
$out = (New-Item -ItemType Directory "$repository/target/v08/M/targets/$Run").FullName
$items = [Collections.Generic.List[object]]::new()
$commands = [Collections.Generic.List[object]]::new()
$record = [ordered]@{source=(Get-FileHash "$src/record.json").Hash; inputRun=$InputRun;
    lite=(Get-FileHash "$kit/lite.exe").Hash; checker=(Get-FileHash "$kit/checker.exe").Hash;
    targets=$items; commands=$commands; status='failed'}

function Invoke-QualityReference([string]$Name,[string]$Program,[string[]]$Arguments,[int]$Exit) {
    $commands.Add(@{name=$Name; program=$Program; arguments=$Arguments; expected=$Exit})
    & "$kit/$Program.exe" @Arguments > "$out/$Name.json" 2> "$out/$Name.err"
    $commands[-1].observed = $LASTEXITCODE
    if ($LASTEXITCODE -ne $Exit) { throw "$Name exit $LASTEXITCODE" }
    return (Get-Content "$out/$Name.json" -Raw | ConvertFrom-Json -AsHashtable -Depth 100)
}

try {
    $evidence = Get-Content "$src/record.json" -Raw | ConvertFrom-Json -AsHashtable
    if ($evidence.status -ne 'passed' -or ($evidence.actions | Where-Object label -eq 'deps').executor -ne $record.lite) {
        throw 'Unexpected executor or incomplete input run'
    }
    $arch = Get-Content "$src/arch--base.json" -Raw | ConvertFrom-Json -AsHashtable
    $variant = Get-Content "$src/api-base-variant.json" -Raw | ConvertFrom-Json -AsHashtable
    $project = "$src/base/lite.toml"
    $clients = [Collections.Generic.HashSet[string]]::new()
    $total = 0
    $instances = 0
    foreach ($target in $arch.inventory.targets) {
        $select = @('--project',$project,'--target',$target)
        $deps = Invoke-QualityReference "$target-deps" lite (@('deps')+$select+@('--json','--json-version','2')) 0
        $expected = @($deps.result.modules | ForEach-Object {
            $from=$_.module
            foreach ($edge in $_.imports) { "$from/$($edge.path)/$($edge.file)/$($edge.start)" }
        })
        $imports = @($arch.imports | Where-Object {$target -in $_.targets} |
            ForEach-Object { "$($_.from)/$($_.to)/$($_.site.file)/$($_.site.start)" })
        if (Compare-Object $expected $imports -CaseSensitive) { throw "$target import graph" }
        $count = Invoke-QualityReference "$target-count" checker ($select+@('--count-only')) 0
        $calls = ($arch.calls | Where-Object target -eq $target | Measure-Object count -Sum).Sum
        $files = @($arch.inventory.files | Where-Object {$target -in $_.targets})
        if ($files.Count -ne $count.files -or $calls -gt $count.counts.CallEdge -or $count.truncated -or
            $count.blocked -or $count.errors -or $count.counts.Effects -ne $count.counts.Instance) { throw "$target checker" }
        $total += $count.counts.CallEdge
        $instances += $count.counts.Instance
        $rejected = Invoke-QualityReference "$target-client" lite @('check','--project',"$src/variant/lite.toml",
            '--target',$target,'--json','--json-version','2') 1
        foreach ($issue in $rejected.diagnostics) {
            if ($issue.code -ne 'E0701') { throw "$target unexpected diagnostic" }
            [void]$clients.Add("$($issue.primary.file)@$($issue.primary.start)..$($issue.primary.end)")
        }
        $items.Add([ordered]@{target=$target; files=$count.files; imports=$imports.Count; modules=$deps.result.modules.Count;
            instances=$count.counts.Instance; calls=$calls; edges=$count.counts.CallEdge; oldClients=$rejected.diagnostics.Count})
    }
    $merged = Invoke-QualityReference merged checker @('--project',$project,'--all-targets','--count-only') 0
    $g = $arch.inventory
    if ($merged.counts.CallEdge -ne $total -or $merged.counts.Instance -ne $instances -or $instances -ne $g.instances -or
        $total -ne ($g.callEdges + $g.addressEdges + $g.linkOnlyEdges + $g.unresolvedCalls)) { throw 'Merged instance graph' }
    $sites = @($variant.diagnostics | ForEach-Object { "$($_.primary.file)@$($_.primary.start)..$($_.primary.end)" })
    if (Compare-Object @($clients) $sites -CaseSensitive) { throw 'Merged old clients' }
    $record.status='passed'
} catch {
    $record.first_difference = $_.Exception.Message
    $record.location = $_.ScriptStackTrace
    throw
} finally {
    $record | ConvertTo-Json -Depth 8 | Set-Content "$out/record.json"
}
$out
