#requires -Version 7.4
# Development experiment only. Run separately for each audited downstream kit.
param(
    [Parameter(Mandatory)][string]$Generator,
    [Parameter(Mandatory)][string]$Kit,
    [Parameter(Mandatory)][string]$StdJson,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$compiler = (Resolve-Path "$Kit/native.exe").Path
$env:LITE_TOOLCHAIN = (Resolve-Path "$Kit/toolchain").Path
$probe = (Resolve-Path -LiteralPath $Generator).Path
$std = (Resolve-Path -LiteralPath $StdJson).Path
$out = (New-Item -ItemType Directory -Path $Destination).FullName
$utf8 = [Text.UTF8Encoding]::new($false,$true)
Copy-Item "$root/tests/v08/codec/x06" "$out/inputs" -Recurse
Copy-Item $std "$out/json.lite"
Copy-Item "$out/inputs/src" "$out/src" -Recurse
Copy-Item "$out/inputs/lite.toml" "$out/lite.toml"

function Get-Digest([string]$file) { (Get-FileHash -LiteralPath $file).Hash }
function Get-Plan {
    [ordered]@{
        generator = Get-Digest $probe
        compiler = Get-Digest $compiler
        manifest = Get-Digest "$out/lite.toml"
        model = Get-Digest "$out/src/model/model.lite"
        host = Get-Digest "$out/inputs/src/app/main.lite"
        stdJson = Get-Digest "$out/json.lite"
        expansion = Get-Digest "$out/src/app/derived.lite"
        client = Get-Digest "$out/src/app/main.lite"
    } | ConvertTo-Json -Compress
}
function Assert-Fresh {
    if ((Get-Plan) -cne [IO.File]::ReadAllText("$out/plan.json") -or
        (Get-Digest $std) -cne (Get-Digest "$out/json.lite")) { throw 'stale generation plan' }
}
foreach ($name in 'first','second') {
    & $probe --project "$out/inputs/lite.toml" --target app > "$out/$name.lite" 2> "$out/$name.err"
    if ($LASTEXITCODE -ne 0) { throw "derive $name exited $LASTEXITCODE" }
}
if ((Get-Digest "$out/first.lite") -cne (Get-Digest "$out/second.lite")) { throw 'unstable expansion' }
Copy-Item "$out/first.lite" "$out/src/app/derived.lite"
Copy-Item "$out/inputs/client.lite" "$out/src/app/main.lite" -Force
if ((Get-Digest "$out/src/model/model.lite") -cne (Get-Digest "$out/inputs/src/model/model.lite")) { throw 'changed model' }
[IO.File]::WriteAllText("$out/plan.json",(Get-Plan),$utf8)
Assert-Fresh
foreach ($name in 'json.lite','src/app/derived.lite','src/model/model.lite') {
    $original = [IO.File]::ReadAllBytes("$out/$name")
    [IO.File]::AppendAllText("$out/$name","// stale`n",$utf8)
    try {
        Assert-Fresh
        throw "accepted changed $name"
    } catch {
        if ($_.Exception.Message -cne 'stale generation plan') { throw }
        Add-Content -LiteralPath "$out/rejected.txt" -Value $name
    } finally { [IO.File]::WriteAllBytes("$out/$name",$original) }
    Assert-Fresh
}
. "$root/tools/toolchain/common.ps1"
$null = Enter-LiteMsvc
Push-Location $out
try {
    & $compiler build --project lite.toml --target app --no-cache --no-gc --profile dev --linker lld --jobs 1 --json > build.json
    if ($LASTEXITCODE -ne 0) { throw 'expansion failed to compile' }
    Assert-Fresh
    $build = Get-Content build.json -Raw | ConvertFrom-Json
    if (!$build.ok -or !$build.output) { throw 'missing expansion output' }
    & $build.output > actual.txt 2> actual.err
    if ($LASTEXITCODE -ne 0 -or (Get-Item actual.err).Length -ne 0 -or
        (Get-Digest ./actual.txt) -cne (Get-Digest ./inputs/expected.txt)) { throw 'hand-written comparison failed' }
    Get-Content actual.txt
} finally { Pop-Location }
