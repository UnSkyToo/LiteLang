# A21. Run in an x64 MSVC developer shell with PowerShell 7.
param([string]$OutDir = (Join-Path $PSScriptRoot '..\..\target\v06\process\run'))
$ErrorActionPreference = 'Stop'
$runtime = Split-Path -Parent $PSScriptRoot
$worker = Join-Path $runtime '..\tests\v06\process\worker.c'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path
$work = Join-Path $OutDir "工作 😀 $([Guid]::NewGuid())"
New-Item -ItemType Directory -Path $work | Out-Null
$tool = Join-Path $OutDir '回显 😀.exe'

function Invoke-ProcessFixture([string]$Name, [bool]$Probe, [bool]$Mock) {
    $start = [System.Diagnostics.ProcessStartInfo]::new()
    $start.FileName = Join-Path $OutDir "$Name.exe"
    $start.WorkingDirectory = $OutDir
    $start.UseShellExecute = $false
    $start.RedirectStandardError = $true
    $start.RedirectStandardOutput = $true
    $start.Environment.Remove('LITE_TEST_LIST') | Out-Null
    $start.Environment.Remove('LITE_TEST_COPIES') | Out-Null
    if (!$Mock) { $start.ArgumentList.Add($start.FileName) }
    $start.ArgumentList.Add($tool)
    $start.ArgumentList.Add($work)
    $child = [System.Diagnostics.Process]::Start($start)
    try {
        $stdout = $child.StandardOutput.ReadToEndAsync()
        $stderr = $child.StandardError.ReadToEndAsync()
        if (!$child.WaitForExit(45000)) {
            $child.Kill($true)
            throw "$Name exceeded the 45s external timeout"
        }
        $log = $stdout.Result.Replace([string][char]13, '')
        $report = $stderr.Result.Replace([string][char]13, '')
        if (($log + $report).Contains('private-a21-marker')) {
            throw "$Name leaked its synthetic environment value"
        }
        [IO.File]::WriteAllText((Join-Path $OutDir "$Name.stdout"), $log)
        [IO.File]::WriteAllText((Join-Path $OutDir "$Name.stderr"), $report)
        $log.TrimEnd()
        if ($report) { $report.TrimEnd() }
        $expected = if ($Probe) { '\Alite:alloc calls=\d+ live=0\n\z' } else { '\A\z' }
        if ($child.ExitCode -ne 0 -or $report -cnotmatch $expected -or
            $log -cnotmatch 'handles before=(\d+) after=\1\n\z') {
            throw "$Name failed with exit $($child.ExitCode), see $OutDir"
        }
    } finally {
        $child.Dispose()
    }
}

Push-Location $OutDir
try {
    $common = '/nologo', '/std:c11', '/utf-8', '/O2', '/MT', '/W4', '/WX'
    cl.exe @common $worker "/Fe:$tool"
    if ($LASTEXITCODE) { throw 'Worker compilation failed' }
    foreach ($mode in 'normal', 'test') {
        $flags = $common
        if ($mode -eq 'test') { $flags += '/DLITE_TEST' }
        cl.exe @flags /c "$runtime\core.c" "$runtime\list.c" "$runtime\fs.c" "$runtime\process.c"
        if ($LASTEXITCODE) { throw "Runtime compilation failed in $mode" }
        foreach ($suite in 'process', 'process_mock') {
            $name = "$($suite)_$mode"
            $objects = 'core.obj', 'list.obj', 'fs.obj'
            if ($suite -eq 'process') { $objects += 'process.obj' }
            cl.exe @flags "$PSScriptRoot\$($suite)_test.c" @objects "/Fe:$name.exe"
            if ($LASTEXITCODE) { throw "$name compilation failed" }
            Invoke-ProcessFixture $name ($mode -eq 'test') ($suite -eq 'process_mock')
        }
    }
    [IO.Directory]::Delete($work)
    'A21 process and environment C tests passed in both modes.'
} finally {
    Pop-Location
}
