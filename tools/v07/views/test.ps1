# Fresh C0 build of a client in a separate module, with no backend sources.
[CmdletBinding()]
param(
    [ValidatePattern('^[a-zA-Z0-9_-]+$')]
    [string]$Run = (Get-Date -Format 'yyyyMMdd-HHmmss-fff')
)

$ErrorActionPreference = 'Stop'
$root = (Get-Item -LiteralPath "$PSScriptRoot/../../..").FullName
$dir = (New-Item -ItemType Directory -Path "$root/target/v07/VIEWS/probe/$Run").FullName
$kit = & "$root/bootstrap/prepare.ps1" -Kit "$root/dist/lite-0.6.0-windows-x64.zip" -Destination "$dir/kit" -Std "$root/std"
$null = New-Item -ItemType Directory -Path "$dir/src/cmd/views"
Copy-Item -Recurse -LiteralPath "$root/selfhost/src/semantics", "$root/selfhost/src/syntax" -Destination "$dir/src"
Copy-Item -LiteralPath "$PSScriptRoot/main.lite" -Destination "$dir/src/cmd/views"
Copy-Item -LiteralPath "$root/examples/batch.lite" -Destination $dir
Copy-Item -LiteralPath $kit.Lock -Destination "$dir/lite.toolchain.lock"
@'
[project]
name = "views"
source = "src"

[targets]
views = "cmd.views"
'@ | Set-Content -LiteralPath "$dir/lite.toml" -Encoding ascii

$lib = $env:LIB
$tools = $env:LITE_TOOLCHAIN
Push-Location $dir
try {
    $env:LIB = $kit.Lib
    $env:LITE_TOOLCHAIN = $kit.Toolchain
    & $kit.Native build --project lite.toml --target views --profile dev --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2 1> build.json 2> build.err
    if ($LASTEXITCODE -ne 0) { throw "C0 build failed, see $dir/build.json and build.err" }
    $build = Get-Content -Raw -LiteralPath build.json | ConvertFrom-Json
    if (!$build.ok -or $build.backend -ne 'selfhost') { throw "Unexpected build response in $dir" }
    & $build.output batch.lite 1> probe.out 2> probe.err
    $code = $LASTEXITCODE
    $code | Set-Content -LiteralPath probe.status -Encoding ascii
    if ($code -ne 0 -or (Get-Content -Raw -LiteralPath probe.out).TrimEnd() -cne 'views 0' -or
        (Get-Item -LiteralPath probe.err).Length -gt 0) {
        throw "View probe failed at $code, see $dir"
    }
    Write-Output "Views passed in $dir"
} finally {
    Pop-Location
    $env:LIB = $lib
    $env:LITE_TOOLCHAIN = $tools
}
