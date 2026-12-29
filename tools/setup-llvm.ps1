#requires -Version 7.0
# Source checkout preparation only. The installed kit never downloads anything.
[CmdletBinding()]
param(
    [string]$Archive,
    [switch]$Offline,
    [string]$Destination = "$PSScriptRoot/../target/toolchain"
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/toolchain/common.ps1"
$prefix = 'clang+llvm-20.1.8-x86_64-pc-windows-msvc'
$url = 'https://github.com/llvm/llvm-project/releases/download/llvmorg-20.1.8/clang%2Bllvm-20.1.8-x86_64-pc-windows-msvc.tar.xz'
$archiveHash = 'f229769f11d6a6edc8ada599c0cda964b7dee6ab1a08c6cf9dd7f513e85b107f'
$hashes = [ordered]@{
    'opt.exe' = '19227bbaf391513217a6b547290427aac5c08f6eb00246935dc877c69a8f8ecb'
    'llc.exe' = '4137cec5a253d31c503118e84e49bb146b9828310f9fb1e8fe298960ca4544a6'
    'lld-link.exe' = '6590ac0122cd5e11fcd05cc9cd5b7ad01cb89961487b9b81c4330fb59abcb5d9'
    'llvm-pdbutil.exe' = '2fd4e8ec4a57b5944a01a7ed31a0281c1d5d28a8b6aa142ca1c31d23b9bac26a'
    'llvm-symbolizer.exe' = 'b1401069b28de34cf0a284516e46a9f2617b50c5d0d4c8cb78598a2c1208aa81'
}
$work = Join-Path (Split-Path -Parent $PSScriptRoot) 'target/v06/llvm'
$dest = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
$install = 'opt.exe','llc.exe','lld-link.exe'
$paths = @{}
$required = @()
foreach ($name in $hashes.Keys) {
    $paths[$name] = if ($name -in $install) { "$dest/bin/$name" } else { "$work/extract/$name" }
    if (!(Test-Path -LiteralPath $paths[$name] -PathType Leaf) -or
        (Get-LiteDigest $paths[$name]) -ne $hashes[$name]) { $required += $name }
}

if ($Archive -or $required.Count) {
    $stage = New-Item -ItemType Directory -Path "$work/unpack-$([guid]::NewGuid().ToString('N'))"
    if (!$Archive) {
        $Archive = "$work/llvm.tar.xz"
        if (!(Test-Path -LiteralPath $Archive)) {
            if ($Offline) { throw "Missing LLVM archive. Supply -Archive <path> or populate $Archive" }
            & "$env:SystemRoot/System32/curl.exe" -q --fail --location --proto '=https' --retry 3 --output "$stage/download" $url
            if ($LASTEXITCODE) { throw 'LLVM download failed' }
            if ((Get-LiteDigest "$stage/download") -ne $archiveHash) { throw 'LLVM download digest mismatch' }
            [IO.File]::Move("$stage/download", $Archive)
        }
    }
    $Archive = (Get-Item -LiteralPath $Archive).FullName
    if ((Get-LiteDigest $Archive) -ne $archiveHash) { throw "LLVM archive digest mismatch: $Archive" }
    if ($required.Count) {
        $entries = @($required | ForEach-Object { "$prefix/bin/$_" })
        & "$env:SystemRoot/System32/tar.exe" -xf $Archive -C $stage.FullName --strip-components 2 @entries
        if ($LASTEXITCODE) { throw 'Extraction failed. Windows tar with xz support is required.' }
        foreach ($name in $required) {
            if ((Get-LiteDigest "$stage/$name") -ne $hashes[$name]) { throw "Wrong LLVM binary: $name" }
        }
        foreach ($name in $required) {
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $paths[$name]) | Out-Null
            Copy-Item -LiteralPath "$stage/$name" -Destination $paths[$name] -Force
        }
    }
}
$manifest = @(
    'version=20.1.8'
    'target=x86_64-pc-windows-msvc'
    'layout=e-m:w-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128'
    "archive=$url"
    "sha256.archive=$archiveHash"
)
foreach ($name in $install) {
    if ((Get-LiteDigest $paths[$name]) -ne $hashes[$name]) { throw "Installed LLVM digest mismatch: $name" }
    $version = & $paths[$name] --version
    if ($LASTEXITCODE -or !($version -match '\b20\.1\.8\b') -or
        ($name -ne 'lld-link.exe' -and !($version -match 'Default target: x86_64-pc-windows-msvc$'))) {
        throw "Cannot run the Windows LLVM 20.1.8 tool $name"
    }
    $manifest += "sha256.$name=$($hashes[$name])"
    # The independent check compares these names with the actual PE import table.
    $imports = 'advapi32.dll,kernel32.dll,ntdll.dll,ole32.dll'
    if ($name -eq 'lld-link.exe') { $imports += ',oleaut32.dll' }
    $manifest += "imports.$name=$imports,shell32.dll"
}
New-Item -ItemType Directory -Force -Path "$dest/licenses" | Out-Null
foreach ($name in 'LLVM.txt','LLD.txt','THIRD-PARTY.txt') {
    $source = "$PSScriptRoot/toolchain/licenses/$name"
    Copy-Item -LiteralPath $source -Destination "$dest/licenses" -Force
    $manifest += "sha256.$name=$(Get-LiteDigest $source)"
}
Write-LiteManifest "$dest/bin/llvm.txt" $manifest
Write-Host "LLVM 20.1.8 ready in $dest/bin. Use tools/setup-runtime.ps1 to build the four runtime libraries."
