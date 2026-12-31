# Full A29 integration probe. Run only against a paired v0.8 SDK.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $SDK,
    [string] $Toolchain = "$SDK/toolchain",
    [string] $Run = [Guid]::NewGuid().ToString('N')
)
$ErrorActionPreference = 'Stop'
if ($Run -cnotmatch '^[A-Za-z0-9_-]+$') { throw 'Invalid run name' }
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$lite = (Resolve-Path "$SDK/lite.exe").Path
$runner = (Resolve-Path "$SDK/runner.exe").Path
$kit = (Resolve-Path -LiteralPath $Toolchain).Path
$dir = New-Item -ItemType Directory -Path "$root/target/v08/PV/runner/$Run"
$dir.FullName
Get-FileHash $lite,$runner,$PSCommandPath,"$SDK/runner.txt" | ConvertTo-Json > "$dir/inputs.json"
Copy-Item -LiteralPath "$root/tests/v08/property/project" -Destination "$dir/project" -Recurse

function Invoke-PropertyCheck([string] $Label, [string] $Status, [int] $Exit, [string[]] $Options) {
    "$Label exit=$Exit status=$Status $lite test $Options --json" | Add-Content "$dir/commands.log"
    & $lite test @Options --json > "$dir/$Label.json" 2> "$dir/$Label.err"
    $code = $LASTEXITCODE
    $text = Get-Content -Raw -Encoding UTF8 "$dir/$Label.json"
    "$Label exit=$code" | Add-Content "$dir/results.log"
    $result = $text | ConvertFrom-Json
    if ($code -ne $Exit -or !$text.EndsWith("`n") -or $result.status -cne $Status -or
        $result.schema -cne 'lite.test-run/1' -or $result.complete -ne $true -or
        $result.attemptCount -ne $result.attempts.Count -or $result.projectScope -ne $false) {
        throw "Unexpected $Label result. See $dir/$Label.json"
    }
    foreach ($row in $result.attempts) {
        if (!$row.reaped -or !$row.clean -or $row.result.truncated) { throw "Incomplete attempt at $Label" }
    }
    return $result
}

function Test-PropertyTape($Report, [int] $Number, [string] $Expected) {
    $base = ".lite/test-runs/$($Report.runId)/$Number"
    $manifest = Get-Content -Raw "$base.replay.json" | ConvertFrom-Json
    $line = (Get-Content -Raw "$base.property").TrimEnd("`n").Split('|')
    if ($manifest.generator -cne 'lite.generator/1' -or $manifest.sample -ne 1 -or
        $manifest.id -cne 'pv/checks/Fault' -or $line.Count -ne 5 -or $line[0] -cne 'PV1' -or
        !$line[3] -or $line[4] -cne $Expected -or
        [Text.Encoding]::UTF8.GetString([Convert]::FromHexString($manifest.inputHex)) -cne $Expected) {
        throw "Missing original values at $base"
    }
    return $line[3]
}

. "$root/tools/toolchain/common.ps1"
$oldKit = $env:LITE_TOOLCHAIN
Push-Location $dir
try {
    Enter-LiteMsvc | Out-Null
    $env:LITE_TOOLCHAIN = $kit
    "LITE_TOOLCHAIN=$kit" > commands.log
    $project = "$dir/project/lite.toml"
    $pass = Invoke-PropertyCheck 'positive' 'passed' 0 @('--project',$project,'--property','Contains','--cases','36','--input-seed','42')
    if ($pass.properties[0].checked -ne 36 -or !$pass.properties[0].enough) { throw 'Missing checks' }
    $skip = Invoke-PropertyCheck 'reject' 'blocked' 1 @('--project',$project,'--property','Rejected','--cases','3')
    if ($skip.properties[0].rejected -ne 3 -or $skip.properties[0].enough) { throw 'All rejected' }
    $fail = Invoke-PropertyCheck 'failure' 'failed' 1 @('--project',$project,'--property','Fault','--sample','1','--retry','1')
    $first = 'G1.i,19.n,9,9,9,9,9,9'
    $best = 'G1.i,5.n,3'
    $signature = Test-PropertyTape $fail 1 $first
    $minimum = $fail.properties[0].minimum
    if ($fail.attempts[0].role -cne 'sample' -or $fail.attempts[0].result.stage -cne 'assertion' -or
        $fail.attempts[1].role -cne 'confirm' -or $fail.attempts[-1].role -cne 'retry' -or
        $fail.attempts[$minimum-1].role -cne 'minimum' -or $fail.unstable -or
        (Test-PropertyTape $fail $minimum $best) -cne $signature) { throw 'Wrong shrink or retry history' }
    $id = $fail.runId
    $history = Invoke-PropertyCheck 'history' 'failed' 1 @('--report',$id)
    if ($history.runId -cne $id -or (Get-Content -Raw history.json) -cne (Get-Content -Raw failure.json)) { throw 'History changed' }
    $replay = Invoke-PropertyCheck 'replay' 'failed' 1 @('--replay',"$id.1")
    if ($replay.unstable -or $replay.attemptCount -ne 1 -or
        (Test-PropertyTape $replay 1 $first) -cne $signature) { throw 'Original not reproduced' }
    $again = Invoke-PropertyCheck 'current' 'failed' 1 @('--rerun',$id)
    if ($again.runId -ceq $id -or (Test-PropertyTape $again 1 $first) -cne $signature) { throw 'Rerun lost failure' }
    "A29 runner checks passed in $dir"
} finally {
    Pop-Location
    $env:LITE_TOOLCHAIN = $oldKit
}
