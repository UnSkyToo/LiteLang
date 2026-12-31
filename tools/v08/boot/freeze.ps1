#requires -Version 7.0
# Copy only enumerated originals to a fresh chain root. No generated table.
[CmdletBinding()]
param([string]$Source = (Get-Item "$PSScriptRoot/../../..").FullName,
      [Parameter(Mandatory)][string]$Runtime,
      [Parameter(Mandatory)][string]$Destination,
      [switch]$CoreOnly)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$run = (New-Item -ItemType Directory -Path $Destination).FullName
$base = (Get-Item -LiteralPath $Source).FullName
$manifest = "$run/input.json"
$public = if (!$CoreOnly) { & "$PSScriptRoot/public.ps1" -Source $base }
$hash = & "$PSScriptRoot/../../../bootstrap/inputs.ps1" -Source $base -Runtime $Runtime -Destination $manifest -Public $public -CoreOnly:$CoreOnly
$spec = Get-Content -LiteralPath $manifest -Raw | ConvertFrom-Json -AsHashtable
. "$PSScriptRoot/../../v07/g/process.ps1"
. "$PSScriptRoot/../../../bootstrap/stage.ps1"
Assert-BootFile $manifest $hash
foreach ($name in $spec.files.Keys) {
    Copy-BootFile "$base/$name" "$run/S/$name" $spec.files[$name]
}
foreach ($name in $spec.runtime.Keys) {
    Copy-BootFile "$Runtime/$name" "$run/runtime/$name" $spec.runtime[$name]
}
[pscustomobject]@{Source="$run/S"; Manifest=$manifest; ManifestHash=$hash; Runtime="$run/runtime"}
