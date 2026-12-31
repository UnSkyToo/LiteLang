#requires -Version 7.0
# Serialize memory-intensive development builds across the shared checkout.
# This is a development aid, never part of the controlled boot process.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][scriptblock]$Task,
    [ValidateRange(1,60)][int]$Minutes = 20
)
$ErrorActionPreference = 'Stop'
$gate = [Threading.Mutex]::new($false, 'Local\LiteLang-0.8-dev-build')
$entered = $false
try {
    try {
        $entered = $gate.WaitOne([TimeSpan]::FromMinutes($Minutes))
    } catch [Threading.AbandonedMutexException] {
        $entered = $true
        throw 'Previous build was interrupted. Check its state before retrying.'
    }
    if (!$entered) { throw 'Development build queue timed out' }
    $limit = [DateTime]::UtcNow.AddMinutes($Minutes)
    while ((Get-CimInstance Win32_OperatingSystem).FreeVirtualMemory -lt 3MB) {
        # FreeVirtualMemory is reported in KiB. Keep 3 GiB of available commit.
        if ([DateTime]::UtcNow -ge $limit) { throw 'Less than 3 GiB available commit' }
        Start-Sleep -Seconds 5
    }
    & $Task
} finally {
    if ($entered) { $gate.ReleaseMutex() }
    $gate.Dispose()
}
