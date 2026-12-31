#requires -Version 7.4
# X06 development only. Build a single temporary front-end client.
param(
    [Parameter(Mandatory)][string]$C0,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$old = (Resolve-Path -LiteralPath $C0).Path
$env:LITE_TOOLCHAIN = "$old/toolchain"
if ((& "$old/lite.exe" --version) -cne 'lite 0.7.0') { throw 'expected C0' }
$dir = (New-Item -ItemType Directory -Path $Destination).FullName
$null = New-Item -ItemType Directory "$dir/src/probe"
foreach ($name in 'syntax','semantics','metadata','json') {
    Copy-Item "$root/selfhost/src/$name" "$dir/src/$name" -Recurse
}
Copy-Item "$PSScriptRoot/derive.lite" "$dir/src/probe/derive.lite"
[IO.File]::WriteAllText("$dir/lite.toml",'[project]
name = "generator"
source = "src"
[targets]
probe = "probe"
',[Text.UTF8Encoding]::new($false))
. "$root/tools/toolchain/common.ps1"
$null = Enter-LiteMsvc
Push-Location $dir
try {
    & "$old/lite.exe" check --project lite.toml --target probe --no-gc --json > check.json
    if ($LASTEXITCODE -ne 0) { throw 'probe check failed' }
    & "$root/tools/v08/develop.ps1" -Task {
        & "$old/native.exe" build --project lite.toml --target probe --no-cache --no-gc --jobs 1 --profile dev --linker lld --json > build.json
        if ($LASTEXITCODE -ne 0) { throw 'probe build failed' }
    }
    (Get-Content build.json -Raw | ConvertFrom-Json).output
} finally { Pop-Location }
