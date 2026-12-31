#requires -Version 7.2
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Root,
      [Parameter(Mandatory)][ValidateSet('export','index')][string]$Mode,
      [Parameter(Mandatory)][string]$Pins,
      [Parameter(Mandatory)][string]$Log)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$files = Get-Content -LiteralPath $Pins -Raw | ConvertFrom-Json -AsHashtable
$inputs = @{}
foreach ($name in $files.Keys) {
    $inputs.Add((Join-Path $Root $name),$files[$name])
}
$params = @{
    Exe = Join-Path $Root 'lite.exe'
    Cwd = Split-Path -Parent $Log
    Argv = @('learn',"--$Mode",'--json')
    Log = $Log
    Inputs = $inputs
    RequireRead = @($inputs.Keys)
}
$null = & "$PSScriptRoot/../va/audit.ps1" @params
if ((Get-Item -LiteralPath "$Log/stderr").Length) { throw "Unexpected knowledge stderr in $Log" }
$hash = (Get-FileHash -LiteralPath "$Log/audit.json").Hash.ToLowerInvariant()
$null = & "$PSScriptRoot/../va/check.ps1" -Log $Log -AuditSha256 $hash
