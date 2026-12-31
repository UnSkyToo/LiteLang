# Run from the repository root in PowerShell 7 with a C1 or later SDK.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Kit,
    [string[]]$Profiles = @('dev','release')
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path "$PSScriptRoot/../../..").Path
$kitPath = (Resolve-Path -LiteralPath $Kit).Path
$native = Join-Path $kitPath 'native.exe'
$run = Join-Path $repo ("target/v08/T/verify/" + [guid]::NewGuid().ToString('N'))
[void](New-Item -ItemType Directory -Path $run)
Write-Host $run
$oldToolchain = $env:LITE_TOOLCHAIN
$failed = [Collections.Generic.List[string]]::new()
function Get-TimeUnixNs {
    return ([DateTime]::UtcNow.Ticks - [DateTime]::UnixEpoch.Ticks) * 100L
}
function Write-TimeFailure([string]$reason) {
    if ($failed.Count -eq 0) { Set-Content "$run/first_difference.txt" $reason }
    $failed.Add($reason)
    Write-Host $reason
}
try {
    . "$repo/tools/toolchain/common.ps1"
    [void](Enter-LiteMsvc)
    $env:LITE_TOOLCHAIN = (Resolve-Path "$kitPath/toolchain").Path
    $version = & $native --version
    if ($LASTEXITCODE -or $version -notmatch '^native 0\.8\.0$') { throw "Expected native 0.8.0, got $version" }
    $version | Set-Content "$run/version.txt"
    $inputs = @($native, "$kitPath/toolchain/lib/runtime.txt", "$repo/std/time.lite",
        "$repo/std/statistics.lite", $PSCommandPath, "$PSScriptRoot/vectors.ps1")
    $table = "$kitPath/selfhost/src/semantics/builtin/sources.lite"
    if (Test-Path $table) {
        $inputs += $table
        $lines = Get-Content -Encoding utf8 $table
        foreach ($name in 'time','statistics') {
            $prefix = '    if (module == "std.' + $name + '") { return Some('
            $line = $lines | Where-Object { $_.StartsWith($prefix) }
            if (!$line) { throw "Missing embedded std.$name" }
            $embedded = ($line.Substring($prefix.Length) -replace '\); \}$','') | ConvertFrom-Json
            $actual = [IO.File]::ReadAllText("$repo/std/$name.lite")
            if ($embedded -cne $actual) { throw "Mismatch with embedded std.$name" }
        }
    }
    Get-FileHash $inputs | Select-Object Path,Hash | ConvertTo-Json | Set-Content "$run/inputs.json"
    # X07 host control only. Adjacent integers must not be fed through
    # binary64 arithmetic when computing the exact median.
    $a = 9007199254740992L
    $b = 9007199254740993L
    $midpoint = ([decimal]$a + [decimal]$b) / 2
    $rounded = ([double]$a + [double]$b) / 2
    "exact=$midpoint binary64=$($rounded.ToString('F1'))" | Set-Content "$run/x07-host.txt"
    if ($midpoint -ne 9007199254740992.5d -or $rounded -ne [double]$a) { throw 'Unexpected X07 control' }
    $vectors = @(& "$PSScriptRoot/vectors.ps1")
    if ($vectors.Count -ne 798) { throw 'Incomplete independent vectors' }
    foreach ($profile in $Profiles) {
        if ($profile -notin @('dev','release')) { throw "Unknown profile $profile" }
        $reject = @{ opaque = 'E0604'; mixed = 'E0104' }
        foreach ($case in @('numeric','clock','samples','vectors','opaque','mixed','x07','x09')) {
            $id = "$profile-$case"
            $dir = New-Item -ItemType Directory "$run/$id"
            Copy-Item "$repo/tests/v08/time/$case.lite" "$dir/main.lite"
            Push-Location $dir
            try {
                $options = @('build','main.lite','--profile',$profile,'--linker','lld',
                    '--jobs','1','--no-cache','--no-gc','--json')
                "$native $options" | Set-Content command.txt
                $negative = $reject.ContainsKey($case)
                if ($negative) { "source_error $($reject[$case])" | Set-Content expected.txt }
                elseif ($case -eq 'vectors') { $vectors | Set-Content expected.txt }
                elseif ($case -eq 'clock') { 'exit=0 QPC_Hz Unix_ns stderr=empty' | Set-Content expected.txt }
                else { 'exit=0 stdout=empty stderr=empty' | Set-Content expected.txt }
                & $native @options > build.json 2> build.err
                $status = $LASTEXITCODE
                $status | Set-Content build.exit
                if ($negative) {
                    $r = Get-Content -Raw build.json | ConvertFrom-Json
                    if ($status -ne 1 -or $r.ok -or $r.status -ne 'source_error' -or
                        $r.output -or $r.diagnostics.Count -ne 1 -or $r.diagnostics[0].code -ne $reject[$case]) {
                        Write-TimeFailure "$id expected $($reject[$case]), got $($r.diagnostics.code)"
                    } else { Write-Host "$id rejected as expected" }
                    continue
                }
                if ($status -ne 0) { Write-TimeFailure "$id build exit $status"; continue }
                $build = Get-Content -Raw build.json | ConvertFrom-Json
                if (!$build.ok -or !$build.output -or !$build.config.no_gc -or $build.config.gc -or
                    $build.config.profile -ne $profile -or $build.cache -ne 'disabled') {
                    Write-TimeFailure "$id build report invalid"
                    continue
                }
                $startNs = Get-TimeUnixNs
                & $build.output > stdout.txt 2> stderr.txt
                $status = $LASTEXITCODE
                $endNs = Get-TimeUnixNs
                $status | Set-Content run.exit
                if ($status -ne 0 -or (Get-Item stderr.txt).Length -or
                    ($case -notin @('vectors','clock') -and (Get-Item stdout.txt).Length)) {
                    Write-TimeFailure "$id execution exit $status"
                } elseif ($case -eq 'clock') {
                    $hz = [Diagnostics.Stopwatch]::Frequency
                    # The separate host UTC clock may have coarser resolution.
                    $low = $startNs - 20000000L
                    $high = $endNs + 20000000L
                    "$hz $low..$high" | Add-Content expected.txt
                    $reading = Get-Content -Raw stdout.txt
                    if ($reading -notmatch '\A([0-9]+) ([0-9]+)\r?\n\z' -or
                        [long]$Matches[1] -ne $hz -or [long]$Matches[2] -lt $low -or
                        [long]$Matches[2] -gt $high) {
                        Write-TimeFailure "$id host frequency or UTC range mismatch"
                    } else { Write-Host "$id passed" }
                } elseif ($case -eq 'vectors') {
                    $actual = @(Get-Content stdout.txt)
                    $i = 0
                    while ($i -lt $vectors.Count -and $i -lt $actual.Count -and
                        $vectors[$i] -ceq $actual[$i]) { $i++ }
                    if ($i -ne $vectors.Count -or $i -ne $actual.Count) {
                        Write-TimeFailure "$id row $($i+1) expected [$($vectors[$i])] got [$($actual[$i])]"
                    } else { Write-Host "$id $i rows passed" }
                } else { Write-Host "$id passed" }
            } finally { Pop-Location }
        }
    }
    if ($failed.Count) { throw "$($failed.Count) failures. See $run" }
} finally { $env:LITE_TOOLCHAIN = $oldToolchain }
