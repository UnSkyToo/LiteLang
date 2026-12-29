# PowerShell 7, x64 MSVC developer shell, local NTFS volume.
param([string]$OutDir = (Join-Path $PSScriptRoot '..\..\target\v06\fs'))
$ErrorActionPreference = 'Stop'
$runtime = Split-Path -Parent $PSScriptRoot
$run = Join-Path $OutDir ("write-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $run | Out-Null
$run = (Resolve-Path -LiteralPath $run).Path
Write-Output "Write runtime evidence $run"

function Invoke-WriteProbe($Name, $Sources, $Mode, $Expected) {
    $flags = '/nologo', '/std:c11', '/utf-8', '/O2', '/MT', '/W4', '/WX'
    $report = ''
    if ($Mode -eq 'test') {
        $flags += '/DLITE_TEST'
        $report = 'lite:alloc calls=\d+ live=0\n'
    }
    $label = "$Name-$Mode"
    $exe = Join-Path $run "$label.exe"
    $argsList = $flags + $Sources + "/Fe:$exe"
    $argsList | Set-Content -LiteralPath "$label.args"
    cl.exe @argsList | Tee-Object -FilePath "$label.build"
    if ($LASTEXITCODE) { throw "Failed to build $label" }

    $start = [System.Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $exe
    $start.WorkingDirectory = $fixture
    $start.UseShellExecute = $false
    $start.RedirectStandardError = $true
    $start.RedirectStandardOutput = $true
    $start.EnvironmentVariables.Remove('LITE_TEST_LIST')
    $start.EnvironmentVariables.Remove('LITE_TEST_COPIES')
    $p = [System.Diagnostics.Process]::Start($start)
    try {
        $stdout = $p.StandardOutput.ReadToEndAsync()
        $stderr = $p.StandardError.ReadToEndAsync()
        if (!$p.WaitForExit(60000)) {
            $p.Kill($true)
            throw "$label timed out"
        }
        $out = $stdout.Result
        $err = $stderr.Result
        [IO.File]::WriteAllText("$run\$label.stdout", $out)
        [IO.File]::WriteAllText("$run\$label.stderr", $err)
        $p.ExitCode | Set-Content -LiteralPath "$label.exit"
        if ($p.ExitCode -or $out.Replace([string][char]13, '') -cnotmatch "\A$Expected\n\z" -or
                $err.Replace([string][char]13, '') -cnotmatch "\A$report\z") {
            throw "$label exited $($p.ExitCode), stdout [$out], stderr [$err]"
        }
        Write-Output "$label $($out.Trim()) $($err.Trim())"
    } finally {
        $p.Dispose()
    }
}

Push-Location $run
try {
    $base = "$runtime\core.c", "$runtime\list.c"
    $real = $base + @("$runtime\fs.c", "$runtime\write.c", "$PSScriptRoot\write_test.c")
    $mock = $base + @("$PSScriptRoot\write_mock_test.c")
    $all = $real + @($mock[-1], "$runtime\write.h", "$runtime\platform.h", "$runtime\lite.h", $PSCommandPath)
    Get-FileHash -Algorithm SHA256 -LiteralPath $all | Select-Object Path,Hash |
        ConvertTo-Json | Set-Content -LiteralPath 'inputs.json'

    $fixture = Join-Path $run '目录 😀'
    $outside = Join-Path $fixture 'external'
    $junction = Join-Path $fixture 'junction'
    $sentinel = Join-Path $outside 'sentinel'
    New-Item -ItemType Directory -Path $outside -Force | Out-Null
    [IO.File]::WriteAllText($sentinel, 'external')
    New-Item -ItemType Junction -Path $junction -Target $outside | Out-Null
    foreach ($mode in 'normal', 'test') {
        Invoke-WriteProbe write $real $mode 'bytes hashes generation race locks temp replacement busy hardlink junction handles=(\d+)/\1'
        Invoke-WriteProbe fault $mock $mode 'short zero partial flush cleanup close published uncertain prefix read digest'
        if ([IO.File]::ReadAllText($sentinel) -cne 'external' -or
            (Get-Item -LiteralPath $junction).LinkType -ne 'Junction') {
            throw "Changed external file or junction ($mode)"
        }
    }
    # Only the known fixture may remain. Never recursively clean a failed run.
    [IO.Directory]::Delete($junction)
    [IO.File]::Delete($sentinel)
    [IO.Directory]::Delete($outside)
    [IO.Directory]::Delete($fixture)
    Write-Output 'Write runtime and fault injection passed in both modes.'
} finally {
    Pop-Location
}
