#requires -Version 7.0
# Offline staging only. Trust this script via the independently frozen source manifest.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Kit,
    [Parameter(Mandatory)][string]$Destination,
    [string]$Std = (Join-Path $PSScriptRoot '../std'),
    [string]$Vc = "$([Environment]::GetFolderPath('ProgramFilesX86'))\Microsoft Visual Studio\18\BuildTools\VC\Tools\MSVC\14.52.37025",
    [string]$Sdk = "$([Environment]::GetFolderPath('ProgramFilesX86'))\Windows Kits\10\Lib\10.0.26100.0"
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Add-Type -AssemblyName System.IO.Compression.FileSystem
if ([Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64' -or !$IsWindows) {
    throw 'Requires Windows x64'
}

function Assert-InputHash([string]$File, [string]$Expected) {
    if (!$Expected -or (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash -ne $Expected) {
        throw "Unexpected SHA-256 for $File (expected $Expected)"
    }
}

$lock = Join-Path $PSScriptRoot 'L0.txt'
$lockHash = 'c69b223c68569e80f45b28b8099dae7837dc8ba8841055f8a8828333e3b7eeab'
Assert-InputHash $lock $lockHash
$expected = ConvertFrom-StringData ([IO.File]::ReadAllText($lock))
$libs = @("$Vc\lib\x64", "$Sdk\ucrt\x64", "$Sdk\um\x64") | ForEach-Object {
    $dir = (Get-Item -LiteralPath $_).FullName
    if ($dir.Contains(';')) { throw "Invalid LIB directory $dir" }
    $dir
}
# Match the linker's first hit. Never discover a replacement from the inherited LIB.
foreach ($key in $expected.Keys) {
    if (!$key.StartsWith('lib.')) { continue }
    $name = $key.Substring(4)
    $file = $null
    foreach ($dir in $libs) {
        $candidate = Join-Path $dir $name
        if ([IO.File]::Exists($candidate)) { $file = $candidate; break }
    }
    if (!$file) { throw "Missing $name" }
    Assert-InputHash $file $expected[$key]
}

$modules = 'ascii','binary','env','fs','identity','io','option','path','process'
$src = Get-Item -LiteralPath $Std -Force
$items = @(Get-ChildItem -LiteralPath $src.FullName -Force)
if ($items.Count -ne $modules.Count -or ($src.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Expected exactly nine standard sources including implicit option'
}
foreach ($item in $items) {
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $modules -cnotcontains $item.BaseName -or $item.Extension -cne '.lite') {
        throw "Unexpected std entry $($item.Name)"
    }
}

$files = [ordered]@{
    'toolchain/bin/opt.exe' = 'opt'
    'toolchain/bin/llc.exe' = 'llc'
    'toolchain/bin/lld-link.exe' = 'link'
    'toolchain/bin/llvm.txt' = ''
    'toolchain/lib/runtime.txt' = ''
    'toolchain/licenses/LLD.txt' = ''
    'toolchain/licenses/LLVM.txt' = ''
    'toolchain/licenses/THIRD-PARTY.txt' = ''
}
foreach ($rt in 'rt','gc','rt_test','gc_test') { $files["toolchain/lib/lite_$rt.lib"] = $rt }
$files['native.exe'] = 'native'

# Hold one read-only handle across verification and extraction. Extract only literal allowlisted names.
$stream = [IO.File]::OpenRead((Get-Item -LiteralPath $Kit).FullName)
try {
    if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne
        'f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c') {
        throw 'Unexpected v0.6.0 Windows x64 kit SHA-256'
    }
    $stream.Position = 0
    $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
    try {
        # Validate the supplied tree against the pinned kit before staging any executable.
        $sources = [ordered]@{}
        foreach ($module in $modules) {
            $name = "$module.lite"
            $member = $zip.GetEntry("std/$name").Open()
            try { $sources[$name] = (Get-FileHash -InputStream $member -Algorithm SHA256).Hash }
            finally { $member.Dispose() }
            Assert-InputHash (Join-Path $src.FullName $name) $sources[$name]
        }
        $root = (New-Item -ItemType Directory -Path $Destination).FullName
        $stagedLock = Join-Path $root 'L0.txt'
        [IO.File]::Copy($lock, $stagedLock)
        Assert-InputHash $stagedLock $lockHash
        $stagedStd = (New-Item -ItemType Directory -Path (Join-Path $root 'std')).FullName
        foreach ($name in $sources.Keys) {
            $out = Join-Path $stagedStd $name
            [IO.File]::Copy((Join-Path $src.FullName $name), $out)
            Assert-InputHash $out $sources[$name]
        }
        foreach ($name in $files.Keys) {
            $out = Join-Path $root $name
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($out))
            [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry($name), $out)
            if ($files[$name]) { Assert-InputHash $out $expected[$files[$name]] }
        }
    } finally { $zip.Dispose() }
} finally { $stream.Dispose() }

[pscustomobject]@{
    Native = Join-Path $root 'native.exe'
    Toolchain = Join-Path $root 'toolchain'
    Lock = $stagedLock
    Std = Join-Path $root 'std'
    Lib = $libs -join ';'
}
