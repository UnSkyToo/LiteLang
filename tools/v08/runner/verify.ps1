# Independent observer. Run on a local disposable copy of the public fixture.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Kit,
    [string]$Toolchain,
    [switch]$Compiler,
    [switch]$Coverage
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path "$PSScriptRoot/../../..").Path
$bin = (Resolve-Path -LiteralPath $Kit).Path
$lite = Join-Path $bin 'lite.exe'
$run = Join-Path $repo ("target/v08/TR/verify/" + [guid]::NewGuid().ToString('N').Substring(0,8))
[void](New-Item -ItemType Directory $run)
Write-Host $run
$oldToolchain = $env:LITE_TOOLCHAIN
$oldSentinel = $env:TR_PRIVATE_SENTINEL
$previous = (Get-Location).Path

function Assert-RunnerProbe([bool]$Ok, [string]$Reason) {
    if (!$Ok) { throw $Reason }
}

function Invoke-RunnerCase([string]$Label, [int]$ExpectedExit, [string[]]$Cli) {
    $line = @('test','--json') + $Cli
    ConvertTo-Json -InputObject $line -Compress > "$Label.args"
    & $lite @line > "$Label.json" 2> "$Label.err"
    $code = $LASTEXITCODE
    Set-Content "$Label.exit" $code
    Assert-RunnerProbe ($code -eq $ExpectedExit) "$Label exit $code expected $ExpectedExit"
    $bytes = [IO.File]::ReadAllBytes("$run/$Label.json")
    Assert-RunnerProbe ($bytes.Length -gt 0 -and $bytes[-1] -eq 10) "$Label missing LF"
    $record = Get-Content "$Label.json" -Raw | ConvertFrom-Json
    if ($record.schema -eq "lite.test-run/1") {
        Assert-RunnerProbe ($record.complete -and $record.attempts.Count -eq $record.attemptCount) "$Label incomplete report"
        foreach ($attempt in $record.attempts) {
            $result = $attempt.result
            Assert-RunnerProbe ($attempt.clean -and $attempt.reaped -and $result.reclaimed) "$Label cleanup"
            Assert-RunnerProbe ($result.runId -ceq $record.runId -and $result.schema -eq 'lite.test-result/1') "$Label mixed records"
            foreach ($stream in 'stdout','stderr') {
                $file = ".lite/test-runs/$($record.runId)/$($result.$stream)"
                $field = $stream + 'Hash'
                Assert-RunnerProbe ((Get-FileHash -LiteralPath $file).Hash -eq $attempt.$field) "$Label $stream digest"
            }
        }
    }
    return $record
}

function Assert-RunnerIntervals($Record, [bool]$Parallel) {
    $root = ".lite/test-runs/$($Record.runId)"
    $a = (Get-Content "$root/1.stdout" -Raw).TrimEnd() -split ' ',3
    $b = (Get-Content "$root/2.stdout" -Raw).TrimEnd() -split ' ',3
    Assert-RunnerProbe ($a.Length -eq 3 -and $b.Length -eq 3 -and $a[2] -ne $b[2]) 'missing interval or reused cwd'
    Assert-RunnerProbe (!(Test-Path -LiteralPath $a[2]) -and !(Test-Path -LiteralPath $b[2])) 'leaked cwd'
    $overlap = [long]$a[0] -lt [long]$b[1] -and [long]$b[0] -lt [long]$a[1]
    Assert-RunnerProbe ($overlap -eq $Parallel) "overlap expected $Parallel"
    Assert-RunnerProbe ($Record.attemptCount -eq 2 -and !$Record.projectScope) 'selection or duplicate execution'
    Assert-RunnerProbe (($Record.attempts.completion | Sort-Object) -join ',' -eq '1,2') 'completion order'
}

try {
    . "$repo/tools/toolchain/common.ps1"
    [void](Enter-LiteMsvc)
    if (!$Toolchain) { $Toolchain = "$bin/toolchain" }
    $env:LITE_TOOLCHAIN = (Resolve-Path -LiteralPath $Toolchain).Path
    $env:TR_PRIVATE_SENTINEL = 'must not reach children'
    Copy-Item -LiteralPath "$repo/tests/v08/runner" -Destination "$run/project" -Recurse
    Set-Location $run
    Get-FileHash $lite,"$bin/runner.exe","$bin/runner.txt",$PSCommandPath |
        ConvertTo-Json > inputs.json
    $project = @('--project','project/lite.toml')
    $all = Invoke-RunnerCase list 0 ($project + '--list')
    Assert-RunnerProbe ($all.schema -eq 'lite.test-plan/1' -and $all.cases.Count -eq 15 -and !$all.output) 'static registration'
    $bad = Invoke-RunnerCase jobs 2 @('--jobs','3')
    Assert-RunnerProbe ($bad.message -match 'invalid number') 'jobs validation'
    $badHistory = Invoke-RunnerCase invalidId 2 @('--report','../r-0123456789abcdef0123456789abcdef')
    Assert-RunnerProbe ($badHistory.message -eq 'invalid run ID') 'path accepted in place of a run ID'
    Set-Content stop-before 'cancel'
    $early = Invoke-RunnerCase stopped 2 ($project + @('--cancel-file','stop-before'))
    Assert-RunnerProbe ($early.message -eq 'test-plan cancelled' -and
        !(Test-Path ".lite/test-runs/$($early.runId)/build")) 'pre-cancel started work'
    $miss = Invoke-RunnerCase empty 2 ($project + @('--list','--filter','NotRegistered'))
    Assert-RunnerProbe ($miss.message -eq 'no matching tests') 'empty filter'
    $ordered = $project + @('--list','--shuffle','--order-seed','42')
    $a = Invoke-RunnerCase order1 0 ($ordered + @('--jobs','1'))
    $b = Invoke-RunnerCase order2 0 ($ordered + @('--jobs','2','--input-seed','70302'))
    Assert-RunnerProbe (($a.cases.id -join ',') -ceq ($b.cases.id -join ',')) 'order depends on input seed or jobs'
    $single = Invoke-RunnerCase single 0 ($project + @('--filter','Parallel','--jobs','1'))
    Assert-RunnerIntervals $single $false
    $pair = Invoke-RunnerCase pair 0 ($project + @('--filter','Parallel','--jobs','2'))
    Assert-RunnerIntervals $pair $true
    $serial = Invoke-RunnerCase serial 0 ($project + @('--filter','Serial','--jobs','2'))
    Assert-RunnerIntervals $serial $false
    $unsafe = Invoke-RunnerCase unsafe 2 ($project + @('--list','--filter','Assertion','--retry','1'))
    Assert-RunnerProbe ($unsafe.message -match 'unsafe retry') 'unsafe retry accepted'
    $retry = Invoke-RunnerCase retry 1 ($project + @('--filter','FailOnce','--retry','2'))
    Assert-RunnerProbe ($retry.unstable -and ($retry.attempts.result.status -join ',') -eq 'failed,passed') 'retry erased failure'
    $repeat = Invoke-RunnerCase repeat 1 ($project + @('--filter','FailOnce','--repeat','3'))
    Assert-RunnerProbe ($repeat.unstable -and ($repeat.attempts.result.status -join ',') -eq 'failed,passed,passed') 'repeat count or failure erased'
    $overflow = Invoke-RunnerCase stream 1 ($project + @('--filter','OverflowOutput'))
    Assert-RunnerProbe ($overflow.attempts[0].result.truncated -and $overflow.attempts[0].stdoutBytes -eq 1114112 -and
        (Get-Item ".lite/test-runs/$($overflow.runId)/1.stdout").Length -eq 1048576) 'stream bound'
    $throws = Invoke-RunnerCase throws 1 ($project + @('--filter','Throws'))
    Assert-RunnerProbe ($throws.attempts[0].result.stage -eq 'throws' -and $throws.attempts[0].result.exitCode -eq 2) 'unhandled throws'
    $timeout = Invoke-RunnerCase tree 1 ($project + @('--filter','Descendant','--timeout-ms','750'))
    Assert-RunnerProbe ($timeout.attempts[0].result.status -eq 'timeout') 'nested timeout'
    $procArgs = @('test','--json') + $project + @('--filter','Cancel','--jobs','2','--cancel-file','stop')
    $procArgs | ConvertTo-Json > cancel.args
    $proc = Start-Process -FilePath $lite -WorkingDirectory $run -ArgumentList $procArgs -WindowStyle Hidden -PassThru -RedirectStandardOutput "$run/cancel.json" -RedirectStandardError "$run/cancel.err"
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (!$proc.HasExited -and $clock.Elapsed.TotalSeconds -lt 120) {
        if (@(Get-ChildItem '.lite/test-runs/r-*/w-*' -Directory).Count -ge 2) { break }
        Start-Sleep -Milliseconds 25
    }
    Start-Sleep -Milliseconds 350
    Set-Content stop 'cancel'
    Assert-RunnerProbe ($proc.WaitForExit(12000) -and $proc.ExitCode -eq 1) 'cancellation did not finish'
    $cancel = Get-Content cancel.json -Raw | ConvertFrom-Json
    Assert-RunnerProbe (($cancel.attempts.result.status -join ',') -eq 'failed,cancelled' -and $cancel.stop -eq 'cancelled') 'cancellation masked primary failure'
    Assert-RunnerProbe (@(Get-Process -Name program -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$run\*" }).Count -eq 0) 'surviving child'
    $reject = Invoke-RunnerCase reject 1 ($project + @('--property','RejectAll','--cases','3'))
    Assert-RunnerProbe ($reject.status -eq 'blocked' -and $reject.properties[0].rejected -eq 3) 'all rejected passed'
    $sample = Invoke-RunnerCase sample 0 ($project + @('--property','Small','--sample','5','--cases','8'))
    Assert-RunnerProbe ($sample.attemptCount -eq 1 -and $sample.attempts[0].sample -eq 5) 'sample selection'
    $bug = Invoke-RunnerCase bug 1 ($project + @('--property','Counterexample','--cases','3','--sample','1','--input-seed','70302'))
    Assert-RunnerProbe ($bug.properties[0].minimum -gt 1 -and $bug.attempts[1].role -eq 'confirm') 'no independent reproduction'
    $id = $bug.runId
    $dir = ".lite/test-runs/$id"
    $minimum = $bug.properties[0].minimum
    $first = (Get-Content "$dir/1.property" -Raw) -split '\|'
    $last = (Get-Content "$dir/$minimum.property" -Raw) -split '\|'
    Assert-RunnerProbe ($first[4] -ceq 'G1.i,20' -and $last[4] -ceq 'G1.i,1' -and
        $first[3] -and $first[3] -ceq $last[3]) 'shrink did not preserve failure or respect lower bound'
    $failure = "$id.1"
    $history = Invoke-RunnerCase report 1 @('--report',$id)
    Assert-RunnerProbe ((Get-FileHash bug.json).Hash -eq (Get-FileHash report.json).Hash) 'history changed'
    $replay = Invoke-RunnerCase replay 1 @('--replay',$failure)
    Assert-RunnerProbe (!$replay.unstable -and $replay.attemptCount -eq 1 -and
        (Get-FileHash "$dir/1.property").Hash -eq (Get-FileHash ".lite/test-runs/$($replay.runId)/1.property").Hash) 'sample replay differs'
    $before = [IO.File]::ReadAllBytes("$run/project/src/app/main.lite")
    Add-Content project/src/app/main.lite '// changed input'
    $changed = Invoke-RunnerCase stale 2 @('--replay',$failure)
    Assert-RunnerProbe ($changed.message -match 'identity mismatch') 'new input authorized'
    $current = Invoke-RunnerCase rerun 1 @('--rerun',$id)
    Assert-RunnerProbe ($current.plan.snapshot -ne $bug.plan.snapshot -and $current.runId -ne $id) 'rerun used stale source'
    [IO.File]::WriteAllBytes("$run/project/src/app/main.lite",$before)
    # Mutate only disposable copies of evidence. Restore bytes immediately.
    $archive = (Get-Content "$dir/plan.json" -Raw | ConvertFrom-Json).output
    $root = (Resolve-Path -LiteralPath $dir).Path
    Assert-RunnerProbe ([IO.Path]::GetFullPath($archive).StartsWith("$root\build\generated\")) 'unexpected program location'
    foreach ($item in @(@('program',$archive,'compiler evidence'),@('plan',"$dir/plan.json",'changed historical'),
        @('input',"$dir/build/inputs/lite.toml",'identity mismatch'),@('tape',"$dir/1.property",'changed historical'),
        @('dispatch',"$dir/build/generated/src/utentry/main.lite",'generated input mismatch'),
        @('manifest',"$dir/1.replay.json",'changed historical'),@('summary',"$dir/report.json",'digest mismatch'))) {
        $file = (Resolve-Path -LiteralPath $item[1]).Path
        $original = [IO.File]::ReadAllBytes($file)
        try {
            [IO.File]::AppendAllText($file, " ")
            $refused = Invoke-RunnerCase ("tamper-" + $item[0]) 2 @('--replay',$failure)
            Assert-RunnerProbe ($refused.message -match $item[2]) "changed $($item[0]) accepted or wrong reason"
        } finally { [IO.File]::WriteAllBytes($file,$original) }
    }
    if ($Coverage) {
        $covered = Invoke-RunnerCase coverage 0 ($project + @('--coverage','--filter','Exclusive'))
        Assert-RunnerProbe ($covered.attempts[0].covered -and (Test-Path ".lite/test-runs/$($covered.runId)/1.coverage")) 'missing coverage'
    }
    if ($Compiler) {
        [void](New-Item -ItemType Directory "$run/compiler")
        foreach ($part in 'src','tests','lite.toml','lite.test.toml') {
            Copy-Item -LiteralPath "$repo/selfhost/$part" -Destination "$run/compiler" -Recurse
        }
        $full = & "$repo/tools/v08/develop.ps1" -Task {
            Invoke-RunnerCase compiler 0 @('--project','compiler/lite.toml','--jobs','2')
        }
        Assert-RunnerProbe ($full.projectScope -and $full.attemptCount -ge 14) 'incomplete compiler suite'
    }
    "verified $run"
} catch {
    $_ | Out-String | Set-Content "$run/first_difference.txt"
    throw
} finally {
    Set-Location $previous
    $env:LITE_TOOLCHAIN = $oldToolchain
    $env:TR_PRIVATE_SENTINEL = $oldSentinel
}
