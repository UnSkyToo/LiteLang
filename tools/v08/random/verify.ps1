#requires -Version 7.0
# Independent development audit. The normal mode always exercises embedded std.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Kit, [string]$Toolchain = "$Kit/toolchain",
      [switch]$SourceProbe, [switch]$Experiment)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Get-Item -LiteralPath "$PSScriptRoot/../../..").FullName
$native = (Get-Item -LiteralPath "$Kit/native.exe").FullName
$tools = (Get-Item -LiteralPath $Toolchain).FullName
$process = "$root/tools/v07/g/process.ps1"
. $process
. "$root/tools/toolchain/common.ps1"
[void](Enter-LiteMsvc)
$cases = "$root/tests/v08/random"
$mode = if ($SourceProbe) { 'source' } else { 'embedded' }
$work = (New-Item -ItemType Directory -Path "$root/target/v08/R/$mode/$([guid]::NewGuid().ToString('N'))").FullName
Write-Host $work
$summary = [ordered]@{
    status='incomplete'; mode=$mode; experimental=$Experiment.IsPresent
    native=(Get-Lite07Hash $native); script=(Get-Lite07Hash $PSCommandPath)
    vectors=(Get-Lite07Hash "$cases/vectors.txt"); builds=@(); streams=@()
}
$expected = [IO.File]::ReadAllLines("$cases/vectors.txt")
Copy-Item -LiteralPath "$cases/vectors.txt" -Destination $work

function New-RandomProgram([string]$Name, [string]$Opt) {
    $dir = (New-Item -ItemType Directory -Path "$work/$Name-$Opt").FullName
    $client = "$cases/$Name.lite"
    $argsBuild = @('build','main.lite')
    $inputPath = "$dir/main.lite"
    if ($SourceProbe) {
        # For a C1 predating the wide binary embed only. Exercise both checked-in
        # source modules as project inputs, excluding the privileged seed bridge.
        foreach ($module in 'random','binary','app') {
            [void](New-Item -ItemType Directory -Path "$dir/src/$module")
        }
        Copy-Item -LiteralPath "$root/std/binary.lite" -Destination "$dir/src/binary/binary.lite"
        $source = [IO.File]::ReadAllText("$root/std/random.lite").Replace('import std.binary;', 'import binary;')
        $start = $source.IndexOf('u64 RawSeed()')
        $source = $source.Remove($start, $source.IndexOf('pub enum RandomError') - $start)
        [IO.File]::WriteAllText("$dir/src/random/random.lite", $source)
        $inputPath = "$dir/src/app/main.lite"
        [IO.File]::WriteAllText($inputPath, [IO.File]::ReadAllText($client).Replace('import std.random;', 'import random;'))
        [IO.File]::WriteAllLines("$dir/lite.toml", @('[project]','name = "probe"','source = "src"','[targets]','app = "app"'))
        $argsBuild = @('build','--project','lite.toml','--target','app')
    } else {
        Copy-Item -LiteralPath $client -Destination $inputPath
    }
    $profile = if ($Opt -eq 'fast-build') { 'dev' } else { 'release' }
    $argsBuild += @('--profile',$profile,'--optimize',$Opt,'--linker','lld','--no-gc',
                    '--no-cache','--jobs','1','--json','--json-version','2')
    $negative = $Name -in 'moved','readonly'
    $json = Invoke-Lite07Process -Exe $native -Argv $argsBuild -Cwd $dir -Log "$dir/build" `
        -Vars @{LIB=$env:LIB; LITE_TOOLCHAIN=$tools} -Expected ([int]$negative) -Timeout 60
    $r = $json | ConvertFrom-Json -AsHashtable -Depth 80
    if ($r.backend -cne 'selfhost' -or !$r.config.no_gc -or $r.config.gc -or
        $r.config.optimize -cne $Opt -or $r.config.profile -cne $profile -or $r.cache -cne 'disabled') {
        throw "Wrong config $Name-$Opt"
    }
    $summary.builds += [ordered]@{name=$Name; optimize=$Opt; input=(Get-Lite07Hash $inputPath); snapshot=$r.snapshot}
    if ($negative) {
        $code,$reason = if ($Name -eq 'moved') { 'E0205','use_after_move' } else { 'E0202','readonly_path' }
        $start = [IO.File]::ReadAllText($inputPath).IndexOf('rng.NextBool()')
        $diagnostic = $r.diagnostics[0]
        if ($r.ok -or $r.status -cne 'source_error' -or $r.publication -cne 'not_published' -or
            $r.diagnostics.Count -ne 1 -or $diagnostic.code -cne $code -or $diagnostic.message -cne $reason -or
            $diagnostic.primary.start -ne $start -or $diagnostic.primary.end -ne ($start + 3)) {
            throw "Wrong rejection $Name"
        }
        return
    }
    if (!$r.ok -or $r.stage -cne 'complete' -or $r.publication -cne 'published' -or
        $r.diagnostics.Count -or $r.output -cne $r.artifacts.exe -or
        ![IO.Path]::GetFullPath($r.output).StartsWith("$dir\.lite\", [StringComparison]::OrdinalIgnoreCase) -or
        (Get-Lite07Hash $r.output) -cne $r.sha256.exe) { throw "Invalid executable $Name-$Opt" }
    if ($Name -eq 'streams') { return $r.output }
    $stdout = Invoke-Lite07Process -Exe $r.output -Cwd $dir -Log "$dir/run" -Timeout 30
    if ($stdout.Length -or (Get-Item -LiteralPath "$dir/run/stderr").Length) { throw "Unexpected output $Name-$Opt" }
}

function Test-RandomOrder([string]$Program, [string]$Label, [int[]]$Keys, [switch]$Pair) {
    $runs = @()
    if ($Pair) {
        $runs += ,@($Keys | Where-Object { $_ % 2 })
        $runs += ,@($Keys | Where-Object { !($_ % 2) })
    } else { $runs += ,$Keys }
    $jobs = @()
    try {
        for ($index = 0; $index -lt $runs.Count; $index++) {
            $log = "$work/$Label-$index"
            $argv = [string[]]$runs[$index]
            $summary.streams += [ordered]@{label=$Label; worker=$index; keys=$argv}
            if ($Pair) {
                $jobs += Start-ThreadJob -ArgumentList $process,$Program,$argv,$work,$log -ScriptBlock {
                    param($helper,$exe,$keys,$cwd,$path)
                    $ErrorActionPreference = 'Stop'
                    . $helper
                    [void](Invoke-Lite07Process -Exe $exe -Argv $keys -Cwd $cwd -Log $path -Timeout 30)
                }
            } else {
                [void](Invoke-Lite07Process -Exe $Program -Argv $argv -Cwd $work -Log $log -Timeout 30)
            }
        }
        if ($jobs.Count) { $jobs | Receive-Job -Wait -ErrorAction Stop }
        for ($index = 0; $index -lt $runs.Count; $index++) {
            $log = "$work/$Label-$index"
            $want = ($runs[$index] | ForEach-Object { $expected[$_-1] + "`n" }) -join ''
            $raw = [IO.File]::ReadAllBytes("$log/stdout")
            if ([Convert]::ToBase64String($raw) -cne [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($want)) -or
                (Get-Item -LiteralPath "$log/stderr").Length) { throw "Raw stream mismatch $log" }
        }
    } finally {
        if ($jobs.Count) { $jobs | Wait-Job | Remove-Job }
    }
}

try {
    if ($expected.Count -ne 9) { throw 'Incomplete vectors' }
    foreach ($opt in 'fast-build','speed','size') {
        New-RandomProgram core $opt
        New-RandomProgram sample $opt
        $exe = New-RandomProgram streams $opt
        Test-RandomOrder $exe "$opt-forward" (1..9)
        Test-RandomOrder $exe "$opt-reverse" (9..1)
        Test-RandomOrder $exe "$opt-pair" (9..1) -Pair
        foreach ($key in 1..9) { Test-RandomOrder $exe "$opt-single-$key" @($key) }
    }
    foreach ($bad in 'moved','readonly') { New-RandomProgram $bad 'fast-build' }
    if (!$SourceProbe) { New-RandomProgram system 'fast-build' }
    if ($Experiment) { New-RandomProgram experimental 'fast-build' }
    $summary.status = 'passed'
} catch {
    $summary.first_difference = $_.Exception.Message
    $summary.location = $_.ScriptStackTrace
    throw
} finally {
    Write-Lite07Json "$work/record.json" $summary
}
"$mode $($summary.status), $($summary.builds.Count) builds, $($summary.streams.Count) stream runs"
