# Run from an x64 MSVC developer shell. The probe log is kept with the executables.
param([string]$OutDir = (Join-Path $PSScriptRoot '..\..\target\v04-e\runtime'))
$ErrorActionPreference = 'Stop'
$runtime = Split-Path -Parent $PSScriptRoot
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path

function Assert-TableProcess($exe, $argument, $code, $pattern, [switch]$Probe) {
    $start = [System.Diagnostics.ProcessStartInfo]::new()
    $start.FileName = Join-Path $OutDir $exe
    $start.WorkingDirectory = $OutDir
    $start.Arguments = $argument
    $start.UseShellExecute = $false
    $start.EnvironmentVariables.Remove('LITE_TEST_COPIES')
    $start.EnvironmentVariables.Remove('LITE_TEST_LIST')
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $process = [System.Diagnostics.Process]::Start($start)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit(30000)) {
            $process.Kill()
            throw "$exe $argument timed out"
        }
        $output = $stdout.Result.Replace("`r`n", "`n")
        $errors = $stderr.Result.Replace("`r`n", "`n")
        if ($process.ExitCode -ne $code -or $errors -cnotmatch "\A$pattern\z" -or
            (!$Probe -and $output) -or ($Probe -and !$output)) {
            throw "$exe $argument exited $($process.ExitCode), stdout [$output], stderr [$errors]"
        }
        if ($Probe) {
            $log = Join-Path $OutDir 'table-probes.txt'
            [System.IO.File]::WriteAllText($log, $output + $errors)
            Write-Output ($output + $errors).TrimEnd()
        }
    } finally {
        $process.Dispose()
    }
}

Push-Location $OutDir
try {
    foreach ($mode in 'normal', 'test') {
        $exe = "table_$mode.exe"
        $flags = '/nologo', '/std:c11', '/O2', '/MT', '/utf-8', '/W4', '/WX'
        $report = ''
        if ($mode -eq 'test') {
            # The instrumented harness includes table.c to count slot copies.
            $flags += '/DLITE_TEST'
            $report = 'lite:alloc calls=\d+ live=0\n'
        } else {
            $flags += "$runtime\table.c"
        }
        cl.exe @flags "$runtime\core.c" "$PSScriptRoot\table_test.c" "/Fe:$exe"
        if ($LASTEXITCODE) { throw "Failed to build $exe" }
        Assert-TableProcess $exe '' 0 $report -Probe:($mode -eq 'test')
        foreach ($arg in 'overlap', 'zero', 'size') {
            Assert-TableProcess $exe $arg 1 'lite: invalid table layout\n'
        }
        foreach ($arg in 'before', 'end') {
            Assert-TableProcess $exe $arg 1 'lite: table index out of bounds\n'
        }
        Assert-TableProcess $exe overflow 1 'lite: table storage size overflow\n'
        $site = 'lite: lib/names\.lite:19:7: '
        Assert-TableProcess $exe negative 1 "${site}negative table capacity\n"
        Assert-TableProcess $exe duplicate 1 "${site}duplicate dictionary key\n"
        foreach ($arg in 'read', 'write') {
            Assert-TableProcess $exe $arg 1 "${site}missing dictionary key\n"
        }
        Write-Output "Table tests passed ($mode)"
    }
} finally {
    Pop-Location
}
