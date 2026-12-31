#requires -Version 7.4
param(
    [Parameter(Mandatory)][string]$Lite,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$r = (New-Item -ItemType Directory -Path $Destination).FullName
$null = New-Item -ItemType Directory "$r/src/cmd/codec"
Copy-Item "$root/sdk/lite.toml" "$r/lite.toml"
Copy-Item "$root/sdk/src/protocol" "$r/src/protocol" -Recurse
Copy-Item "$root/tests/v08/codec/negative/private.lite" "$r/src/cmd/codec/private.lite"
& $Lite check --project "$r/lite.toml" --target codec --no-gc --json > "$r/check.json"
if ($LASTEXITCODE -ne 1) { throw 'expected rejection of the private constructor' }
$check = Get-Content "$r/check.json" -Raw | ConvertFrom-Json
$diag = $check.diagnostics[0]
if ($check.ok -or $check.truncated -or $check.diagnostics.Count -ne 1 -or
    $diag.code -cne 'E0604' -or $diag.phase -cne 'name' -or
    $diag.primary.file -cne 'src/cmd/codec/private.lite' -or
    $diag.primary.start -ne 212 -or $diag.primary.end -ne 225 -or
    $diag.related[0].reason -cne 'type_declaration' -or
    $diag.related[0].file -cne 'src/protocol/agent.lite') { throw 'unexpected rejection' }
Write-Output 'E0604 AgentResponse [212,225)'
