# Independent front-end assertions. Build input and SDK selection belong to the caller.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Checker,
    [Parameter(Mandatory)] [string] $Out,
    [string] $SyntaxBin,
    [string] $Native,
    [string] $Toolchain,
    [switch] $Experimental
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $Out) { throw "Output already exists: $Out" }
$run = (New-Item -ItemType Directory -Path $Out).FullName
$cases = (Resolve-Path "$PSScriptRoot/../../../tests/v08/numbers").Path
$Checker = (Resolve-Path -LiteralPath $Checker).Path
$utf8 = [Text.UTF8Encoding]::new($false)
$failures = [Collections.Generic.List[string]]::new()
$tested = 0

function Report-LiteFailure([string] $Detail) {
    $failures.Add($Detail)
    if ($failures.Count -eq 1) { [IO.File]::WriteAllText("$run/first.txt", $Detail, $utf8) }
}

function Test-LiteNumbers([string] $File, [string] $Code, [string] $Reason, [int] $Start, [int] $End) {
    $label = [IO.Path]::GetFileNameWithoutExtension($File)
    $dir = (New-Item -ItemType Directory -Path "$run/$label").FullName
    Copy-Item -LiteralPath $File -Destination "$dir/main.lite"
    & $Checker "$dir/main.lite" > "$dir/events.jsonl" 2> "$dir/errors.txt"
    $exit = $LASTEXITCODE
    & $Checker "$dir/main.lite" --count-only > "$dir/count.jsonl" 2> "$dir/count-errors.txt"
    $countExit = $LASTEXITCODE
    $events = @(Get-Content -Encoding utf8 -LiteralPath "$dir/events.jsonl" | ForEach-Object { $_ | ConvertFrom-Json })
    $summary = $events[-1]
    $actual = @(Get-Content -Encoding utf8 -LiteralPath "$dir/count.jsonl")
    $expected = [int]($Code -ne '')
    if ($exit -ne $expected -or $exit -ne $countExit -or $summary.event -ne 'Summary' -or
        $summary.truncated -or $actual.Count -ne 1 -or $actual[0] -cne (Get-Content "$dir/events.jsonl" -Encoding utf8 -Tail 1) -or
        (Get-Item "$dir/errors.txt").Length -or (Get-Item "$dir/count-errors.txt").Length) {
        Report-LiteFailure "$label exit $exit count-only $countExit expected $expected, see $dir"
    }
    foreach ($kind in $summary.counts.PSObject.Properties) {
        if (@($events | Where-Object event -eq $kind.Name).Count -ne $kind.Value) {
            Report-LiteFailure "$label count mismatch $($kind.Name)"
        }
    }
    $diagnostics = @($events | Where-Object event -eq Diagnostic)
    if ($Code) {
        $hit = @($diagnostics | Where-Object {
            $_.code -ceq $Code -and $_.reason -ceq $Reason -and $_.start -eq $Start -and $_.end -eq $End
        })
        if ($hit.Count -ne 1) { Report-LiteFailure "$label expected $Code $Reason [$Start,$End), see $dir" }
    } elseif ($diagnostics.Count -or $summary.blocked -or $summary.status -ne 'ok') {
        Report-LiteFailure "$label unexpected error or blocked use"
    }
    if ($label -eq 'cycle') {
        $cycle = @($diagnostics | Where-Object code -eq E1811)
        if ($cycle.Count -ne 2 -or $cycle[0].related[0].start -ne $cycle[1].start -or
            $cycle[1].related[0].start -ne $cycle[0].start) { Report-LiteFailure 'incomplete constant cycle' }
    }
    if ($label -eq 'identity') {
        $types = @{ left='int'; right='int'; first='byte'; second='byte'; sum='int'; mask='byte' }
        foreach ($key in $types.Keys) {
            $decl = @($events | Where-Object { $_.event -eq 'Declaration' -and $_.name -ceq $key })
            if ($decl.Count -ne 1 -or $decl[0].type -cne $types[$key]) { Report-LiteFailure "type of $key" }
        }
        $instances = @($events | Where-Object event -eq Instance | ForEach-Object { $_.type_arguments } | Sort-Object)
        if (($instances -join ',') -cne 'byte,int') { Report-LiteFailure "alias identities $instances" }
    }
    $script:tested += 1
}

Get-FileHash -LiteralPath $Checker | ConvertTo-Json > "$run/checker.json"
Copy-Item -LiteralPath $PSCommandPath -Destination "$run/verify.ps1"
$inputs = (New-Item -ItemType Directory -Path "$run/inputs").FullName
$tables = @('reject')
if ($Experimental) { $tables += 'x07' }
foreach ($table in $tables) {
    Copy-Item "$cases/$table.tsv" $inputs
    foreach ($line in Get-Content -Encoding utf8 "$inputs/$table.tsv") {
        if (!$line -or $line.StartsWith('#')) { continue }
        $label, $code, $reason, $marked = $line.Split([char]9)
        $before, $span, $after = $marked.Split([char]96)
        if (!$span) { throw "Invalid row $label" }
        $start = $utf8.GetByteCount($before)
        $end = $start + $utf8.GetByteCount($span)
        $file = "$inputs/$label.lite"
        [IO.File]::WriteAllText($file, ($before + $span + $after + [char]10), $utf8)
        Test-LiteNumbers $file $code $reason $start $end
    }
}

$chain = (0..64 | ForEach-Object { "const int C$_ = C$($_ + 1);" }) -join [char]10
$chain += [char]10 + 'const int C65 = 1; int Main() { return C0; }'
[IO.File]::WriteAllText("$inputs/budget.lite", $chain, $utf8)
$pos = $chain.IndexOf('C64 =')
Test-LiteNumbers "$inputs/budget.lite" E1812 constant_budget $pos ($pos + 3)
$positive = @(Get-ChildItem "$cases/*.lite")
if ($Experimental) { $positive += Get-Item "$cases/x07/precision.lite" }
foreach ($file in $positive) { Test-LiteNumbers $file.FullName '' '' 0 0 }
Copy-Item -Recurse "$cases/modules" $run
foreach ($target in 'consumer','denied') {
    $params = @('--project',"$run/modules/lite.toml",'--target',$target)
    & $Checker @params > "$run/$target.jsonl" 2> "$run/$target.err"
    $exit = $LASTEXITCODE
    & $Checker @params --count-only > "$run/$target-count.jsonl"
    if ($exit -ne [int]($target -eq 'denied') -or $LASTEXITCODE -ne $exit -or
        (Get-Content -Encoding utf8 "$run/$target.jsonl" -Tail 1) -cne (Get-Content -Encoding utf8 "$run/$target-count.jsonl")) {
        Report-LiteFailure "$target module status or count"
    }
    $tested += 1
}
$denied = @(Get-Content -Encoding utf8 "$run/denied.jsonl" | ForEach-Object { $_ | ConvertFrom-Json } |
    Where-Object event -eq Diagnostic)
if ($denied.Count -ne 1 -or $denied[0].code -ne 'E0604' -or $denied[0].reason -ne 'private_declaration' -or
    $denied[0].start -ne 52 -or $denied[0].end -ne 59 -or $denied[0].related[0].start -ne 10) {
    Report-LiteFailure 'private constant access'
}

if ($SyntaxBin) {
    $bin = (Resolve-Path -LiteralPath $SyntaxBin).Path
    foreach ($phase in 'lexer','parser') {
        Get-FileHash -LiteralPath "$bin/$phase.exe" | ConvertTo-Json > "$run/$phase.json"
        $proc = Start-Process -WindowStyle Hidden -PassThru -Wait -FilePath "$bin/$phase.exe" -RedirectStandardInput "$run/identity/main.lite" -RedirectStandardOutput "$run/$phase.jsonl" -RedirectStandardError "$run/$phase.err"
        if ($proc.ExitCode -ne 0 -or (Get-Item "$run/$phase.err").Length) {
            Report-LiteFailure "$phase failed on identity.lite"
        }
    }
    $tokens = @(Get-Content -Encoding utf8 "$run/lexer.jsonl" | ForEach-Object { $_ | ConvertFrom-Json })
    $nodes = @(Get-Content -Encoding utf8 "$run/parser.jsonl" | ForEach-Object { $_ | ConvertFrom-Json })
    # Ranges retain one '..' token. Both pairs of angles remain separate
    # lexer symbols. The parser combines only the expression pair.
    foreach ($expected in 'Digits 390 391','Symbol 391 393','Digits 393 394',
        'Symbol 426 427','Symbol 427 428','Digits 433 447','Symbol 448 449','Symbol 449 450') {
        $kind, $start, $end = $expected.Split(' ')
        if (@($tokens | Where-Object { $_.kind -ceq $kind -and $_.start -eq $start -and $_.end -eq $end }).Count -ne 1) {
            Report-LiteFailure "token $expected"
        }
    }
    foreach ($expected in 'Slice 385 395','Integer 433 447 0xffff_ffffu32','Binary 433 453 >>','Integer 321 334 0b0000_1111u8') {
        $kind, $start, $end, $value = $expected.Split(' ')
        $found = @($nodes | Where-Object { $_.kind -ceq $kind -and $_.start -eq $start -and $_.end -eq $end })
        if ($found.Count -ne 1 -or ($value -and $found[0].text -cne $value -and $found[0].op -cne $value)) {
            Report-LiteFailure "node $expected"
        }
    }
}

if ($Native) {
    $Native = (Resolve-Path -LiteralPath $Native).Path
    Get-FileHash -LiteralPath $Native | ConvertTo-Json > "$run/native.json"
    if ($Toolchain) { $env:LITE_TOOLCHAIN = (Resolve-Path -LiteralPath $Toolchain).Path }
    . "$PSScriptRoot/../../toolchain/common.ps1"
    Enter-LiteMsvc | Out-Null
    $positive += Get-Item "$cases/modules"
    foreach ($opt in 'fast-build','speed','size') {
        $profile = if ($opt -eq 'fast-build') { 'dev' } else { 'release' }
        foreach ($file in $positive) {
            $name = $file.BaseName
            $dir = (New-Item -ItemType Directory -Path "$run/$opt/$name").FullName
            $source = @('main.lite')
            if ($name -eq 'modules') {
                Copy-Item -Recurse "$run/modules/src" $dir
                Copy-Item "$run/modules/lite.toml" $dir
                $source = @('--project','lite.toml','--target','consumer')
            } else { Copy-Item "$run/$name/main.lite" "$dir/main.lite" }
            Push-Location $dir
            try {
                $params = @('build') + $source + @('--profile',$profile,'--optimize',$opt,'--debug','none',
                            '--jobs','1','--no-cache','--linker','lld','--no-gc','--json')
                $params | ConvertTo-Json > args.json
                & $Native @params > build.json 2> build.err
                $exit = $LASTEXITCODE
                $build = Get-Content -Raw build.json | ConvertFrom-Json
                if ($exit -ne 0 -or !$build.ok -or $build.config.optimize -ne $opt -or
                    !$build.config.no_gc -or $build.cache -ne 'disabled' -or !(Test-Path -LiteralPath $build.output)) {
                    Report-LiteFailure "$name $opt build failed $exit"
                    continue
                }
                & $build.output > out.txt 2> err.txt
                $exit = $LASTEXITCODE
                $exit > status.txt
                if ($exit -ne 0 -or (Get-Item out.txt).Length -or (Get-Item err.txt).Length) {
                    Report-LiteFailure "$name $opt unexpected exit or output ($exit)"
                }
            } finally { Pop-Location }
        }
    }
}
$result = [ordered]@{ frontEnd = $tested; syntax = [bool]$SyntaxBin; native = [bool]$Native; experimental = [bool]$Experimental; failures = $failures }
$result | ConvertTo-Json | Tee-Object -FilePath "$run/result.json"
if ($failures.Count) { throw "$($failures.Count) failed, see $run/first.txt" }
