#requires -Version 7.0
# Freeze a reviewed source tree before any build. The digest returned here
# must be provided separately to rebuild.ps1. No local executable discovery.
[CmdletBinding()]
param(
    [string]$Source = (Split-Path -Parent $PSScriptRoot),
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Get-Item -LiteralPath $Source).FullName
$items = [Collections.Generic.SortedDictionary[string,string]]::new([StringComparer]::Ordinal)
function Add-LiteSource([string]$Name) {
    $item = Get-Item -LiteralPath (Join-Path $root $Name) -Force
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Expected file $Name" }
    $items.Add($Name, (Get-FileHash -LiteralPath $item.FullName).Hash.ToLowerInvariant())
}
foreach ($tree in 'selfhost/src', 'std') {
    foreach ($file in Get-ChildItem -LiteralPath "$root/$tree" -Recurse -Force) {
        if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Reparse point $file" }
        if ($file.PSIsContainer) { continue }
        if ($file.Extension -cne '.lite') { throw "Unknown source member $file" }
        $name = [IO.Path]::GetRelativePath($root, $file.FullName).Replace('\','/')
        if ($name -ceq 'selfhost/src/semantics/builtin/sources.lite') {
            if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne
                '34d30b63fc72262b4a4a70107e267590be0149c3e58aa4a7ac63f2f11655835b') {
                throw 'Stale checked-in standard library table'
            }
            continue
        }
        Add-LiteSource $name
    }
}
foreach ($name in 'selfhost/lite.toml','bootstrap/L0.txt','bootstrap/embed.lite','bootstrap/jobs/jobs.c','bootstrap/jobs/legacy.c',
                   'bootstrap/prepare.ps1','bootstrap/rebuild.ps1','bootstrap/inputs.ps1',
                   'bootstrap/stage.ps1','tools/v07/g/process.ps1') {
    Add-LiteSource $name
}
$manifest = [ordered]@{
    format = 1; version = '0.7.0'; target = 'x86_64-pc-windows-msvc'; cpu = 'x86-64'; abi = 'lite-win64-6'
    targets = @('checker','lexer','lite','native','parser','resolver')
    flags = @('--profile','release','--optimize','speed','--debug','none','--linker','lld',
               '--no-cache','--no-gc','--reproducible','--locked','--json','--json-version','2')
    platform = [ordered]@{
        llvm = '20.1.8'; msvc = '14.52.37025'; sdk = '10.0.26100.0'
        setup = '5dbcfa7914adbe2667c1f9a0c8adcaf92b4b7073587f86c465725b1d614f5751'
        jobs = '8ca6a0b67658c0280190c44abd49c869fd183c3c1783645b1a2cfdd99f0ed522'
        legacy = 'ff97b567c8500fb3214bd59583ab6c940498e7bc493a1472f153062b072a74f8'
    }
    previous = [ordered]@{
        git = '5593cf467698a181062b552895796ebcf121ed67'
        kit = 'f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c'
        native = '65b4d4d68762fb3b725f04997d3386511bf11d1cb1889204aa9a2e83011f92d1'
        lock = 'c69b223c68569e80f45b28b8099dae7837dc8ba8841055f8a8828333e3b7eeab'
    }
    standard = @('ascii','binary','env','fs','identity','io','path','process')
    implicit = 'option'
    generated = '34d30b63fc72262b4a4a70107e267590be0149c3e58aa4a7ac63f2f11655835b'
    files = $items
}
if ($items['bootstrap/L0.txt'] -ne $manifest.previous.lock) { throw 'Unexpected C0 lock' }
$text = (ConvertTo-Json $manifest -Depth 8).Replace([Environment]::NewLine, [string][char]10) + [char]10
$out = [IO.File]::Open($Destination, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
try { $out.Write([Text.Encoding]::UTF8.GetBytes($text)) } finally { $out.Dispose() }
(Get-FileHash -LiteralPath $Destination).Hash.ToLowerInvariant()
