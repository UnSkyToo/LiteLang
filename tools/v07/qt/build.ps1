# Build the actual query entry and its dependencies with the previous native.
[CmdletBinding()]
param(
    [ValidatePattern('^[A-Za-z0-9_-]+$')]
    [string]$Run = (Get-Date -Format 'yyyyMMdd-HHmmss-fff')
)
$ErrorActionPreference = 'Stop'
$root = (Get-Item -LiteralPath "$PSScriptRoot/../../..").FullName
$dir = (New-Item -ItemType Directory -Path "$root/target/v07/QT/probe/$Run").FullName
$kit = & "$root/bootstrap/prepare.ps1" -Kit "$root/dist/lite-0.6.0-windows-x64.zip" -Destination "$dir/kit" -Std "$root/std"
$null = New-Item -ItemType Directory -Path "$dir/src/cmd/qt"
foreach ($name in 'semantics','syntax','workspace','query','json','inspect') {
    Copy-Item -Recurse -LiteralPath "$root/selfhost/src/$name" -Destination "$dir/src"
}
'import query; int Main(List<string> args) { return query.Run(args); }' | Set-Content -Encoding ascii "$dir/src/cmd/qt/main.lite"
Copy-Item -LiteralPath $kit.Lock -Destination "$dir/lite.toolchain.lock"
@'
[project]
name = "probe"
source = "src"

[targets]
qt = "cmd.qt"
'@ | Set-Content -Encoding ascii "$dir/lite.toml"
$lib = $env:LIB
$tools = $env:LITE_TOOLCHAIN
Push-Location $dir
try {
    $env:LIB = $kit.Lib
    $env:LITE_TOOLCHAIN = $kit.Toolchain
    & $kit.Native build --project lite.toml --target qt --profile dev --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2 1> build.json 2> build.err
    if ($LASTEXITCODE -ne 0) { throw "Build failed, see $dir/build.json and build.err" }
    $build = Get-Content -Raw -LiteralPath build.json | ConvertFrom-Json
    if (!$build.ok -or $build.backend -ne 'selfhost') { throw "Unexpected build response in $dir" }
    Write-Output $build.output
} finally {
    Pop-Location
    $env:LIB = $lib
    $env:LITE_TOOLCHAIN = $tools
}
