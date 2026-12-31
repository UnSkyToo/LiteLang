# From repository root. C0 checks the legacy subset only, never the SDK.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Lite,
    [switch] $C0,
    [ValidateSet('dev', 'release')][string] $Profile = 'dev'
)
$ErrorActionPreference = 'Stop'
$liteExe = (Resolve-Path -LiteralPath $Lite).Path
$run = "target/v08/J/verify/$([DateTime]::UtcNow.ToString('yyyyMMddHHmmssfff'))"
if (Test-Path -LiteralPath $run) { throw 'Run already exists' }
New-Item -ItemType Directory -Path "$run/src/suite", "$run/src/legacy" | Out-Null
Write-Output $run
$version = & $liteExe --version
$version | Set-Content "$run/version.txt"
if ($C0 -and ($version -notmatch '0\.7\.0' -or
    (Get-FileHash $liteExe).Hash -ne 'D4C99F07DF3A161BBFEC521123C3C19618FECB1EC9119FC70D24541445F0B6A3')) {
    throw 'Expected lite.exe from the official 0.7.0 Windows x64 package'
}
if (!$C0 -and $version -notmatch '0\.8\.0') { throw 'Expected an embedded 0.8.0 SDK' }
$inputs = @($liteExe, 'std/json.lite', 'std/toml.lite', $PSCommandPath)
$kit = Split-Path $liteExe
$embedded = "$kit/selfhost/src/semantics/builtin/sources.lite"
if (!$C0 -and (Test-Path -LiteralPath $embedded)) {
    $inputs += $embedded
    $table = Get-Content $embedded -Encoding UTF8
    foreach ($module in 'json','toml') {
        $prefix = '    if (module == "std.' + $module + '") { return Some('
        $line = $table | Where-Object { $_.StartsWith($prefix) }
        if (!$line) { throw "No embedded std.$module" }
        $raw = ($line.Substring($prefix.Length) -replace '\); \}$','') | ConvertFrom-Json
        if (![string]::Equals($raw, [IO.File]::ReadAllText("std/$module.lite"), [StringComparison]::Ordinal)) {
            throw "Stale embedded std.$module"
        }
    }
}
Get-FileHash -LiteralPath $inputs | Select-Object Path, Hash | ConvertTo-Json | Set-Content "$run/inputs.json"
Copy-Item selfhost/src/json/*.lite "$run/src/legacy"
$targets = @('suite', 'experiment')
New-Item -ItemType Directory -Path "$run/src/experiment" | Out-Null
if ($C0) {
    New-Item -ItemType Directory -Path "$run/src/json", "$run/src/toml" | Out-Null
    $raw = [IO.File]::ReadAllText('std/json.lite')
    $from = $raw.IndexOf('    // Wide conversions (C1).')
    $end = $raw.IndexOf([char]10 + '}', $from)
    if ($from -lt 0 -or $end -le $from) { throw 'C0 projection marker changed' }
    [IO.File]::WriteAllText("$run/src/json/json.lite", $raw.Remove($from, $end - $from))
    Copy-Item std/toml.lite "$run/src/toml"
} else {
    $targets += 'wide','stream'
    New-Item -ItemType Directory -Path "$run/src/wide", "$run/src/stream" | Out-Null
    Copy-Item tests/v08/json/wide.lite "$run/src/wide"
    Copy-Item tests/v08/json/stream.lite, tools/v08/json/report.lite "$run/src/stream"
}
foreach ($file in Get-ChildItem tests/v08/json/*.lite, tools/v08/json/*.lite) {
    if ($file.Name -in 'wide.lite','stream.lite','report.lite') { continue }
    $text = [IO.File]::ReadAllText($file.FullName)
    if ($C0) {
        $text = $text.Replace('import std.json;', 'import json;').Replace('import std.toml;', 'import toml;')
    }
    $module = 'suite'
    if ($file.Name -in 'edit.lite', 'tokens.lite', 'experiment.lite', 'snapshot.lite', 'envelope.lite') {
        $module = 'experiment'
    }
    [IO.File]::WriteAllText("$run/src/$module/$($file.Name)", $text)
}
@('[project]','name = "data"','source = "src"','[targets]') | Set-Content "$run/lite.toml" -Encoding utf8NoBOM
foreach ($name in $targets) { "$name = ""$name""" | Add-Content "$run/lite.toml" }
$previous = $env:LITE_TOOLCHAIN
if ($version -match '^native ') {
    . "$PSScriptRoot/../../toolchain/common.ps1"
    [void](Enter-LiteMsvc)
    $env:LITE_TOOLCHAIN = (Resolve-Path "$kit/toolchain").Path
}
Push-Location $run
try {
    foreach ($name in $targets) {
        $build = @('build', '--project','lite.toml','--target',$name,'--jobs','1','--no-cache','--no-gc','--linker','lld')
        $build += @('--profile', $Profile)
        $build -join ' ' | Set-Content "$name.command"
        'exit=0 stdout=empty stderr=empty' | Set-Content "$name.expected"
        & $liteExe @build 1> "$name.stdout" 2> "$name.stderr"
        $status = $LASTEXITCODE
        $status | Set-Content "$name.build-exit"
        if ($status -ne 0) { Get-Content "$name.stderr"; throw "Build failed for $name" }
        $exe = (Resolve-Path -LiteralPath (Get-Content "$name.stdout" -Tail 1)).Path
        if (!$exe.StartsWith((Get-Location).Path + '\')) { throw "Build outside fresh directory" }
        & $exe 1> "$name.actual" 2> "$name.errors"
        $status = $LASTEXITCODE
        $status | Set-Content "$name.exit"
        if ($status -ne 0 -or (Get-Item "$name.errors").Length -or (Get-Item "$name.actual").Length) {
            throw "$name failed. Expected exit 0 and empty streams. Got $status, see saved streams."
        }
        Write-Output "$name passed"
    }
    if ($C0) {
        $cases = Get-Content "$PSScriptRoot/../../../tests/v08/json/manifests.json" -Raw -Encoding UTF8 | ConvertFrom-Json
        New-Item -ItemType Directory -Path 'lib/src/cmd/first', 'lib/src/cmd/last' | Out-Null
        'int Main() { return 0; }' | Set-Content lib/src/cmd/first/m.lite, lib/src/cmd/last/m.lite -Encoding utf8NoBOM
        foreach ($case in $cases) {
            $id = $case.id
            $case.input | Set-Content "$id.toml" -Encoding utf8NoBOM -NoNewline
            $case.output | Set-Content "$id.expected"
            & $liteExe check --project "$id.toml" --all-targets 2>&1 | Set-Content "$id.observed"
            $status = $LASTEXITCODE
            $status | Set-Content "$id.exit"
            if ($status -ne $case.exit -or (Get-Content "$id.observed" -Raw).TrimEnd() -cne $case.output) {
                throw "Legacy project case $id differs, see $id.observed"
            }
        }
        Write-Output 'C0 project checks passed'
    }
} catch {
    $_.Exception.Message | Set-Content first_difference.txt
    throw
} finally {
    $env:LITE_TOOLCHAIN = $previous
    Pop-Location
}
