#requires -Version 7.0
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Native,
      [Parameter(Mandatory)][string]$Source)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$compiler = (Resolve-Path -LiteralPath $Native).Path
$kit = Split-Path $compiler
$sourceRoot = (Resolve-Path -LiteralPath $Source).Path
. "$root/tools/toolchain/common.ps1"
[void](Enter-LiteMsvc)
$run = Join-Path $root ('target/v08/IO/verify/' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $run | Out-Null
Write-Output $run
$previous = $env:LITE_TOOLCHAIN
$env:LITE_TOOLCHAIN = (Resolve-Path "$kit/toolchain").Path
try {
    $fixtures = 'fields','stream','child','snapshot'
    $inputs = @($compiler, $PSCommandPath, "$kit/toolchain/lib/runtime.txt", "$root/tests/v08/io/consumed.lite")
    foreach ($module in 'io','fs','binary','process') { $inputs += "$sourceRoot/std/$module.lite" }
    $inputs += "$sourceRoot/selfhost/src/semantics/check/platform.lite"
    foreach ($name in $fixtures) { $inputs += "$root/tests/v08/io/$name.lite" }
    Get-FileHash -LiteralPath $inputs | Select-Object Path,Hash | ConvertTo-Json | Set-Content "$run/inputs.json"
    $record = [byte[]](76,73,84,49,1,2,3,4,5,6,7,8,7,0,0,0,228,184,173,240,159,152,128)
    $expected = [byte[]]($record * 4096)
    [IO.File]::WriteAllBytes("$run/records.expected", $expected)
    $negative = New-Item -ItemType Directory "$run/consumed"
    Copy-Item "$root/tests/v08/io/consumed.lite" "$negative/main.lite"
    Push-Location $negative
    try {
        $source = [IO.File]::ReadAllText("$negative/main.lite")
        $locations = foreach ($word in 'writer','child') {
            $positions = [regex]::Matches($source, "move $word")
            if ($positions.Count -ne 2) { throw "Expected two transfers of $word" }
            $ranges = foreach ($position in $positions) {
                $start = [Text.Encoding]::UTF8.GetByteCount($source.Substring(0,$position.Index + 5))
                "$start..$($start + $word.Length)"
            }
            "E0205 use_after_move $($ranges[1]) related $($ranges[0])"
        }
        $locations | Set-Content expected.txt
        $flags = 'build','main.lite','--no-cache','--no-gc','--jobs','1','--linker','lld','--json'
        $flags -join ' ' | Set-Content command.txt
        & $compiler @flags 1> build.json 2> build.stderr
        if ($LASTEXITCODE -ne 1) { throw 'Expected rejected input' }
        $report = Get-Content -Raw build.json | ConvertFrom-Json
        $observed = foreach ($d in $report.diagnostics) {
            "$($d.code) $($d.message) $($d.primary.start)..$($d.primary.end) related $($d.related[0].start)..$($d.related[0].end)"
        }
        $observed | Set-Content observed.txt
        if ($report.status -cne 'source_error' -or $report.publication -cne 'not_published' -or
            ($locations -join '|') -cne ($observed -join '|')) { throw "Unexpected diagnostics in $negative" }
        'Both duplicate transfers rejected'
    } finally { Pop-Location }
    foreach ($mode in 'dev','release') {
        foreach ($name in $fixtures) {
            $work = (New-Item -ItemType Directory "$run/$mode-$name").FullName
            Copy-Item "$root/tests/v08/io/$name.lite" "$work/main.lite"
            Push-Location $work
            try {
                $flags = 'build','main.lite','--profile',$mode,'--no-cache','--no-gc','--jobs','1','--linker','lld','--json'
                if ($mode -eq 'dev') { $flags += '--test-runtime' }
                $flags -join ' ' | Set-Content command.txt
                'exit 0, no stderr except dev live=0, stdout empty except snapshot' | Set-Content expected.txt
                & $compiler @flags 1> build.json 2> build.stderr
                if ($LASTEXITCODE) { throw "Build failed in $work" }
                $report = Get-Content -Raw build.json | ConvertFrom-Json
                if (!$report.ok -or !$report.config.no_gc -or $report.cache -cne 'disabled' -or
                    $report.config.test_runtime -ne ($mode -eq 'dev')) { throw "Wrong configuration $work" }
                $start = [Diagnostics.ProcessStartInfo]::new($report.artifacts.exe)
                $start.WorkingDirectory = $work
                $start.UseShellExecute = $false
                $start.CreateNoWindow = $true
                $start.RedirectStandardOutput = $true
                $start.RedirectStandardError = $true
                $start.Environment.Remove('LITE_TEST_COPIES') | Out-Null
                $start.Environment.Remove('LITE_TEST_LIST') | Out-Null
                $copies = $mode -eq 'dev' -and $name -eq 'snapshot'
                if ($copies) {
                    $start.Environment['LITE_TEST_LIST'] = '1'
                    $start.Environment['LITE_TEST_COPIES'] = '1'
                }
                $child = [Diagnostics.Process]::Start($start)
                try {
                    $stdout = $child.StandardOutput.ReadToEndAsync()
                    $stderr = $child.StandardError.ReadToEndAsync()
                    if (!$child.WaitForExit(20000)) {
                        $child.Kill($true)
                        throw "External timeout $work"
                    }
                    [IO.File]::WriteAllText("$work/stdout", $stdout.Result)
                    [IO.File]::WriteAllText("$work/stderr", $stderr.Result)
                    $child.ExitCode | Set-Content exit.txt
                    $out = if ($name -eq 'snapshot') { '\Arecords=4096 capacity=\d+ copied=94208\r?\n\z' } else { '\A\z' }
                    $err = if ($mode -eq 'dev') { '\Alite:alloc calls=\d+ live=0\r?\n\z' } else { '\A\z' }
                    if ($copies) {
                        $err = '\Alite:copy bytes=\d+\r?\nlite:list copies=188416 retains=\d+ releases=\d+\r?\nlite:alloc calls=\d+ live=0\r?\n\z'
                    }
                    if ($child.ExitCode -or $stdout.Result -cnotmatch $out -or $stderr.Result -cnotmatch $err) {
                        throw "Run failed in $work"
                    }
                    if ($name -eq 'stream' -and [Convert]::ToHexString([IO.File]::ReadAllBytes("$work/stream.bin")) -cne '41424344') {
                        throw "Stream byte mismatch $work"
                    }
                    if ($name -eq 'snapshot') {
                        $actual = [IO.File]::ReadAllBytes("$work/records.bin")
                        if ($actual.Length -ne $expected.Length) { throw "Snapshot length mismatch $work" }
                        for ($i = 0; $i -lt $expected.Length; $i++) {
                            if ($actual[$i] -ne $expected[$i]) { throw "First snapshot difference at byte $i in $work" }
                        }
                    }
                    "$mode $name passed $($stdout.Result.Trim()) $($stderr.Result.Trim())"
                } finally { $child.Dispose() }
            } finally { Pop-Location }
        }
    }
} finally { $env:LITE_TOOLCHAIN = $previous }
