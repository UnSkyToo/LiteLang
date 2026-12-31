#requires -Version 7.4
# External judge only. All tested codecs and all subprocess launches in the
# demonstration are implemented in the target LiteLang executable.
param(
    [Parameter(Mandatory)][string]$Codec,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$exe = (Resolve-Path -LiteralPath $Codec).Path
$cases = (Resolve-Path "$PSScriptRoot/../../../tests/v08/codec").Path
$dir = (New-Item -ItemType Directory -Path $Destination).FullName
$utf8 = [Text.UTF8Encoding]::new($false,$true)
$script:count = 0
function Save-Text([string]$file,[string]$content) {
    [IO.File]::WriteAllText("$dir/$file",$content,$utf8)
}
function Assert-Case([bool]$condition,[string]$reason) {
    if (!$condition) {
        Save-Text 'first-difference.txt' $reason
        throw $reason
    }
}
function Invoke-Case([string]$name,[string[]]$arguments,[string]$reject='') {
    $script:count += 1
    Save-Text "$name.command.json" (ConvertTo-Json -InputObject (@($exe) + $arguments))
    & $exe @arguments 1> "$dir/$name.out" 2> "$dir/$name.err"
    $status = $LASTEXITCODE
    Save-Text "$name.exit" "$status"
    $out = [IO.File]::ReadAllText("$dir/$name.out",$utf8)
    $err = [IO.File]::ReadAllText("$dir/$name.err",$utf8)
    if ($reject) {
        Assert-Case ($status -eq 1 -and $out -ceq '' -and $err.StartsWith($reject,[StringComparison]::Ordinal)) "$name required $reject, got $status $out $err"
    } else {
        Assert-Case ($status -eq 0 -and $err -ceq '') "$name exit $status $err"
    }
    return $out
}

Copy-Item -LiteralPath $cases -Destination "$dir/vectors" -Recurse
$cases = "$dir/vectors"
$hash = (Get-FileHash -LiteralPath $exe).Hash.ToLowerInvariant()
Save-Text 'codec.sha256' $hash
Assert-Case ((Invoke-Case 'version' @('--version')) -ceq "codec 0.8.0`n") 'version probe'
foreach ($key in 'plan','result','replay','benchmark','quality','request','verify','response') {
    $file = "$cases/$key.json"
    $length = (Get-Item -LiteralPath $file).Length
    $null = Invoke-Case $key @('roundtrip',$file,$length)
    Assert-Case ((Get-FileHash $file).Hash -ceq (Get-FileHash "$dir/$key.out").Hash) "$key wire bytes"
    $null = Invoke-Case "short-$key" @('roundtrip',$file,($length-1)) 'bytes '
}
function Test-Changed([string]$name,[string]$key,[string]$from,[string]$to,[string]$code) {
    $source = [IO.File]::ReadAllText("$cases/$key.json")
    Assert-Case ($source.Contains($from)) "$name mutation missed"
    Save-Text "$name.json" ($source.Replace($from,$to))
    $null = Invoke-Case $name @('roundtrip',"$dir/$name.json") $code
}
Test-Changed version0 plan 'lite.test-plan/1' 'lite.test-plan/0' 'version /schema '
Test-Changed collision plan '"target":' '"\u0074arget":"x","target":' 'duplicate /target '
Test-Changed unknown plan '"cases":' '"auth":true,"cases":' 'unknown_field /auth '
Test-Changed null plan '"output":""' '"output":null' 'expected_string /output '
Test-Changed missing plan '"output":"",' '' 'missing /output '
Test-Changed broad request '"budget":' '"allowRun":true,"budget":' 'unknown_field /allowRun '
Test-Changed nested request '"allowPublicChange":' '"write":true,"allowPublicChange":' 'unknown_field /constraints/write '
Test-Changed profile verify 'standard' 'unsafe' 'profile /profile '
Test-Changed shape response '"page":{' '"page":null,"other":{' 'expected_object /page '
Test-Changed stale replay '18446744073709551615' '18446744073709551616' 'u64 /seed '
Test-Changed numeric replay '"18446744073709551615"' '18446744073709551615' 'expected_string /seed '
Test-Changed leading replay '18446744073709551615' '01' 'u64 /seed '
Test-Changed hex replay '00ff' '00Ff' 'hex /inputHex '
Test-Changed range benchmark '9223372036854775807' '9223372036854775808' 'i64 /samplesNs/2 '
Test-Changed memory benchmark '"peakBytes":null,' '' 'missing /peakBytes '
Test-Changed negative result '1798608379042104300' '-1' 'duration /durationNs '
Test-Changed reaping result '"reclaimed":true' '"reclaimed":false' 'cleanup /reclaimed '
Test-Changed status result 'passed' 'ok' 'status /status '
Test-Changed fake quality '"ok":false' '"ok":true' 'release '
$null = Invoke-Case 'obsolete' @('roundtrip',"$cases/negative/obsolete-quality.json") 'missing /command '
$plan = "$cases/plan.json"
$file = "$dir/events.jsonl"
Save-Text 'foreign.json' ([IO.File]::ReadAllText($plan).Replace('"output":""','"output":"foreign.exe"'))
$null = Invoke-Case 'permission' @('run',"$dir/foreign.json",42,$file) 'plan_permission'
Assert-Case (!(Test-Path $file)) 'foreign plan wrote report'
$summary = Invoke-Case 'run' @('run',$plan,42,$file)
$data = [IO.File]::ReadAllText($file,$utf8)
$lines = $data.Split("`n")
Assert-Case ($lines.Length -eq 6 -and $lines[5] -ceq '' -and $summary -ceq ($lines[4] + "`n")) 'summary and LF'
$tail = $summary | ConvertFrom-Json
$events = ($lines[0..3] -join "`n") + "`n"
Save-Text 'events-only.jsonl' $events
Assert-Case ($tail.schema -ceq 'lite.codec-summary/1' -and $tail.count -eq 2 -and $tail.clock -ceq 'QPC' -and [long]$tail.frequencyHz -gt 0 -and $tail.digest -ceq (Get-FileHash "$dir/events-only.jsonl").Hash.ToLowerInvariant()) 'summary fields'
$planHash = (Get-FileHash $plan).Hash.ToLowerInvariant()
# Independent PCG32 oracle using arbitrary precision, not the tested generator.
$reference = @(& "$PSScriptRoot/oracle.ps1")
Save-Text 'oracle.txt' ($reference -join "`n")
foreach ($i in 0,1) {
    $original = $lines[2*$i] | ConvertFrom-Json
    $result = $lines[2*$i+1] | ConvertFrom-Json
    $hex = @('3e','50')[$i]
    Assert-Case ($reference[$i].EndsWith(" $hex") -and $original.inputHex -ceq $hex -and $original.sample -eq $i -and $original.seed -ceq '42' -and $original.program -ceq $hash -and $original.plan -ceq $planHash) "manifest $i"
    Assert-Case ($result.status -ceq 'passed' -and $result.reclaimed -and !$result.truncated -and $result.exitCode -eq 0 -and $result.attemptId -eq ($i+1) -and $result.runId -ceq $tail.runId -and $result.stdout -ceq "回声[$hex]`n" -and $result.stderr -ceq '' -and $result.durationNs -cmatch '^(0|[1-9][0-9]*)$') "result $i"
}
Assert-Case ((Invoke-Case 'again' @('replay',$plan,42,$file)) -ceq $summary) 'replay summary'
$null = Invoke-Case 'wrong-seed' @('replay',$plan,43,$file) 'manifest 0'
$null = Invoke-Case 'no-summary' @('replay',$plan,42,"$dir/events-only.jsonl") 'missing_summary'
function Test-Broken([string]$name,[string]$content,[string]$code) {
    Save-Text "$name.jsonl" $content
    $null = Invoke-Case $name @('replay',$plan,42,"$dir/$name.jsonl") $code
}
Test-Broken 'partial' ($data.Substring(0,$data.Length-1)) 'missing_lf'
Test-Broken 'extra' ($data+$summary) 'after_summary'
Test-Broken 'wrong-program' ($data.Replace($hash,'deadbeef')) 'manifest 0'
Test-Broken 'changed-byte' ($data.Replace('回声[50]','回声[51]')) 'result 1'
Test-Broken 'budget' ((' '*4096)+$data) 'bytes '
Test-Broken 'repeat' ($data.Replace($lines[2],$lines[0])) 'manifest 1'
Test-Broken 'forged' ($data.Replace($tail.digest,'0')) 'summary'
$null = Invoke-Case 'existing' @('run',$plan,42,$file) 'commit '
Assert-Case ([IO.File]::ReadAllText($file,$utf8) -ceq $data) 'overwrote report'
Save-Text 'passed.txt' "$script:count checks"
Write-Output "$script:count checks"
