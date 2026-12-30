#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Chain,
    [Parameter(Mandatory)][string]$Stage,
    [Parameter(Mandatory)][string]$ReceiptHash,
    [Parameter(Mandatory)][string]$Destination
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/process.ps1"
$folder = (Get-Item -LiteralPath "$Chain/$Stage").FullName
if ((Get-Lite07Hash "$folder/record.json") -cne $ReceiptHash) { throw 'Receipt changed' }
$stageData = Get-Content -LiteralPath "$folder/record.json" -Raw | ConvertFrom-Json -AsHashtable -Depth 80
if (!$stageData.audit -or $stageData.status -cne 'complete') { throw 'No complete audit' }
$dir = (New-Item -ItemType Directory -Path $Destination).FullName
$reports = [ordered]@{}
foreach ($action in $stageData.actions) {
    if ($reports.Contains($action.name)) { throw "Repeated action $($action.name)" }
    $log = Join-Path "$folder/log" $action.name
    $report = & "$PSScriptRoot/../va/check.ps1" -Log $log -AuditSha256 $action.audit
    if (!$report) { throw "No independent result for $log" }
    $reports.Add($action.name, $report)
    Write-Lite07Json "$dir/actions.json" $reports
}
if ((Get-Lite07Hash "$folder/record.json") -cne $ReceiptHash) { throw 'Changed receipt after review' }
Write-Lite07Json "$dir/result.json" ([ordered]@{
    stage=$Stage; receipt=$ReceiptHash; source=$stageData.source; actions=$reports.Count
    report=Get-Lite07Hash "$dir/actions.json"; status='passed'
})
$dir
