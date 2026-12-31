#requires -Version 7.0
# Independent Win32 fixtures. This script does not install the runtime.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Kit)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$lib = (Resolve-Path "$Kit/lib").Path
$run = Join-Path $root ("target/v08/IO/probes/" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $run | Out-Null
Write-Output $run
. "$root/tools/toolchain/common.ps1"
$bin = Enter-LiteMsvc
$flags = '/nologo', '/O2', '/MT', '/std:c11', '/utf-8', '/W4', '/WX'
$manifest = Get-Content "$lib/runtime.txt"
$files = Get-ChildItem -Path "$root/runtime/*" -File -Include '*.c','*.h'
foreach ($file in $files) {
    if ("sha256.$($file.Name)=$(Get-LiteDigest $file.FullName)" -notin $manifest) {
        throw "Archive source mismatch $file"
    }
}
function Invoke-ProbeCompile([string[]]$Options) {
    $Options -join ' ' | Add-Content -Path "$run/commands.txt"
    & "$bin/cl.exe" @Options | Tee-Object -FilePath "$run/build.log" -Append
    if ($LASTEXITCODE) { throw 'Compilation failed' }
}
Push-Location $run
try {
    git rev-parse HEAD | Set-Content base.txt
    Copy-Item "$lib/runtime.txt" .
    Get-FileHash -Path "$root/tests/v08/io/*","$root/tests/v06/process/worker.c",$PSCommandPath |
        Select-Object Path,Hash | ConvertTo-Json | Set-Content fixtures.json
    Invoke-ProbeCompile ($flags + "$root/tests/v06/process/worker.c" + '/Fe:worker.exe')
    foreach ($suffix in '', '_test') {
        $archive = "lite_rt$suffix.lib"
        if ("sha256.$archive=$(Get-LiteDigest "$lib/$archive")" -notin $manifest) {
            throw "Archive hash mismatch $archive"
        }
        $options = $flags
        if ($suffix) { $options += '/DLITE_TEST' }
        foreach ($name in 'async','measure') {
            $stem = "$name$suffix"
            $work = New-Item -ItemType Directory -Path "$run/$stem"
            Invoke-ProbeCompile ($options + "$root/tests/v08/io/$name.c" + "$lib/$archive" + "/Fe:$stem.exe")
            $start = [Diagnostics.ProcessStartInfo]::new("$run/$stem.exe")
            $start.WorkingDirectory = $work.FullName
            $start.UseShellExecute = $false
            $start.CreateNoWindow = $true
            $start.RedirectStandardError = $true
            $start.RedirectStandardOutput = $true
            $start.Environment.Remove('LITE_TEST_COPIES') | Out-Null
            $start.Environment.Remove('LITE_TEST_LIST') | Out-Null
            if ($name -eq 'async') {
                $start.ArgumentList.Add("$run/worker.exe")
                $start.ArgumentList.Add($work.FullName)
            }
            $child = [Diagnostics.Process]::Start($start)
            try {
                $output = $child.StandardOutput.ReadToEndAsync()
                $errors = $child.StandardError.ReadToEndAsync()
                if (!$child.WaitForExit(20000)) {
                    $child.Kill($true)
                    throw "External timeout $stem"
                }
                $output.Result | Tee-Object "$stem.stdout"
                $errors.Result | Tee-Object "$stem.stderr"
                $pattern = if ($suffix) { '\Alite:alloc calls=\d+ live=0\r?\n\z' } else { '\A\z' }
                if ($child.ExitCode -ne 0 -or $errors.Result -cnotmatch $pattern) {
                    throw "Probe $stem exit $($child.ExitCode)"
                }
            } finally { $child.Dispose() }
        }
    }
    & "$root/runtime/tests/write.ps1" -OutDir $run
    & "$root/runtime/tests/process.ps1" -OutDir "$run/process"
} finally { Pop-Location }
