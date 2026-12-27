# Run from an x64 MSVC developer shell. All build products stay under target.
$ErrorActionPreference = 'Stop'
$runtime = Split-Path -Parent $PSScriptRoot
$outDir = Join-Path $runtime '..\target\runtime'
New-Item -ItemType Directory -Force $outDir | Out-Null

function Assert-RuntimeProcess($name, $argument, $code, $expectedBytes, $stderrPattern) {
    $start = [System.Diagnostics.ProcessStartInfo]::new()
    $start.FileName = Join-Path $outDir "$name.exe"
    $start.Arguments = $argument
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $process = [System.Diagnostics.Process]::Start($start)
    $err = $process.StandardError.ReadToEndAsync()
    $output = [System.IO.MemoryStream]::new()
    $process.StandardOutput.BaseStream.CopyTo($output)
    $process.WaitForExit()
    $bytes = [System.BitConverter]::ToString($output.ToArray())
    $stderr = $err.Result.Replace("`r`n", "`n")
    if ($process.ExitCode -ne $code -or $bytes -cne $expectedBytes -or
        $stderr -cnotmatch "\A$stderrPattern\z") {
        throw "$name $argument exited $($process.ExitCode), stdout bytes [$bytes], stderr [$stderr]"
    }
    $output.Dispose()
    $process.Dispose()
}

Push-Location $outDir
try {
    foreach ($mode in 'normal', 'test') {
        $flags = '/nologo', '/std:c11', '/O2', '/MT', '/utf-8', '/W4', '/WX'
        $coreReport = $gcReport = ''
        if ($mode -eq 'test') {
            $flags += '/DLITE_TEST'
            $coreReport = 'lite:alloc calls=2 live=1\nlite:alloc calls=2 live=0\nlite:alloc calls=\d+ live=0\n'
            $gcReport = 'lite:gc live=2\nlite:gc live=0\nlite:alloc calls=6 live=0\n'
        }
        cl.exe @flags "$runtime\core.c" "$PSScriptRoot\core_test.c" "/Fe:core_$mode.exe"
        if ($LASTEXITCODE) { throw "Failed to build core_$mode" }
        $line = '41-E4-B8-AD-F0-9F-91-A9-E2-80-8D-F0-9F-92-BB-00-0A-41-0A'
        Assert-RuntimeProcess "core_$mode" '' 0 $line $coreReport
        Assert-RuntimeProcess "core_$mode" length 1 '' 'lite: string too long\n'
        Assert-RuntimeProcess "core_$mode" overflow 1 '' 'lite: 12:7: integer overflow\n'
        Assert-RuntimeProcess "core_$mode" division 1 '' 'lite: 23:14: division by zero\n'

        cl.exe @flags "$runtime\core.c" "$runtime\gc.c" "$PSScriptRoot\gc_test.c" "/Fe:gc_$mode.exe"
        if ($LASTEXITCODE) { throw "Failed to build gc_$mode" }
        Assert-RuntimeProcess "gc_$mode" '' 0 '' $gcReport
        Write-Output "Runtime tests passed ($mode)"
    }
} finally {
    Pop-Location
}
