# Run from an x64 MSVC developer shell. All build products stay under target.
param([string]$OutDir = (Join-Path $PSScriptRoot '..\..\target\runtime'))
$ErrorActionPreference = 'Stop'
$runtime = Split-Path -Parent $PSScriptRoot
New-Item -ItemType Directory -Force $outDir | Out-Null
$outDir = (Resolve-Path -LiteralPath $outDir).Path

function Assert-RuntimeProcess($name, $argument, $code, $expectedBytes, $stderrPattern, $rawError = $false, $listFlag = $null) {
    $start = [System.Diagnostics.ProcessStartInfo]::new()
    $start.FileName = Join-Path $outDir "$name.exe"
    $start.WorkingDirectory = $outDir
    $start.Arguments = $argument
    $start.UseShellExecute = $false
    $start.EnvironmentVariables.Remove('LITE_TEST_COPIES')
    $start.EnvironmentVariables.Remove('LITE_TEST_LIST')
    if ($null -ne $listFlag) { $start.EnvironmentVariables['LITE_TEST_LIST'] = $listFlag }
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $process = [System.Diagnostics.Process]::Start($start)
    $errorBytes = [System.IO.MemoryStream]::new()
    $err = $process.StandardError.BaseStream.CopyToAsync($errorBytes)
    $output = [System.IO.MemoryStream]::new()
    $stdout = $process.StandardOutput.BaseStream.CopyToAsync($output)
    if (!$process.WaitForExit(30000)) {
        $process.Kill()
        throw "$name $argument timed out"
    }
    $err.Wait()
    $stdout.Wait()
    $bytes = [System.BitConverter]::ToString($output.ToArray())
    $stderr = [System.Text.Encoding]::UTF8.GetString($errorBytes.ToArray())
    if (!$rawError) { $stderr = $stderr.Replace("`r`n", "`n") }
    if ($process.ExitCode -ne $code -or $bytes -cne $expectedBytes -or
        $stderr -cnotmatch "\A$stderrPattern\z") {
        throw "$name $argument exited $($process.ExitCode), stdout bytes [$bytes], stderr [$stderr]"
    }
    $output.Dispose()
    $errorBytes.Dispose()
    $process.Dispose()
}

Push-Location $outDir
try {
    foreach ($mode in 'normal', 'test') {
        $flags = '/nologo', '/std:c11', '/O2', '/MT', '/utf-8', '/W4', '/WX'
        $coreReport = $gcReport = $allocReport = ''
        if ($mode -eq 'test') {
            $flags += '/DLITE_TEST'
            $coreReport = 'lite:alloc calls=2 live=1\nlite:alloc calls=2 live=0\nlite:alloc calls=\d+ live=0\n'
            $gcReport = 'lite:gc live=2\nlite:gc live=0\nlite:alloc calls=9 live=0\n'
            $allocReport = 'lite:alloc calls=\d+ live=0\n'
        }
        cl.exe @flags "$runtime\core.c" "$runtime\io.c" "$PSScriptRoot\core_test.c" "/Fe:core_$mode.exe"
        if ($LASTEXITCODE) { throw "Failed to build core_$mode" }
        $line = '41-E4-B8-AD-F0-9F-91-A9-E2-80-8D-F0-9F-92-BB-00-0A-41-0A'
        Assert-RuntimeProcess "core_$mode" '' 0 $line $coreReport
        $zeros = 'lite:list copies=0 retains=0 releases=0\n'
        $coreWithList = $coreReport.Replace('lite:alloc', $zeros + 'lite:alloc')
        Assert-RuntimeProcess "core_$mode" '' 0 $line $coreWithList -listFlag '1'
        Assert-RuntimeProcess "core_$mode" length 1 '' 'lite: string too long\n'
        Assert-RuntimeProcess "core_$mode" overflow 1 '' 'lite: 12:7: integer overflow\n'
        Assert-RuntimeProcess "core_$mode" division 1 '' 'lite: 23:14: division by zero\n'
        Assert-RuntimeProcess "core_$mode" print_panic 1 '41-E4-B8-AD-F0-9F-92-A1-5A-0A' 'lite: 23:14: division by zero\n'
        foreach ($arg in 'negative', 'eof') {
            Assert-RuntimeProcess "core_$mode" $arg 1 '' 'lite: 4:7: byte index out of bounds\n'
        }
        Assert-RuntimeProcess "core_$mode" inside 1 '' 'lite: 4:7: not a UTF-8 scalar boundary\n'
        foreach ($arg in 'surrogate', 'too_high') {
            Assert-RuntimeProcess "core_$mode" $arg 1 '' 'lite: invalid Unicode scalar\n'
        }
        $boundaries = 0, 1, 4, 8, 9
        $rangeError = 'lite: 5:9: invalid UTF-8 byte range\n'
        foreach ($start in 0..9) {
            foreach ($end in $start..9) {
                if ($start -in $boundaries -and $end -in $boundaries) {
                    Assert-RuntimeProcess "core_$mode" "$start $end" 0 '' ''
                } else {
                    Assert-RuntimeProcess "core_$mode" "$start $end" 1 '' $rangeError
                }
            }
        }
        foreach ($arg in '-1 1', '0 10', '8 4') {
            Assert-RuntimeProcess "core_$mode" $arg 1 '' $rangeError
        }

        # Link list storage without GC or I/O. Check both the opt-in and legacy reports.
        cl.exe @flags "$runtime\core.c" "$runtime\list.c" "$PSScriptRoot\list_test.c" "/Fe:list_$mode.exe"
        if ($LASTEXITCODE) { throw "Failed to build list_$mode" }
        $list = "list_$mode"
        Assert-RuntimeProcess $list sample 0 '' $allocReport
        Assert-RuntimeProcess $list sample 0 '' $allocReport -listFlag '10'
        $counts = @{
            sample   = 'copies=4 retains=0 releases=2'
            nested   = 'copies=3 retains=3 releases=6'
            empty    = 'copies=0 retains=0 releases=2'
            partial  = 'copies=0 retains=0 releases=1'
            reuse    = 'copies=2 retains=0 releases=2'
            freeze   = 'copies=0 retains=0 releases=1'
            snapshot = 'copies=2 retains=0 releases=2'
        }
        foreach ($arg in $counts.Keys) {
            $report = if ($mode -eq 'test') { "lite:list $($counts[$arg])\n$allocReport" } else { '' }
            Assert-RuntimeProcess $list $arg 0 '' $report -listFlag '1'
        }
        foreach ($arg in 'zero', 'alignment', 'stride', 'overaligned') {
            Assert-RuntimeProcess $list $arg 1 '' 'lite: invalid list element layout\n'
        }
        Assert-RuntimeProcess $list overflow 1 '' 'lite: list storage size overflow\n'
        Assert-RuntimeProcess $list length 1 '' 'lite: list too long\n'
        $site = 'lite: lib/items\.lite:17:9: list '
        Assert-RuntimeProcess $list remove 1 '' "${site}RemoveLast on empty builder length=0\n"
        $errors = @{
            reserve  = 'negative capacity: capacity=-1'
            set      = 'index out of bounds: index=3'
            negative = 'index out of bounds: index=-1'
            end      = 'index out of bounds: index=3'
            before   = 'offset out of bounds: ^4'
            after    = 'offset out of bounds: ^-2147483648'
            reversed = 'range out of bounds: start=2 end=1'
            start    = 'range out of bounds: start=-1 end=3'
            past     = 'range out of bounds: start=0 end=4'
        }
        foreach ($arg in $errors.Keys) {
            $message = [regex]::Escape($errors[$arg])
            Assert-RuntimeProcess $list $arg 1 '' "$site$message length=3\n"
        }

        cl.exe @flags "$runtime\core.c" "$runtime\gc.c" "$PSScriptRoot\gc_test.c" "/Fe:gc_$mode.exe"
        if ($LASTEXITCODE) { throw "Failed to build gc_$mode" }
        Assert-RuntimeProcess "gc_$mode" '' 0 '' $gcReport

        cl.exe @flags "$runtime\core.c" "$PSScriptRoot\io_mock_test.c" "/Fe:mock_$mode.exe"
        if ($LASTEXITCODE) { throw "Failed to build mock_$mode" }
        Assert-RuntimeProcess "mock_$mode" '' 0 '' "lite: stdout write failed\n$allocReport"

        cl.exe @flags "$runtime\core.c" "$runtime\io.c" "$PSScriptRoot\io_test.c" "/Fe:io_$mode.exe"
        if ($LASTEXITCODE) { throw "Failed to build io_$mode" }
        $raw = 'EF-BB-BF-0D-0A-E4-B8-AD-00-1A-5A'
        $rawLine = "\uFEFF\r\n中\x00\x1aZ\n"
        Assert-RuntimeProcess "io_$mode" '' 0 $raw ($rawLine + $allocReport.Replace('\n', '\r\n')) $true
        foreach ($size in 'short', 'long') {
            Assert-RuntimeProcess "io_$mode" "stdout $size" 2 '' ''
            Assert-RuntimeProcess "io_$mode" "stderr $size" 2 '' ''
            Assert-RuntimeProcess "io_$mode" "print $size" 1 '' 'lite: stdout write failed\n'
        }
        Write-Output "Runtime tests passed ($mode)"
    }
} finally {
    Pop-Location
}
