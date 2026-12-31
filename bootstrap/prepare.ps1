#requires -Version 7.0
# Offline staging only. Trust this script via the independently frozen source manifest.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Kit,
    [Parameter(Mandatory)][string]$Destination,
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

$lock = Join-Path $PSScriptRoot 'L0-v08.txt'
$lockHash = '2e680c7ec581b542ffc9d68ba903ed3cea4ee2d7c80cdfe31de6f732ada8a1d6'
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

$files = [ordered]@{
    'lite.exe' = 'lite'
    'toolchain/bin/lite-jobs.exe' = 'jobs'
    'toolchain/bin/lite-legacy.exe' = ''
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
        'c50b19c3844293471aba67fbb52465d7f761bd7d7ca325560ed539de56abc435') {
        throw 'Unexpected v0.7.0 Windows x64 kit SHA-256'
    }
    $stream.Position = 0
    $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
    try {
        # C0.native requires the matching lite.exe for format 2 lock checks.
        # Never source C0 modules from the candidate's std directory.
        $root = (New-Item -ItemType Directory -Path $Destination).FullName
        $stagedLock = Join-Path $root 'L0-v08.txt'
        [IO.File]::Copy($lock, $stagedLock)
        Assert-InputHash $stagedLock $lockHash
        foreach ($key in $expected.Keys) {
            if (!$key.StartsWith('std.')) { continue }
            $leaf = $key.Substring(4)
            $entry = $zip.GetEntry("std/$leaf")
            $inputFile = $entry.Open()
            try { $digest = (Get-FileHash -InputStream $inputFile).Hash.ToLowerInvariant() }
            finally { $inputFile.Dispose() }
            if ($expected[$key] -cne "$($entry.Length):$digest") { throw "Wrong C0 member $leaf" }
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
    Lite = Join-Path $root 'lite.exe'
    Lib = $libs -join ';'
}
