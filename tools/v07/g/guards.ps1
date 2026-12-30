#requires -Version 7.0
# Failure injections use only new scratch directories and retained copies.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Chain, [Parameter(Mandatory)][string]$Destination)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
. "$PSScriptRoot/process.ps1"
$w = (Get-Item -LiteralPath $Chain).FullName
$out = (New-Item -ItemType Directory -Path $Destination).FullName
$receipt = "$w/C2/record.json"
$source = Get-Lite07Hash "$w/input.json"
$parent = Get-Lite07Hash $receipt
$base = Get-Content -Raw -LiteralPath $receipt | ConvertFrom-Json -AsHashtable -Depth 70
if ($base.status -ne 'complete' -or $base.source -cne $source -or $base.stage -cne 'C2') { throw 'Precondition C2' }
$default = @{ Stage='C3'; Source="$w/S"; Manifest="$w/input.json"; ManifestHash=$source; Parent=$receipt; ParentHash=$parent }
$cases = [Collections.Generic.List[object]]::new()
function Expect-Refusal([string]$Name, [hashtable]$Changes, [string]$Why) {
    $cfg = $default.Clone()
    foreach ($key in $Changes.Keys) { $cfg[$key] = $Changes[$key] }
    $cfg.Destination = "$out/$Name"
    $failure = ''
    try { $null = & "$root/bootstrap/rebuild.ps1" @cfg }
    catch { $failure = $_.Exception.Message }
    $item = [ordered]@{ name=$Name; args=$cfg; expected=$Why; actual=$failure }
    $cases.Add($item)
    Write-Lite07Json "$out/cases.json" $cases
    if ($failure -notmatch $Why -or (Test-Path "$out/$Name/log/prepare/command.json") -or
        (Test-Path "$out/$Name/install")) { throw "Wrong failure for $Name ($failure)" }
    if ((Get-Lite07Hash $receipt) -cne $parent -or (Get-Lite07Hash "$w/input.json") -cne $source) {
        throw "Failure changed a frozen input $Name"
    }
}
function Test-Receipt([string]$Name, [scriptblock]$Edit, [string]$Why) {
    $copy = Get-Content -Raw -LiteralPath $receipt | ConvertFrom-Json -AsHashtable -Depth 70
    & $Edit $copy
    $changed = "$out/$Name.json"
    Write-Lite07Json $changed $copy
    Expect-Refusal $Name @{ Parent=$changed; ParentHash=(Get-Lite07Hash $changed) } $Why
}

Expect-Refusal 'stale-source' @{ManifestHash='0'*64} 'Unapproved input manifest'
Expect-Refusal 'untrusted-receipt' @{ParentHash='1'*64} 'changed input'
Expect-Refusal 'no-parent' @{Parent="$out/missing.json"} 'changed input'
Expect-Refusal 'c0-remounted' @{Kit='unexpected'} 'must not mount C0'
Expect-Refusal 'wrong-order' @{Stage='C2'} 'complete C1'
Expect-Refusal 'same-source-variant' @{Stage='Variant';BaselineHash=$source} 'variant baseline'
Test-Receipt 'failed-parent' {param($r) $r.status='incomplete'} 'complete C2'
Test-Receipt 'missing-target' {param($r) $r.targets.Remove('lexer')} 'complete C2'
Test-Receipt 'other-source' {param($r) $r.source='0'*64} 'Source identity changed'
Test-Receipt 'replaced-output' {param($r) $r.install['native.exe']=$r.install['lite.exe']} 'target mismatch'
$foreign = (New-Item -ItemType Directory "$out/other-kit").FullName
foreach ($key in 'lite','native') {
    $name = "$key.exe"
    $file = "$foreign/$name"
    [IO.File]::Copy("$w/C2/install/$name",$file)
    [IO.File]::AppendAllText($file,'wrong binary, unchanged version')
    Expect-Refusal "changed-$key" @{Installed=$foreign} "changed input .*$key.exe"
    [IO.File]::Copy("$w/C2/install/$name",$file,$true)
}
$clone = "$out/changed-source"
Copy-Item -LiteralPath "$w/S" -Destination $clone -Recurse
[IO.File]::WriteAllText("$clone/selfhost/src/cmd/lexer/extra.lite", 'int NewMember() { return 1; }')
Expect-Refusal 'extra-source' @{Source=$clone} 'Extra input .*extra.lite'
$std = "$clone/std/ascii.lite"
$old = [IO.File]::ReadAllBytes($std)
$time = [IO.File]::GetLastWriteTimeUtc($std)
$old[0] = $old[0] -bxor 1
[IO.File]::WriteAllBytes($std,$old)
[IO.File]::SetLastWriteTimeUtc($std,$time)
Expect-Refusal 'same-length' @{Source=$clone} 'changed input .*ascii.lite'
if ($cases.Count -ne 14) { throw "Incomplete refusal suite" }
Write-Lite07Json "$out/result.json" ([ordered]@{source=$source; parent=$parent; controls=$cases.Count
    evidence=Get-Lite07Hash "$out/cases.json"; status='passed'})
$out
