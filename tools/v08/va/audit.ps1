#requires -Version 7.2
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Exe,
    [string[]]$Argv = @(),
    [Parameter(Mandatory)][string]$Cwd,
    [Parameter(Mandatory)][string]$Log,
    [hashtable]$Vars = @{},
    [int]$Expected = 0,
    [string]$InputText = '',
    [ValidateRange(1,86400)][int]$Timeout = 1800,
    [Parameter(Mandatory)][System.Collections.IDictionary]$Inputs,
    [string[]]$RequireRead = @(),
    [ValidateRange(0,65536)][int]$BuildCount = 0,
    [ValidateSet(1,2)][int]$Jobs = 1,
    [string[]]$WriteRoot = @(),
    [string]$VsSetupSha256 = '',
    [System.Collections.IDictionary]$PlatformInputs = @{}
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$folder = (New-Item -ItemType Directory -Path $Log).FullName
$timer = [Diagnostics.Stopwatch]::StartNew()
$audit = $null
$summary = [ordered]@{format=1; status='incomplete'; code=2; difference=$null; events=0; starts=0; peakWorkers=0}
$command = [ordered]@{
    program=$Exe; sha256=$null; argv=$Argv; cwd=$Cwd; start=[DateTimeOffset]::UtcNow.ToString('o')
    expected=$Expected; exit=$null; env=$null; timeout=$Timeout; observer='VA-2'
}
function Write-AuditRecord([string]$Name,$Value) {
    [IO.File]::WriteAllText((Join-Path $folder $Name),(ConvertTo-Json -Depth 12 -InputObject $Value) + "`n")
}
try {
    if (!$IsWindows -or [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64') {
        throw 'Requires Windows x64 and x64 PowerShell'
    }
    # Share the unmodified Win64 event source without binding a VA-1 policy
    # that may already be loaded in this PowerShell process.
    $trace = (Get-Item -LiteralPath "$PSScriptRoot/../../v07/va/Trace.cs").FullName
    $policy = Join-Path $PSScriptRoot 'Policy.cs'
    $command.traceSha256 = (Get-FileHash -LiteralPath $trace).Hash.ToLowerInvariant()
    $command.policySha256 = (Get-FileHash -LiteralPath $policy).Hash.ToLowerInvariant()
    $identity = "$($command.traceSha256)/$($command.policySha256)"
    if (!('LiteAudit08.Audit' -as [type])) {
        $source = [IO.File]::ReadAllText($trace).Replace('namespace LiteAudit {','namespace LiteAudit08 {')
        Add-Type -TypeDefinition ($source + "`n" + [IO.File]::ReadAllText($policy))
        [LiteAudit08.Audit]::SourceIdentity = $identity
    }
    if ([LiteAudit08.Audit]::SourceIdentity -cne $identity) { throw 'Changed observer, restart PowerShell' }
    $tmp = (New-Item -ItemType Directory -Path "$folder/tmp").FullName
    $environment = [ordered]@{
        SystemRoot=$env:SystemRoot; PATH=(Join-Path $env:SystemRoot 'System32'); TMP=$tmp; TEMP=$tmp
    }
    foreach ($key in $Vars.Keys) {
        if ($key -notin 'LIB','LITE_TOOLCHAIN','LITE_NATIVE','LITE_LLC','LITE_OPT','LITE_LINK','LITE_LLD' -or
            ([string]$Vars[$key]).Contains([char]0)) { throw "Unexpected variable $key" }
        $environment[$key] = [string]$Vars[$key]
    }
    $command.env = $environment
    $block = foreach ($key in ($environment.Keys | Sort-Object)) { "$key=$($environment[$key])" }
    $block = ($block -join [char]0) + [char]0 + [char]0
    $command.program = (Get-Item -LiteralPath $Exe).FullName
    $command.cwd = (Get-Item -LiteralPath $Cwd).FullName
    $bytes = [Text.UTF8Encoding]::new($false,$true).GetBytes($InputText)
    $command.stdinSha256 = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
    $stream = [IO.File]::Open("$folder/stdin",[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
    try { $stream.Write($bytes,0,$bytes.Length) } finally { $stream.Dispose() }
    $approved = @{}
    foreach ($key in $Inputs.Keys) {
        if (![IO.Path]::IsPathFullyQualified($key)) { throw "Expected absolute input $key" }
        $approved.Add([IO.Path]::GetFullPath($key),$Inputs[$key])
    }
    $command.sha256 = $approved[$command.program]
    if ($command.sha256) {
        # Keep the observed spelling as the key for case-sensitive JSON consumers.
        $approved.Remove($command.program)
        $approved.Add($command.program,$command.sha256)
    }
    $chain = [string]$Vars['LITE_TOOLCHAIN']
    $audit = [LiteAudit08.Audit]::new($command.program,$Argv,$chain,$BuildCount,$Jobs,$Expected)
    $audit.Root($command.cwd)
    $audit.Root($tmp)
    foreach ($path in $WriteRoot) { $audit.Root($path) }
    $tools = @{}
    if ($BuildCount -gt 0) {
        foreach ($key in $PlatformInputs.Keys) {
            if (![IO.Path]::IsPathFullyQualified($key)) { throw "Expected absolute platform input $key" }
            $tools.Add([IO.Path]::GetFullPath($key),$PlatformInputs[$key])
        }
        if ($VsSetupSha256) {
            $base = [Environment]::GetFolderPath('CommonApplicationData')
            $setup = "$base\Microsoft\VisualStudio\Setup\x64\Microsoft.VisualStudio.Setup.Configuration.Native.dll"
            if ($tools.ContainsKey($setup) -and $tools[$setup] -ne $VsSetupSha256) {
                throw [LiteAudit08.Rejected]::new("Conflicting pin $setup")
            }
            $tools[$setup] = $VsSetupSha256
        }
    }
    Write-AuditRecord 'policy.json' ([ordered]@{
        inputs=$approved; tools=$tools; requireRead=$RequireRead; writeRoot=$WriteRoot
        builds=$BuildCount; jobs=$Jobs; frequency=$audit.Frequency
    })
    Write-AuditRecord 'command.json' $command
    $audit.Configure($command.cwd,[string]$Vars['LIB'])
    foreach ($key in $approved.Keys) { $audit.Pin($key,$approved[$key],$false) }
    foreach ($key in $tools.Keys) { $audit.Pin($key,$tools[$key],$true) }
    foreach ($path in $RequireRead) { $audit.Need($path) }
    $audit.Run($command.cwd,$folder,$block,$Timeout,$command.stdinSha256)
    $text = [IO.File]::ReadAllText("$folder/stdout",[Text.UTF8Encoding]::new($false,$true))
    $summary.status = 'passed'
    $summary.code = 0
} catch {
    $cause = $_.Exception.GetBaseException()
    if ($cause.GetType().FullName -eq 'LiteAudit08.Rejected') {
        $summary.status = 'rejected'
        $summary.code = 1
    }
    $summary.difference = $cause.Message
    if ($audit) { $summary.observedEvents = $audit.Events }
    $summary.detail = $_.Exception.ToString()
} finally {
    if ($audit) {
        $command.exit = $audit.ExitCode
        $summary.events = $audit.Events
        $summary.starts = $audit.Starts
        $summary.peakWorkers = $audit.Peak
    }
    $command.elapsed_ms = $timer.ElapsedMilliseconds
    Write-AuditRecord 'command.json' $command
    $summary.sha256 = [ordered]@{}
    foreach ($name in 'command.json','policy.json','stdin','stdout','stderr','events.jsonl') {
        if (Test-Path -LiteralPath "$folder/$name" -PathType Leaf) {
            $summary.sha256[$name] = (Get-FileHash -LiteralPath "$folder/$name").Hash.ToLowerInvariant()
        } elseif ($summary.code -eq 0) { throw "Missing evidence $name" }
    }
    if ($summary.code -eq 0 -and $summary.sha256.stdin -cne $command.stdinSha256) {
        $summary.status = 'rejected'
        $summary.code = 1
        $summary.difference = 'Changed stdin after observation'
    }
    Write-AuditRecord 'audit.json' $summary
}
if ($summary.code) { throw "VA $($summary.status) in $folder. $($summary.difference)" }
$text
