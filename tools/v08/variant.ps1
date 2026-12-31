#requires -Version 7.0
# A60 public case. Only a disposable copy of one frozen emitter may change.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Chain,
    [Parameter(Mandatory)][string]$SourceHash,
    [Parameter(Mandatory)][string]$ParentHash,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Get-Item -LiteralPath "$PSScriptRoot/../..").FullName
$base = (Get-Item -LiteralPath $Chain).FullName
$run = (New-Item -ItemType Directory -Path $Destination).FullName
$manifest = "$base/input.json"
$parent = "$base/C2/record.json"
if ((Get-FileHash -LiteralPath $manifest).Hash -ne $SourceHash -or
    (Get-FileHash -LiteralPath $parent).Hash -ne $ParentHash) { throw 'Unapproved parent' }
$spec = Get-Content -Raw -LiteralPath $manifest | ConvertFrom-Json -AsHashtable -Depth 60
$name = 'selfhost/src/backend/mir_builtin_numeric.lite'
$before = 'icmp sgt i{source} {input}, {MMaximum(to)}'
$after = 'icmp sge i{source} {input}, {MMaximum(to)}'
$file = "$run/S/$name"
foreach ($key in $spec.files.Keys) {
    if ($key.Contains('..') -or $key -cnotmatch '^[a-zA-Z0-9_][a-zA-Z0-9_./-]*$') { throw "Unsafe path $key" }
    $original = "$base/S/$key"
    if ((Get-FileHash -LiteralPath $original).Hash -ne $spec.files[$key]) { throw "Changed $key" }
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName("$run/S/$key"))
    [IO.File]::Copy($original,"$run/S/$key")
}
$text = [IO.File]::ReadAllText($file)
if ($text.Split($before,[StringSplitOptions]::None).Length -ne 2) { throw 'Expected one narrowing upper bound' }
[IO.File]::WriteAllText($file,$text.Replace($before,$after))
$new = "$run/input.json"
$hash = & "$root/bootstrap/inputs.ps1" -Source "$run/S" -Runtime "$base/runtime" -Destination $new -Public @($spec.files.Keys)
$changed = Get-Content -Raw -LiteralPath $new | ConvertFrom-Json -AsHashtable -Depth 60
if ($hash -eq $SourceHash -or $changed.files[$name] -eq $spec.files[$name]) { throw 'No effective mutation' }
$normalized = [IO.File]::ReadAllText($new).Replace($changed.files[$name],$spec.files[$name])
if ($normalized -cne [IO.File]::ReadAllText($manifest)) { throw 'Change outside the selected instruction' }
$plan = [ordered]@{base=$SourceHash; parent=$ParentHash; changed=$hash; file=$name; from=$before; to=$after}
[IO.File]::WriteAllText("$run/plan.json",($plan | ConvertTo-Json))
& "$PSScriptRoot/develop.ps1" -Task {
    & "$root/bootstrap/rebuild.ps1" -Stage Variant -Parent $parent -ParentHash $ParentHash -Audit -BaselineHash $SourceHash -Source "$run/S" -Manifest $new -ManifestHash $hash -Destination "$run/Variant"
    & "$root/bootstrap/rebuild.ps1" -Stage Restore -Parent $parent -ParentHash $ParentHash -Audit -Source "$base/S" -Manifest $manifest -ManifestHash $SourceHash -Destination "$run/Restore"
}
