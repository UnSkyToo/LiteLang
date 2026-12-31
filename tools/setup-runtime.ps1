#requires -Version 7.0
# Only the kit builder needs a C compiler. Compile each runtime module independently.
[CmdletBinding()]
param([string]$Destination = "$PSScriptRoot/../target/toolchain", [switch]$Isolated)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/toolchain/common.ps1"
$root = Split-Path -Parent $PSScriptRoot
$bin = Enter-LiteMsvc
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
$work = Join-Path $root 'target/v06/llvm'
if ($Isolated) {
    # A new, private destination owns its build logs, lock and objects.
    if (Test-Path -LiteralPath $output) { throw "Isolated destination already exists: $output" }
    New-Item -ItemType Directory -Path $output | Out-Null
    $work = $output
}
$stage = Join-Path $work ('runtime-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null
$inputs = Get-ChildItem -LiteralPath "$root/runtime" -File | Where-Object Extension -In '.c','.h' | Sort-Object Name
$sources = @($inputs | Where-Object Extension -EQ '.c' | ForEach-Object Name)
if ('gc.c' -notin $sources -or 'core.c' -notin $sources) { throw 'Missing runtime modules' }
$flags = '/nologo','/c','/std:c11','/utf-8','/W4','/O2','/Gy','/MT','/experimental:deterministic'
$archive = '/nologo','/machine:x64','/Brepro'
$manifest = @(
    'abi=lite-win64-6'
    'target=x86_64-pc-windows-msvc'
    "msvc=$($env:VCToolsVersion.TrimEnd('\'))"
    "sdk=$($env:WindowsSDKVersion.TrimEnd('\'))"
    "sha256.cl.exe=$(Get-LiteDigest "$bin/cl.exe")"
    "sha256.lib.exe=$(Get-LiteDigest "$bin/lib.exe")"
    "compile=$flags /pathmap:<work>=."
    'test=/DLITE_TEST'
    "archive=$archive"
)
foreach ($file in $inputs) {
    $manifest += "sha256.$($file.Name)=$(Get-LiteDigest $file.FullName)"
}
foreach ($suffix in '', '_test') {
    $dir = New-Item -ItemType Directory -Path "$stage/obj$suffix"
    # Relative source and object names keep both the archive index and __FILE__ portable.
    $inputs | Copy-Item -Destination $dir.FullName
    Push-Location -LiteralPath $dir.FullName
    try {
        # /Brepro alone still embeds the absolute object path in .debug$S.
        $mode = $flags + "/pathmap:$($dir.FullName)=."
        if ($suffix) { $mode += '/DLITE_TEST' }
        & "$bin/cl.exe" @mode @sources
        if ($LASTEXITCODE) { throw "Runtime compilation failed in $dir" }
        foreach ($part in 'rt','gc') {
            $name = "lite_$part$suffix.lib"
            $objects = @($sources | Where-Object { ($_ -eq 'gc.c') -eq ($part -eq 'gc') } |
                ForEach-Object { [IO.Path]::ChangeExtension($_, '.obj') })
            foreach ($obj in $objects) {
                $bytes = [IO.File]::ReadAllBytes("$dir/$obj")
                if ($bytes.Length -lt 20 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0x8664) {
                    throw "Expected AMD64 COFF in $dir/$obj"
                }
                if ([Text.Encoding]::ASCII.GetString($bytes).Contains($dir.Name + '\' + $obj)) {
                    throw "MSVC ignored /pathmap for $obj"
                }
                $manifest += "sha256.obj$suffix.$obj=$(Get-LiteDigest "$dir/$obj")"
            }
            & "$bin/lib.exe" @archive "/out:../$name" @objects
            if ($LASTEXITCODE) { throw "Archiving $name failed" }
            $members = & "$bin/lib.exe" /nologo /list "../$name"
            if ($LASTEXITCODE -or (Compare-Object $objects @($members))) { throw "Wrong members in $name" }
            $manifest += "members.$name=$($objects -join ',')"
            $manifest += "sha256.$name=$(Get-LiteDigest "$stage/$name")"
        }
    } finally { Pop-Location }
}
Write-LiteManifest "$stage/runtime.txt" $manifest
New-Item -ItemType Directory -Path "$output/lib" -Force | Out-Null
# Serialize installers in this checkout. Replace whole files and publish hashes last.
# A concurrent link may briefly deny a rename. Never truncate a library in use.
$lock = Join-Path $work 'runtime.lock'
for ($i = 0; ; $i++) {
    try {
        $guard = [IO.File]::Open($lock, 'OpenOrCreate', 'ReadWrite', 'None')
        break
    } catch [IO.IOException] {
        if ($i -ge 100) { throw }
        Start-Sleep -Milliseconds 100
    }
}
try {
    $current = Get-ChildItem -LiteralPath "$root/runtime" -File | Where-Object Extension -In '.c','.h'
    if (Compare-Object $inputs.Name $current.Name) { throw 'Runtime module list changed' }
    foreach ($file in $inputs) {
        $expected = "sha256.$($file.Name)=$(Get-LiteDigest $file.FullName)"
        foreach ($dir in 'obj','obj_test') {
            if ($expected -notin $manifest -or "sha256.$($file.Name)=$(Get-LiteDigest "$stage/$dir/$($file.Name)")" -ne $expected) {
                throw "Runtime input changed during preparation: $file"
            }
        }
    }
    foreach ($name in 'lite_rt.lib','lite_gc.lib','lite_rt_test.lib','lite_gc_test.lib','runtime.txt') {
        $target = "$output/lib/$name"
        if ((Test-Path -LiteralPath $target) -and (Get-LiteDigest $target) -eq (Get-LiteDigest "$stage/$name")) { continue }
        $temp = "$stage/$name.new"
        [IO.File]::Copy("$stage/$name", $temp)
        for ($i = 0; ; $i++) {
            try {
                [IO.File]::Move($temp, $target, $true)
                break
            } catch [IO.IOException], [UnauthorizedAccessException] {
                # An image or mapped archive can deny replacement with ERROR_ACCESS_DENIED.
                if ($i -ge 30) { throw }
                Start-Sleep -Milliseconds 100
            }
        }
    }
} finally { $guard.Dispose() }
Write-Host "Runtime libraries ready in $output/lib (objects in $stage)"
