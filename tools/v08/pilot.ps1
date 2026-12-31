#requires -Version 7.0
# Developer rehearsal only. No publication, stage reuse or writes to the source checkout.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9_-]+$')][string]$Run,
    [string]$Kit,
    [switch]$CoreOnly
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Get-Item -LiteralPath "$PSScriptRoot/../..").FullName
if (!$Kit) { $Kit = "$root/dist/lite-0.7.0-windows-x64.zip" }
$pilot = (New-Item -ItemType Directory -Path "$root/target/v08/G/pilot/$Run").FullName
$src = "$pilot/input"
$trees = @('selfhost/src','std','bootstrap','tools/v07/va','tools/v08/va')
if (!$CoreOnly) { $trees += 'sdk/src' }
$paths = [Collections.Generic.List[string]]::new()
foreach ($tree in $trees) {
    foreach ($file in Get-ChildItem -LiteralPath "$root/$tree" -Recurse -File -Force) {
        $name = [IO.Path]::GetRelativePath($root,$file.FullName).Replace('\','/')
        if ($name -ceq 'selfhost/src/semantics/builtin/sources.lite') { continue }
        if ($file.Extension -cin '.lite','.ps1','.cs','.c','.h','.txt','.md') { $paths.Add($name) }
    }
}
foreach ($file in Get-ChildItem -LiteralPath "$root/runtime" -File -Force) {
    if ($file.Extension -cin '.c','.h') { $paths.Add("runtime/$($file.Name)") }
}
$paths.Add('selfhost/lite.toml')
if (!$CoreOnly) { $paths.Add('sdk/lite.toml') }
foreach ($name in 'tools/v07/g/process.ps1','tools/setup-runtime.ps1','tools/toolchain/common.ps1') {
    $paths.Add($name)
}
foreach ($name in $paths) {
    $entry = Get-Item -LiteralPath "$root/$name"
    if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Redirected input $name" }
    $dest = Join-Path $src $name
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
    [IO.File]::Copy($entry.FullName,$dest)
}
foreach ($name in $paths) {
    if ((Get-FileHash -LiteralPath "$src/$name").Hash -ne (Get-FileHash -LiteralPath "$root/$name").Hash) {
        throw "Concurrent change during freeze: $name"
    }
}
& "$PSScriptRoot/develop.ps1" -Task {
    & "$src/tools/setup-runtime.ps1" -Isolated -Destination "$pilot/runtime" *> "$pilot/runtime.log"
    $lib = "$pilot/runtime/lib"
    $hash = & "$src/bootstrap/inputs.ps1" -CoreOnly:$CoreOnly -Source $src -Runtime $lib -Destination "$pilot/input.json"
    Write-Output "Development input $hash"
    & "$src/bootstrap/rebuild.ps1" -Source $src -Manifest "$pilot/input.json" -ManifestHash $hash -Stage C1 -Kit $Kit -Runtime $lib -Audit -Destination "$pilot/C1"
}
