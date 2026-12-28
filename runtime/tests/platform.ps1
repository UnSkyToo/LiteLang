# Run from an x64 MSVC developer shell on an NTFS volume.
param([string]$OutDir = (Join-Path $PSScriptRoot '..\..\target\v04-f\platform'))
$ErrorActionPreference = 'Stop'
$runtime = Split-Path -Parent $PSScriptRoot
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path

function Assert-PlatformProcess($Name, $Arguments, $Code, $Pattern) {
    $start = [System.Diagnostics.ProcessStartInfo]::new()
    $start.FileName = Join-Path $OutDir "$Name.exe"
    $start.WorkingDirectory = $fixture
    $start.Arguments = $Arguments
    $start.UseShellExecute = $false
    $start.RedirectStandardError = $true
    $start.RedirectStandardOutput = $true
    $start.EnvironmentVariables.Remove('LITE_TEST_LIST')
    $start.EnvironmentVariables.Remove('LITE_TEST_COPIES')
    $process = [System.Diagnostics.Process]::Start($start)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit(30000)) {
            $process.Kill()
            throw "$Name timed out"
        }
        $message = $stderr.Result.Replace([string][char]13, '')
        if ($process.ExitCode -ne $Code -or $stdout.Result -or $message -cnotmatch "\A$Pattern\z") {
            throw "$Name exited $($process.ExitCode), stdout [$($stdout.Result)], stderr [$message]"
        }
    } finally {
        $process.Dispose()
    }
}

$unicode = [string][char]0x4e2d + [char]::ConvertFromUtf32(0x1f600)
$fixture = Join-Path $OutDir "$unicode $([Guid]::NewGuid())"
$folder = Join-Path $fixture 'folder'
$junction = Join-Path $fixture 'junction'
New-Item -ItemType Directory -Path $folder -Force | Out-Null
New-Item -ItemType Junction -Path $junction -Target $folder | Out-Null

Push-Location $OutDir
try {
    foreach ($mode in 'normal', 'test') {
        $flags = '/nologo', '/std:c11', '/utf-8', '/O2', '/MT', '/W4', '/WX'
        $report = ''
        if ($mode -eq 'test') {
            $flags += '/DLITE_TEST'
            $report = 'lite:alloc calls=\d+ live=0\n'
        }
        cl.exe @flags "$runtime\core.c" "$runtime\list.c" "$runtime\fs.c" "$runtime\args.c" "$PSScriptRoot\platform_test.c" "/Fe:platform_$mode.exe"
        if ($LASTEXITCODE) { throw "Failed to build platform_$mode" }
        Assert-PlatformProcess "platform_$mode" ('"" "two words" "a\"b" a\b\ -- -flag ' + $unicode) 0 $report
        Assert-PlatformProcess "platform_$mode" 'bad' 2 "lite: invalid Unicode in argument 2\n$report"

        cl.exe @flags "$runtime\core.c" "$runtime\list.c" "$PSScriptRoot\platform_mock_test.c" "/Fe:platform_mock_$mode.exe"
        if ($LASTEXITCODE) { throw "Failed to build platform_mock_$mode" }
        Assert-PlatformProcess "platform_mock_$mode" '' 0 $report
    }
    # The native test removes exactly the files it created. Nonrecursive
    # cleanup also checks for leaked handles or unexpected files.
    [System.IO.Directory]::Delete($junction)
    [System.IO.Directory]::Delete($folder)
    [System.IO.Directory]::Delete($fixture)
    Write-Output 'Platform runtime, arguments and fault injection passed.'
} finally {
    Pop-Location
}
