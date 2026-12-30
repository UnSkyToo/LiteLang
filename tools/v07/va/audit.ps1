#requires -Version 7.0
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
    [string]$VsSetupSha256 = ''
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$folder = (New-Item -ItemType Directory -Path $Log).FullName
$timer = [Diagnostics.Stopwatch]::StartNew()
$audit = $null
$summary = [ordered]@{format=1; status='incomplete'; code=2; difference=$null; events=0; starts=0; peakWorkers=0}
$command = [ordered]@{
    program=$Exe; sha256=$null; argv=$Argv; cwd=$Cwd; start=[DateTimeOffset]::UtcNow.ToString('o')
    expected=$Expected; exit=$null; env=$null; timeout=$Timeout; observer='VA-1'
}
function Write-AuditRecord([string]$Name,$Value) {
    [IO.File]::WriteAllText((Join-Path $folder $Name),(ConvertTo-Json -Depth 12 -InputObject $Value) + "`n")
}
try {
    if (!$IsWindows -or [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64') {
        throw 'Requires Windows x64 and x64 PowerShell'
    }
    if (!('LiteAudit.Audit' -as [type])) {
        Add-Type -Path "$PSScriptRoot/Trace.cs","$PSScriptRoot/Policy.cs"
    }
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
    $audit = [LiteAudit.Audit]::new($command.program,$Argv,$chain,$BuildCount,$Jobs,$Expected)
    $audit.Root($command.cwd)
    $audit.Root($tmp)
    foreach ($path in $WriteRoot) { $audit.Root($path) }
    $tools = @{}
    if ($chain) {
        if ($VsSetupSha256) {
            $base = [Environment]::GetFolderPath('CommonApplicationData')
            $tools["$base\Microsoft\VisualStudio\Setup\x64\Microsoft.VisualStudio.Setup.Configuration.Native.dll"] = $VsSetupSha256
        }
        $lock = Join-Path $PSScriptRoot '../../../bootstrap/L0.txt'
        if ((Get-FileHash -LiteralPath $lock).Hash -ne 'c69b223c68569e80f45b28b8099dae7837dc8ba8841055f8a8828333e3b7eeab') {
            throw 'Unexpected L0 for audit'
        }
        $l0 = ConvertFrom-StringData ([IO.File]::ReadAllText($lock))
        $tools["$chain\bin\llvm.txt"] = 'ebf667846f2ec1ea6c38180277cee441e103b881bdc3062c79b075359afde8b2'
        $tools["$chain\lib\runtime.txt"] = 'e41d913d2ec100d6723dcd75fe4de2829cc29765724ae070c5b64c8819e90373'
        $tools["$chain\bin\opt.exe"] = $l0.opt
        $tools["$chain\bin\llc.exe"] = $l0.llc
        $tools["$chain\bin\lld-link.exe"] = $l0.link
        if ($Jobs -gt 1 -or [IO.File]::Exists("$chain\bin\lite-jobs.exe")) {
            $tools["$chain\bin\lite-jobs.exe"] = '8ca6a0b67658c0280190c44abd49c869fd183c3c1783645b1a2cfdd99f0ed522'
        }
        foreach ($rt in 'rt','gc','rt_test','gc_test') { $tools["$chain\lib\lite_$rt.lib"] = $l0[$rt] }
        foreach ($key in $l0.Keys) {
            if (!$key.StartsWith('lib.')) { continue }
            $name = $key.Substring(4)
            $candidate = $null
            foreach ($dir in ([string]$Vars['LIB']).Split(';')) {
                if ($dir -and [IO.File]::Exists("$dir\$name")) { $candidate = "$dir\$name"; break }
            }
            if (!$candidate) { throw "Missing pinned library $name" }
            $tools[$candidate] = $l0[$key]
        }
    }
    Write-AuditRecord 'policy.json' ([ordered]@{
        inputs=$approved; tools=$tools; requireRead=$RequireRead; writeRoot=$WriteRoot
        builds=$BuildCount; jobs=$Jobs; frequency=$audit.Frequency
    })
    Write-AuditRecord 'command.json' $command
    foreach ($key in $approved.Keys) { $audit.Pin($key,$approved[$key],$false) }
    foreach ($key in $tools.Keys) { $audit.Pin($key,$tools[$key],$true) }
    foreach ($path in $RequireRead) { $audit.Need($path) }
    $audit.Run($command.cwd,$folder,$block,$Timeout,$command.stdinSha256)
    $text = [IO.File]::ReadAllText("$folder/stdout",[Text.UTF8Encoding]::new($false,$true))
    $summary.status = 'passed'
    $summary.code = 0
} catch {
    $cause = $_.Exception.GetBaseException()
    if ($cause.GetType().FullName -eq 'LiteAudit.Rejected') {
        $summary.status = 'rejected'
        $summary.code = 1
    }
    $summary.difference = $cause.Message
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
