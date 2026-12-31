# The probe calls internal comparison functions in a separate, unpublished
# module copy. The production CLI has no source or expectations override.
param(
    [Parameter(Mandatory)][string]$C0,
    [Parameter(Mandatory)][string]$Kit,
    [Parameter(Mandatory)][string]$Destination,
    [string]$Toolchain
)
$ErrorActionPreference = 'Stop'
$C0 = (Resolve-Path -LiteralPath $C0).Path
$Kit = (Resolve-Path -LiteralPath $Kit).Path
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$run = (New-Item -ItemType Directory $Destination).FullName
$src = New-Item -ItemType Directory "$run/src"
New-Item -ItemType Directory "$src/main","$src/doctest" | Out-Null
Copy-Item -LiteralPath "$C0/selfhost/src/semantics","$C0/selfhost/src/json","$C0/selfhost/src/syntax" -Recurse -Destination $src
# The checker query's related location must refer to the selected kit.
$embedded = "$Kit/selfhost/src/semantics/builtin/sources.lite"
if (!(Test-Path -LiteralPath $embedded)) { throw "missing kit source $embedded" }
Copy-Item -LiteralPath $embedded -Destination "$src/semantics/builtin/sources.lite"
foreach ($file in 'catalog','run','oracle') {
    Copy-Item -LiteralPath "$root/selfhost/src/doctest/$file.lite" -Destination "$src/doctest"
}
Copy-Item -LiteralPath "$root/tests/v08/doctest/negative.lite" -Destination "$src/doctest"
'import doctest; int Main(List<string> args) { return doctest.Probe(args[0]); }' |
    Set-Content -Encoding utf8 "$src/main/main.lite"
@('[project]','name = "negative"','source = "src"','[targets]','example = "main"') |
    Set-Content -Encoding ascii "$run/lite.toml"
$oldTemp = $env:TEMP
$oldTools = $env:LITE_TOOLCHAIN
try {
    $env:TEMP = $run
    $env:LITE_TOOLCHAIN = "$C0/toolchain"
    & "$C0/lite.exe" build --project "$run/lite.toml" --target example --jobs 1 --linker lld --no-cache --json > "$run/build.json"
    if ($LASTEXITCODE -ne 0) { throw 'negative probe build failed' }
    $build = Get-Content "$run/build.json" -Raw -Encoding utf8 | ConvertFrom-Json
    if (!$build.ok -or (Get-FileHash -LiteralPath $build.output).Hash -ne $build.sha256.exe) { throw 'probe identity' }
    if (!$Toolchain) { $Toolchain = "$Kit/toolchain" }
    $env:LITE_TOOLCHAIN = (Resolve-Path -LiteralPath $Toolchain).Path
    & $build.output $Kit > "$run/observed.txt" 2> "$run/stderr.txt"
    $status = $LASTEXITCODE
    $status | Set-Content "$run/exit.txt"
    $observed = Get-Content "$run/observed.txt" -Encoding utf8
    $expected = @('stdout failed run stdout','exit failed run exit','stdout failed run stdout',
        'exit failed run exit','stderr failed trap stderr','build blocked build build',
        'phase phase','code code','reason reason','primary primary','callee callee','diagnostics diagnostics',
        'link rejected failure','link rejected absent')
    for ($i = 0; $i -lt $expected.Count; $i++) {
        if ($i -ge $observed.Count -or !$observed[$i].StartsWith($expected[$i], [StringComparison]::Ordinal)) {
            "case $i expected $($expected[$i])" | Set-Content "$run/first-difference.txt"
            throw "unexpected result at case $i"
        }
    }
    if ($status -ne 0 -or $observed.Count -ne $expected.Count) { throw "incomplete probe $status" }
    Write-Output "Rejected $($expected.Count) mutations"
} finally {
    $env:TEMP = $oldTemp
    $env:LITE_TOOLCHAIN = $oldTools
}
