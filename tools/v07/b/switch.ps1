#requires -Version 7.0
<#
.SYNOPSIS
Install an immutable LiteLang kit, select it atomically, or resolve one verified activation.
.DESCRIPTION
Use a dedicated, access-controlled local root. Authenticate this script separately.
For Install, Sha256 pins the ZIP or (for a directory) its SHA256SUMS file.
For Select and Resolve, pin SHA256SUMS using the ManifestSha256 returned by a
verified Install. The 0.6.0 rollback kit is independently pinned here.
Never run project builds inside installations. Keep original project locks separately.
.EXAMPLE
$kit = & ./switch.ps1 -Action Install -Root C:\Lite -Version 0.7.0 -Source $zip -Sha256 $approved
& ./switch.ps1 -Action Select -Root C:\Lite -Version 0.7.0 -Sha256 $kit.ManifestSha256
$current = & ./switch.ps1 -Action Resolve -Root C:\Lite -Version 0.7.0 -Sha256 $kit.ManifestSha256
& $current.Lite --version
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('Install','Select','Resolve')][string]$Action,
    [Parameter(Mandatory)][string]$Root,
    [Parameter(Mandatory)][ValidateSet('0.6.0','0.7.0')][string]$Version,
    [string]$Source,
    [ValidatePattern('^[a-fA-F0-9]{64}$')][string]$Sha256
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (!$IsWindows -or [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64') {
    throw 'Use PowerShell 7 on Windows x64'
}
$oldZip = 'f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c'
$oldManifest = '4895c3c163387d28f5ad221f10fd2d29f171dac056bedf53fecc136c2d55159e'
$utf8 = [Text.UTF8Encoding]::new($false, $true)

function Assert-PlainPath([string]$Path) {
    $item = Get-Item -Force -LiteralPath $Path
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Refusing reparse point $Path" }
}

function Assert-MemberName([string]$Name) {
    foreach ($part in $Name.Split('/')) {
        if (!$part -or $part -match '[\\:*?"<>|\x00-\x1f]|[. ]$|^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|$)') {
            throw "Invalid package member $Name"
        }
    }
}

function Get-MemberList([string]$Base, [string]$Prefix = '') {
    foreach ($entry in [IO.Directory]::EnumerateFileSystemEntries($Base)) {
        $attrs = [IO.File]::GetAttributes($entry)
        if ($attrs -band [IO.FileAttributes]::ReparsePoint) { throw "Refusing reparse point $entry" }
        $name = $Prefix + [IO.Path]::GetFileName($entry)
        Assert-MemberName $name
        if ($attrs -band [IO.FileAttributes]::Directory) {
            Get-MemberList $entry "$name/"
        } else {
            $name
        }
    }
}

function Get-FileIdentity([string]$File) {
    return (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Test-Kit([string]$Base, [string]$Expected) {
    Assert-PlainPath $Base
    $files = @(Get-MemberList $Base)
    $sums = Join-Path $Base 'SHA256SUMS'
    if ($files -cnotcontains 'SHA256SUMS' -or (Get-FileIdentity $sums) -cne $Expected) {
        throw "Unapproved SHA256SUMS in $Base"
    }
    $members = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    $names = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($line in [IO.File]::ReadAllLines($sums, $utf8)) {
        if ($line -cnotmatch '^([0-9a-f]{64})  (.+)$') { throw "Invalid SHA256SUMS line in $Base" }
        $key = $Matches[2]
        $hash = $Matches[1]
        Assert-MemberName $key
        if ($key -eq 'SHA256SUMS' -or !$names.Add($key)) { throw "Duplicate package member $key" }
        $members.Add($key, $hash)
    }
    foreach ($name in $files) {
        if ($name -ceq 'SHA256SUMS') { continue }
        if (!$members.ContainsKey($name)) { throw "Unlisted member $name" }
        if ((Get-FileIdentity (Join-Path $Base $name)) -cne $members[$name]) { throw "Changed member $name" }
    }
    if ($files.Count -ne $members.Count + 1) {
        foreach ($key in $members.Keys) {
            if ($files -cnotcontains $key) { throw "Missing member $key" }
        }
        throw 'Package member count mismatch'
    }
    $required = @('lite.exe','native.exe','selfhost/lite.toml','std/io.lite',
        'toolchain/bin/llvm.txt','toolchain/bin/opt.exe','toolchain/bin/llc.exe',
        'toolchain/bin/lld-link.exe','toolchain/lib/runtime.txt')
    foreach ($kind in 'rt','gc','rt_test','gc_test') { $required += "toolchain/lib/lite_$kind.lib" }
    if ($Version -eq '0.7.0') { $required += 'builders.txt','bootstrap/embed.lite','bootstrap/L0.txt' }
    foreach ($name in $required) {
        if (!$members.ContainsKey($name)) { throw "Incomplete $Version kit, expected $name" }
    }
    if ($Version -eq '0.7.0') {
        $receipt = "version=0.7.0" + [char]10 + 'lite=' + $members['lite.exe'] + [char]10 +
            'native=' + $members['native.exe'] + [char]10
        if ([IO.File]::ReadAllText((Join-Path $Base 'builders.txt'), $utf8) -cne $receipt) {
            throw 'Wrong builder pair in builders.txt'
        }
        if ($members['lite.exe'] -eq $members['native.exe'] -or
            $members['lite.exe'] -eq '2a85c2eefca999b603461b9df8492716f749917ef64220c7af4f0b24adfd24e1') {
            throw 'Wrong compiler role in candidate kit'
        }
    } elseif ($Expected -cne $oldManifest) { throw 'Wrong rollback kit' }
    return $members
}

function Copy-ZipKit([string]$File, [string]$Stage, [string]$Pin) {
    $stream = [IO.File]::OpenRead($File)
    try {
        if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne $Pin) { throw 'Unapproved ZIP' }
        $stream.Position = 0
        $archive = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
        try {
            foreach ($entry in $archive.Entries) {
                if ($entry.Name -eq '') { continue }
                Assert-MemberName $entry.FullName
                $fileName = Join-Path $Stage $entry.FullName
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($fileName))
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $fileName)
            }
        } finally { $archive.Dispose() }
    } finally { $stream.Dispose() }
    return Get-FileIdentity (Join-Path $Stage 'SHA256SUMS')
}

$base = [IO.Path]::GetFullPath($Root, $PWD.ProviderPath)
if ($base -notmatch '^[A-Za-z]:\\.' -or $base.Contains(';')) { throw 'Expected a dedicated local root' }
for ($p = [IO.DirectoryInfo]::new($base); $null -ne $p; $p = $p.Parent) {
    if ($p.Exists) { Assert-PlainPath $p.FullName }
}
$dir = Join-Path $base $Version
$pointer = Join-Path $base 'current.txt'
$isDirectory = $false
if ($Action -eq 'Install') {
    if (!$Source) { throw 'Install requires -Source' }
    $inputPath = (Get-Item -LiteralPath $Source -Force).FullName
    Assert-PlainPath $inputPath
    $isDirectory = [IO.Directory]::Exists($inputPath)
    if ($isDirectory -and ($base -eq $inputPath -or
        $base.StartsWith($inputPath + '\', [StringComparison]::OrdinalIgnoreCase))) {
        throw 'Installation root must be outside the source directory'
    }
} elseif ($Source) { throw 'Only Install accepts -Source' }
if ($Version -eq '0.6.0') {
    $fixed = $oldManifest
    if ($Action -eq 'Install' -and !$isDirectory) { $fixed = $oldZip }
    if ($Sha256 -and $Sha256 -ne $fixed) { throw 'Unexpected rollback pin' }
    $Sha256 = $fixed
}
if (!$Sha256) { throw 'Independent -Sha256 required' }
$manifest = $Sha256.ToLowerInvariant()
if ($Action -eq 'Install') {
    if (Test-Path -LiteralPath $dir) { throw "Installation exists $dir" }
    $stage = Join-Path $base ('.install-' + [guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($stage)
    if ($isDirectory) {
        $inputMembers = Test-Kit $inputPath $manifest
        foreach ($name in @($inputMembers.Keys) + 'SHA256SUMS') {
            $out = Join-Path $stage $name
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($out))
            [IO.File]::Copy((Join-Path $inputPath $name), $out)
        }
    } else {
        $manifest = Copy-ZipKit $inputPath $stage $manifest
    }
    $members = Test-Kit $stage $manifest
    [IO.Directory]::Move($stage, $dir)
} else {
    $activation = "$Version $manifest" + [char]10
    if (Test-Path -LiteralPath $pointer) { Assert-PlainPath $pointer }
    if ($Action -eq 'Resolve') {
        # Read once. A later switch cannot redirect the returned absolute paths.
        if ([IO.File]::ReadAllText($pointer, $utf8) -cne $activation) { throw 'Unexpected active version or digest' }
    }
    $members = Test-Kit $dir $manifest
    if ($Action -eq 'Select') {
        $temp = Join-Path $base ('.select-' + [guid]::NewGuid().ToString('N'))
        $file = [IO.File]::Open($temp, 'CreateNew', 'Write', 'None')
        try {
            $bytes = $utf8.GetBytes($activation)
            $file.Write($bytes, 0, $bytes.Length)
            $file.Flush($true)
        } finally { $file.Dispose() }
        [IO.File]::Move($temp, $pointer, $true)
    }
}
[pscustomobject]@{
    Version = $Version
    ManifestSha256 = $manifest
    Directory = $dir
    Lite = Join-Path $dir 'lite.exe'
    Native = Join-Path $dir 'native.exe'
    Toolchain = Join-Path $dir 'toolchain'
    LiteSha256 = $members['lite.exe']
    NativeSha256 = $members['native.exe']
    Files = $members.Count + 1
}
