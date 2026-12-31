#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Lite,
    [Parameter(Mandatory)][string]$Run,
    [switch]$Legacy,
    [switch]$Extended,
    [string]$Scanner,
    [switch]$Native
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$exe = (Get-Item -LiteralPath $Lite).FullName
$repo = (Resolve-Path "$PSScriptRoot/../../..").Path
if ($Run -notmatch '^[a-zA-Z0-9_-]+$') { throw 'Invalid run directory name' }
$work = (New-Item -ItemType Directory -Path "$repo/target/v08/AG/replay/$Run").FullName
$project = "$work/input"
Copy-Item -LiteralPath "$repo/tests/v08/agent" -Recurse -Destination $project
New-Item -ItemType Directory -Path "$project/examples" | Out-Null
foreach ($name in 'batch.lite','questions.json') {
    Copy-Item -LiteralPath "$repo/examples/$name" -Destination "$project/examples"
}
$utf = [Text.UTF8Encoding]::new($false,$true)
$history = [Collections.Generic.List[object]]::new()
function Require-Condition($Value,[string]$Message) {
    if (!$Value) { throw $Message }
}
function Save-Document([string]$Name,$Value) {
    [IO.File]::WriteAllText("$project/$Name",($Value | ConvertTo-Json -Depth 80 -Compress),$utf)
}
function Invoke-Recorded([string[]]$Argv,[int]$Code=0,[int]$Budget=0) {
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.WorkingDirectory = $project
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($arg in $Argv) { $start.ArgumentList.Add($arg) }
    $id = $history.Count
    $proc = [Diagnostics.Process]::Start($start)
    $out = [IO.MemoryStream]::new()
    $copy = $proc.StandardOutput.BaseStream.CopyToAsync($out)
    $err = $proc.StandardError.ReadToEndAsync()
    $proc.WaitForExit()
    $copy.GetAwaiter().GetResult() | Out-Null
    $bytes = $out.ToArray()
    [IO.File]::WriteAllBytes("$work/$id.stdout",$bytes)
    [IO.File]::WriteAllText("$work/$id.stderr",$err.Result)
    $history.Add(@{index=$id; args=$Argv; expected=$Code; exit=$proc.ExitCode; bytes=$bytes.Length; max=$Budget})
    Require-Condition ($proc.ExitCode -eq $Code) "step $id exit $($proc.ExitCode) expected $Code"
    Require-Condition (!$err.Result) "step $id unexpected stderr"
    Require-Condition ($bytes.Length -and $bytes[-1] -eq 10 -and ($Budget -eq 0 -or $bytes.Length -le $Budget)) "step $id LF or budget"
    $text = $utf.GetString($bytes)
    if ($Argv[0] -eq '--help' -or $Argv -contains '--jsonl') { return $text }
    Require-Condition ($text.IndexOf([char]10) -eq $text.Length-1) "step $id polluted stdout"
    return ($text | ConvertFrom-Json -AsHashtable -Depth 80)
}
function Assert-Sequence($Events) {
    if ($Events.Count -ne 3) { return $false }
    $names = 'start','verification','summary'
    for ($i=0; $i -lt 3; $i++) {
        $event = $Events[$i]
        if ($event.seq -ne $i+1 -or $event.kind -ne $names[$i] -or $event.schema -ne 'lite.agent.event/1' -or
            $event.runId -ne $Events[0].runId -or $event.requestId -ne $Events[0].requestId) { return $false }
    }
    return ($Events[-1].response.runId -eq $Events[0].runId)
}
function Assert-Batch($Answer) {
    $questions = $Answer.results
    Require-Condition ($questions.Count -eq 3 -and $questions[0].result.symbol.qualified -eq 'batch.Batch.ReportTo' -and
        $questions[0].result.symbol.definition.start -eq 219 -and $questions[0].result.symbol.definition.end -eq 227 -and
        $questions[1].result.actual.type -eq 'void' -and $questions[2].result.ownership.argument_mode -eq 'mut' -and
        $questions[2].result.ownership.mutable_binding) 'wrong answer to the three questions'
}
function Assert-Protocol($Response,$Operations) {
    $op = @($Operations | Where-Object { $_.id -eq $Response.operation })
    Require-Condition ($op.Count -eq 1) 'unregistered response'
    $schema = ConvertTo-Json -InputObject $op[0].outputSchema -Depth 80 -Compress
    $wire = ConvertTo-Json -InputObject $Response -Depth 80 -Compress
    Require-Condition (Test-Json -Json $wire -Schema $schema) "response schema $($Response.operation)"
}
$record = [ordered]@{executor=(Get-FileHash -LiteralPath $exe).Hash; history=$history; firstDifference=$null; status='incomplete'}
try {
    $common = @('rename','--project','lite.toml','--all-targets','--symbol','sample.Next','--to','Advance')
    $legacy1 = Invoke-Recorded ($common + '--json')
    $legacy2 = Invoke-Recorded ($common + @('--json-version','2'))
    Require-Condition ($legacy1.version -eq 1 -and $legacy2.version -eq 2 -and $legacy2.page.total -eq 3) 'legacy rename'
    $files = $legacy2.result.changeset.files
    Require-Condition ($files.Count -eq 3 -and ($files.edits.start -join ',') -eq '47,56,47' -and
        ($files.edits.end -join ',') -eq '51,60,51') 'UTF-8 positions'
    $questions = @('query','--batch','examples/questions.json')
    $v2 = Invoke-Recorded ($questions + @('--json-version','2'))
    Require-Condition ($v2.work.analyses -eq 1) 'repeated analysis'
    Assert-Batch $v2
    if (!$Legacy) {
        $help = Invoke-Recorded @('--help')
        $caps = Invoke-Recorded @('capabilities','--json')
        foreach ($op in $caps.operations) {
            Require-Condition ($help.Contains("lite $($op.usage)") -and $op.inputSchema.type -and $op.outputSchema.type) "registry $($op.id)"
            if ($op.inputSchema.type -eq 'object') {
                Require-Condition (Test-Json -Json ($op.example | ConvertTo-Json -Compress -Depth 80) -Schema ($op.inputSchema | ConvertTo-Json -Compress -Depth 80)) "invalid example $($op.id)"
            }
        }
        $unsupported = Invoke-Recorded @('capabilities','--operation','task.shell','--json')
        Require-Condition (!$unsupported.operations[0].supported) 'unsupported command advertised'
        $protocol = @('--protocol','agent/1')
        $preview = Invoke-Recorded ($common + $protocol)
        Assert-Protocol $preview $caps.operations
        Require-Condition ($preview.result.changeSetComplete -and !$preview.result.writeEligible -and
            $preview.result.externalCallers -eq 'unverified' -and $preview.result.blockedBy -contains 'public_confirmation_required' -and
            $preview.verification.behavior -eq 'not_run') 'public confirmation or write authority'
        $null = Invoke-Recorded ($common + $protocol + @('--apply','--plan-id',$preview.result.plan_id)) 2
        $single = Invoke-Recorded (@('rename','--project','lite.toml','--target','one','--symbol','sample.Next','--to','Advance') + $protocol)
        Require-Condition ($single.coverage.scope -eq 'target' -and $single.page.total -eq 2 -and
            $single.result.blockedBy -contains 'unselected_targets') 'single target scope'
        if ($Scanner) {
            $scan = @('rename','--project',(Resolve-Path $Scanner).Path,'--all-targets','--symbol','syntax.scanner.Next','--to','Advance') + $protocol
            $narrow = Invoke-Recorded ($scan + @('--max-bytes','4096')) 0 4096
            Require-Condition ($narrow.targets.Count -eq 6 -and !$narrow.result.changeSetComplete -and
                !$narrow.result.writeEligible -and !$narrow.result.Contains('plan_id') -and !$narrow.result.Contains('changeset')) 'scanner write protection'
            if ($Extended) {
                Require-Condition ($narrow.page.returned -eq $narrow.page.total -and !$narrow.page.truncated -and
                    $narrow.result.blockedBy -contains 'complete_plan_required') 'displayed edit list confused with plan'
                $first = Invoke-Recorded ($scan + @('--max-bytes','2048')) 0 2048
                Require-Condition ($first.page.truncated -and $first.page.returned -gt 0 -and
                    !$first.result.writeEligible -and !$first.result.Contains('plan_id')) 'partial preview authority'
            }
        }
        $plan = Invoke-Recorded @('agent','plan','--request','plan.json') 1 4096
        Assert-Protocol $plan $caps.operations
        Require-Condition ($plan.result.blockedBy -contains 'public_change_forbidden' -and
            $plan.usage.bytes -eq $history[-1].bytes -and $plan.result.references -eq 2) 'planning conflict'
        $request = Get-Content "$project/plan.json" -Raw | ConvertFrom-Json -AsHashtable
        $request.intent = 'implement'
        Save-Document 'ok.json' $request
        $accepted = Invoke-Recorded @('agent','plan','--request','ok.json') 0 4096
        $request.budget.maxResponseBytes = $accepted.usage.bytes - 1
        Save-Document 'short.json' $request
        $small = Invoke-Recorded @('agent','plan','--request','short.json') 2
        Assert-Protocol $small $caps.operations
        Require-Condition ($small.requiredBytes -eq $accepted.usage.bytes) 'off-by-one response limit'
        $request.allowWrite = $true
        Save-Document 'bad.json' $request
        $null = Invoke-Recorded @('agent','plan','--request','bad.json') 2
        $batch = $questions + $protocol
        $all = Invoke-Recorded $batch
        Assert-Protocol $all $caps.operations
        Assert-Batch $all.result
        $tiny = Invoke-Recorded ($batch + @('--max-bytes','8')) 2
        Require-Condition ($tiny.reason -eq 'budget_too_small') 'partial JSON returned'
        $firstCursor = ''
        foreach ($budget in 2048,4096) {
            $pager = $batch + @('--max-bytes',"$budget")
            $more = @()
            $next = 0
            $merged = @{}
            do {
                $page = Invoke-Recorded ($pager + $more) 0 $budget
                Require-Condition ($page.page.start -eq $next -and $page.page.returned -gt 0 -and $page.work.analyses -eq 1) 'page gap or duplicate'
                $next += $page.page.returned
                foreach ($reply in $page.result.results) {
                    if (!$merged.ContainsKey($reply.id)) { $merged[$reply.id] = @{} }
                    $fields = $merged[$reply.id]
                    foreach ($pair in $reply.result.GetEnumerator()) {
                        if ($pair.Value -is [array]) { $fields[$pair.Key] = @($fields[$pair.Key] ?? @()) + $pair.Value }
                        else { Require-Condition (!$fields.ContainsKey($pair.Key)) 'repeated scalar'; $fields[$pair.Key]=$pair.Value }
                    }
                }
                if ($page.page.truncated) {
                    $more = @('--cursor',$page.page.next_cursor)
                    if ($Extended) {
                        Require-Condition ($page.nextActions[0].arguments.batch -eq 'examples/questions.json' -and
                            $page.nextActions[0].arguments.cursor -eq $page.page.next_cursor) 'unusable continuation'
                    }
                    if (!$firstCursor) { $firstCursor = $page.page.next_cursor }
                }
            } while ($page.page.truncated)
            Require-Condition ($next -eq $all.page.total) 'missing rows'
            foreach ($answer in $all.result.results) {
                $fields = $merged[$answer.id]
                Require-Condition ($fields.Count -eq $answer.result.Count) 'missing fields'
                foreach ($pair in $answer.result.GetEnumerator()) {
                    $left = ConvertTo-Json -InputObject $pair.Value -Depth 80 -Compress
                    $right = ConvertTo-Json -InputObject $fields[$pair.Key] -Depth 80 -Compress
                    Require-Condition ($left -ceq $right) "reassembly $($pair.Key)"
                }
            }
        }
        $null = Invoke-Recorded ($batch + @('--max-bytes','4096','--cursor',$firstCursor)) 2
        [IO.File]::AppendAllText("$project/examples/batch.lite"," ")
        $stale = Invoke-Recorded ($batch + @('--max-bytes','2048','--cursor',$firstCursor)) 2
        Require-Condition ($stale.reason -eq 'invalid_cursor') 'stale cursor'
        Save-Document 'patch.json' $preview.result.changeset
        $verify = @{schema='lite.task/1';operation='task.verify';requestId='review';profile='quick';project='lite.toml';
                    targets='all';baseline=$preview.workspace.snapshot;patch='patch.json';expected='expected.json'}
        Save-Document 'verify.json' $verify
        $command = @('agent','verify','--request','verify.json')
        $quick = Invoke-Recorded $command
        Assert-Protocol $quick $caps.operations
        Require-Condition ($quick.verification.behavior -eq 'not_run' -and $quick.coverage.checks.Count -eq 2) 'quick scope'
        $report = @('agent','report',$quick.runId,'--json')
        $current = Invoke-Recorded $report
        Assert-Protocol $current $caps.operations
        Require-Condition ($current.result.current -and !$current.result.writeEligible) 'readback'
        if ($Extended) {
            $hello = Invoke-Recorded @('explain','E1905','--json')
            Require-Condition ($hello.result.reason -eq 'enum_name_payload') 'metadata explanation'
            $meta = "$repo/tests/v08/metadata/positive"
            $use = [IO.File]::ReadAllText("$meta/src/app/main.lite")
            $location = $utf.GetByteCount($use.Substring(0,$use.IndexOf('.EnumName(')+1))
            $generated = Invoke-Recorded @('definition','--project',"$meta/lite.toml",'--all-targets','--file','src/app/main.lite','--offset',"$location",'--json-version','2')
            Require-Condition ($generated.result.symbol.kind -eq 'builtin' -and $generated.result.generated_from.start -eq 29 -and
                $generated.result.generated_from.end -eq 46) 'wrong derive origin'
            $bridge = @{jsonrpc='2.0';id=7;method='tools/call';params=@{name='task.plan';arguments=(Get-Content -Raw "$project/ok.json"|ConvertFrom-Json -AsHashtable)}}
            Save-Document 'rpc.json' $bridge
            $rpc = Invoke-Recorded @('agent','mcp','--request','rpc.json')
            $remote = $rpc.result.content[0].text | ConvertFrom-Json -AsHashtable
            Require-Condition ($remote.workspace.snapshot -eq $accepted.workspace.snapshot -and !$remote.result.writeEligible) 'read-only comparison'
            $bridge.params.name = 'task.verify'
            Save-Document 'rpc-denied.json' $bridge
            $null = Invoke-Recorded @('agent','mcp','--request','rpc-denied.json') 2
            $step = [IO.File]::ReadAllText("$project/src/sample/step.lite")
            $at = $utf.GetByteCount($step.Substring(0,$step.IndexOf('value + 1')))
            $edit = @{start=$at;end=$at+9;replacement='1 + value';group='arithmetic'}
            $file = @{file='src/sample/step.lite';original_fingerprint=$files[1].original_fingerprint;edits=@($edit)}
            $variant = @{version=1;base_snapshot=$verify.baseline;files=@($file)}
            Save-Document 'alt.json' $variant
            $second = $verify.Clone()
            $second.patch = 'alt.json'
            Save-Document 'second.json' $second
            $other = @('agent','verify','--request','second.json')
            $nextRun = Invoke-Recorded $other
            $session = @{schema='lite.session/1';requestId='session';editorVersion='8';maxTotalBytes=1800;runs=@($quick.runId,$nextRun.runId)}
            Save-Document 'compare.json' $session
            $compare = Invoke-Recorded @('agent','compare','--request','compare.json','--editor-version','8')
            Require-Condition ($compare.candidates.Count -eq 2 -and $compare.candidates[0].candidate -ne $compare.candidates[1].candidate) 'merged candidate evidence'
            $resume = @('agent','resume',$compare.session,'--editor-version')
            $null = Invoke-Recorded ($resume + '9') 2
            $restored = Invoke-Recorded ($resume + '8')
            Require-Condition (!$restored.writeEligible -and $restored.usage.requests -eq 2 -and
                $restored.usage.bytes -eq $compare.usage.bytes + $history[-1].bytes) 'resume accounting'
            $limit = Invoke-Recorded ($resume + '8') 2
            Require-Condition ($limit.reason -eq 'task_budget_exhausted') 'session exceeded total budget'
            if ($Native) {
                $second.profile = 'standard'
                Save-Document 'second.json' $second
                $checked = Invoke-Recorded ($other + @('--allow-build','--allow-run'))
                Require-Condition ($checked.verification.behavior -eq 'passed' -and $checked.status -eq 'completed') 'standard verification'
                $second.profile = 'full'
                Save-Document 'second.json' $second
                $matrix = Invoke-Recorded ($other + @('--allow-build','--allow-run')) 1
                Require-Condition ($matrix.verification.firstDifference -eq 'benchmark_suite_missing' -and
                    $matrix.verification.evidence.stage -contains 'old_clients') 'missing performance evidence accepted'
                $second.profile = 'standard'
                Save-Document 'second.json' $second
                $edit.replacement = 'value + 2'
                Save-Document 'alt.json' $variant
                $wrong = Invoke-Recorded ($other + @('--allow-build','--allow-run')) 1
                Require-Condition ($wrong.verification.behavior -eq 'failed' -and $wrong.verification.firstDifference -match '/exit_code$') 'wrong native result accepted'
            }
            [IO.File]::AppendAllText("$project/alt.json",' ')
            $expired = Invoke-Recorded ($resume + '8') 2
            Require-Condition ($expired.reason -eq 'stale_evidence') 'changed patch remained current'
        }
        $text = Invoke-Recorded ($command + '--jsonl')
        $events = @($text.TrimEnd().Split([char]10) | ForEach-Object { $_ | ConvertFrom-Json -AsHashtable -Depth 80 })
        Require-Condition ((Assert-Sequence $events) -and !(Assert-Sequence $events[0,1]) -and
            !(Assert-Sequence $events[0,0,2]) -and !(Assert-Sequence $events[1,0,2])) 'event order'
        foreach ($profile in 'standard','full') {
            $verify.profile = $profile
            Save-Document 'verify.json' $verify
            $blocked = Invoke-Recorded $command 1
            Require-Condition ($blocked.result.blockedBy -contains 'run_permission_required' -and $blocked.verification.build -eq 'not_run') 'permission downgrade'
            if ($Native -and $profile -eq 'standard') {
                $observed = Invoke-Recorded ($command + @('--allow-build','--allow-run')) 1
                Require-Condition ($observed.verification.behavior -eq 'passed' -and $observed.verification.build -eq 'passed') 'native oracle'
            }
        }
        $verify.profile = 'quick'
        Save-Document 'verify.json' $verify
        $bad = $preview.result.changeset
        $bad.files[0].edits[0].replacement = 'Unknown'
        Save-Document 'patch.json' $bad
        $mismatch = Invoke-Recorded $report 1
        Require-Condition (!$mismatch.result.current) 'A pass reused for B'
        $invalid = Invoke-Recorded $command 1
        Assert-Protocol $invalid $caps.operations
        Require-Condition (!$invalid.verification.candidate) 'bad candidate'
        $bad.files[1].edits[0].start = 4
        Save-Document 'patch.json' $bad
        $null = Invoke-Recorded $command 2
    }
    $apply = $common + @('--json-version','2','--apply','--plan-id')
    $null = Invoke-Recorded ($apply + 'wrong') 2
    $denied = Invoke-Recorded ($apply + $legacy2.result.plan_id) 1
    Require-Condition (!$denied.result.applied) 'unexpected public write'
    $source = "$project/src/sample/step.lite"
    $before = [IO.File]::ReadAllText($source)
    [IO.File]::AppendAllText($source,' ')
    $null = Invoke-Recorded ($apply + @($legacy2.result.plan_id,'--allow-public')) 2
    $fresh = Invoke-Recorded ($common + @('--json-version','2'))
    # Allow the compiler to read every input, but prevent replacement of
    # the second file so that at least one earlier write must be undone.
    $locked = [IO.File]::Open($source,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::ReadWrite)
    try {
        $rollback = Invoke-Recorded ($apply + @($fresh.result.plan_id,'--allow-public')) 2
    } finally { $locked.Dispose() }
    Require-Condition ($rollback.diagnostics[0].message.Contains('restored') -and
        [IO.File]::ReadAllText($source) -ceq ($before+' ') -and
        [IO.File]::ReadAllText("$project/src/first/main.lite").Contains('sample.Next(')) 'unconfirmed rollback'
    $fresh = Invoke-Recorded ($common + @('--json-version','2'))
    $applied = Invoke-Recorded ($apply + @($fresh.result.plan_id,'--allow-public'))
    Require-Condition ($applied.result.applied -and [IO.File]::ReadAllText($source) -ceq ($before.Replace('int Next(','int Advance(')+' ')) 'write readback'
    foreach ($name in 'first','second') {
        Require-Condition ([IO.File]::ReadAllText("$project/src/$name/main.lite").Contains('sample.Advance(')) 'missing caller'
    }
    $record.status = 'passed'
} catch {
    $record.firstDifference = "$($_.Exception.Message) $($_.ScriptStackTrace)"
    throw
} finally {
    [IO.File]::WriteAllText("$work/record.json",($record | ConvertTo-Json -Depth 80),$utf)
}
"$($history.Count) checks passed in $work"
