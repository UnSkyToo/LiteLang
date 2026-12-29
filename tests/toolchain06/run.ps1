#requires -Version 7.0
# A03 and the standalone LLVM/linker checks of A08/A22. All test products are private.
[CmdletBinding()]
param(
    [string]$Seed = "$PSScriptRoot/../../target/v06/seed",
    [string]$Kit = "$PSScriptRoot/../../target/toolchain",
    [switch]$RebuildRuntime
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. "$root/tools/toolchain/common.ps1"
$msvc = Enter-LiteMsvc
$Kit = (Get-Item -LiteralPath $Kit).FullName
$Seed = (Get-Item -LiteralPath $Seed).FullName
$tools = "$root/target/v06/llvm/extract"
$work = (New-Item -ItemType Directory -Path "$root/target/v06/llvm/check-$([guid]::NewGuid().ToString('N'))").FullName
Write-Host "Evidence: $work"
$llvm = Get-Content "$Kit/bin/llvm.txt" -Raw | ConvertFrom-StringData
$runtime = Get-Content "$Kit/lib/runtime.txt" -Raw | ConvertFrom-StringData
$results = [Collections.Generic.List[object]]::new()

function Invoke-CheckedTool {
    param([string]$Dir, [string]$Name, [string]$Tool, [string[]]$Arguments,
          [byte[]]$StdinBytes = @(), [switch]$Reject, [switch]$Reference)
    $start = [Diagnostics.ProcessStartInfo]::new($Tool)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.WorkingDirectory = $Dir
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($argument in $Arguments) { $start.ArgumentList.Add($argument) }
    if ($Reference) {
        # The historical seed supplies only our IR inputs. Force the official llc even here.
        $start.Environment['LITE_LLC'] = "$Kit/bin/llc.exe"
        $start.Environment['LITE_PYTHON'] = "$Dir/absent.exe"
    } else {
        $start.Environment.Clear()
        foreach ($key in 'SystemRoot','TEMP','TMP','LIB') {
            $start.Environment[$key] = [Environment]::GetEnvironmentVariable($key)
        }
        $start.Environment['PATH'] = "$env:SystemRoot\System32"
    }
    $stdout = [IO.File]::Create("$Dir/$Name.stdout")
    $stderr = [IO.File]::Create("$Dir/$Name.stderr")
    try {
        $proc = [Diagnostics.Process]::Start($start)
        $out = $proc.StandardOutput.BaseStream.CopyToAsync($stdout)
        $err = $proc.StandardError.BaseStream.CopyToAsync($stderr)
        $proc.StandardInput.BaseStream.Write($StdinBytes, 0, $StdinBytes.Length)
        $proc.StandardInput.Close()
        if (!$proc.WaitForExit(90000)) { $proc.Kill($true); throw "Timeout in $Name" }
        $out.GetAwaiter().GetResult() | Out-Null
        $err.GetAwaiter().GetResult() | Out-Null
        $code = $proc.ExitCode
    } finally {
        $stdout.Dispose()
        $stderr.Dispose()
        if ($proc) { $proc.Dispose() }
    }
    [ordered]@{
        directory = $Dir; step = $Name; reference = [bool]$Reference; executable = $Tool
        argv = $Arguments; exit = $code; stdin = [Convert]::ToBase64String($StdinBytes)
    } | ConvertTo-Json -Compress | Add-Content -LiteralPath "$work/commands.jsonl" -Encoding utf8
    if (($code -ne 0) -ne [bool]$Reject) { throw "$Dir/$Name returned $code. See .stderr and .stdout" }
}

function Assert-Digest($Table, [string]$Path) {
    $name = Split-Path -Leaf $Path
    if ($Table["sha256.$name"] -cne (Get-LiteDigest $Path)) { throw "Digest mismatch: $Path" }
}

if ($llvm.version -ne '20.1.8' -or $runtime.abi -ne 'lite-win64-6' -or
    $llvm.target -ne 'x86_64-pc-windows-msvc' -or $runtime.target -ne $llvm.target) { throw 'Toolchain identity mismatch' }
Copy-Item -LiteralPath "$Kit/bin/llvm.txt","$Kit/lib/runtime.txt" -Destination $work
foreach ($name in 'opt.exe','llc.exe','lld-link.exe') {
    Assert-Digest $llvm "$Kit/bin/$name"
    Invoke-CheckedTool $work $name "$Kit/bin/$name" @('--version')
    if ((Get-Content "$work/$name.stdout" -Raw) -notmatch '\b20\.1\.8\b') { throw "$name version" }
    Invoke-CheckedTool $work "$name-imports" "$msvc/dumpbin.exe" @('/nologo','/dependents',"$Kit/bin/$name")
    $imports = Get-Content "$work/$name-imports.stdout" | Where-Object { $_ -match '^\s+\S+\.dll\s*$' } |
        ForEach-Object { $_.Trim().ToLowerInvariant() } | Sort-Object
    if (($imports -join ',') -cne $llvm["imports.$name"]) { throw "$name import table changed" }
}
foreach ($name in 'LLVM.txt','LLD.txt','THIRD-PARTY.txt') { Assert-Digest $llvm "$Kit/licenses/$name" }
foreach ($name in 'lite_rt.lib','lite_gc.lib','lite_rt_test.lib','lite_gc_test.lib') {
    Assert-Digest $runtime "$Kit/lib/$name"
    Invoke-CheckedTool $work $name "$msvc/lib.exe" @('/nologo','/list',"$Kit/lib/$name")
    $members = @(Get-Content "$work/$name.stdout")
    if (($members -join ',') -ne $runtime["members.$name"] -or
        (($name -like 'lite_gc*') -ne ($members -contains 'gc.obj'))) { throw "Wrong members in $name" }
}
if ($RebuildRuntime) {
    foreach ($subdir in '复建 A','复建 B') {
        & "$root/tools/setup-runtime.ps1" -Destination "$work/$subdir" *> "$work/$subdir.log"
        if ((Get-LiteDigest "$work/$subdir/lib/runtime.txt") -ne (Get-LiteDigest "$work/runtime.txt")) {
            throw "Independent objects or archive differ from installed runtime: $subdir"
        }
    }
}

# Generate four real input modules in a separate directory. No old object or exe is used below.
if ((Get-LiteDigest "$Seed/lite.exe") -ne '0ae44756d7be982cdc010865d2fb6f4370de0a78c06d5ba52cf554feeebf130b') {
    throw 'Expected the v0.5.0 Windows x64 kit in -Seed'
}
$ref = (New-Item -ItemType Directory -Path "$work/reference").FullName
Copy-Item -LiteralPath "$Seed/selfhost/src","$Seed/selfhost/lite.toml","$Seed/examples/cycle.lite" -Destination $ref -Recurse
foreach ($program in 'lexer','cycle') {
    foreach ($mode in 'plain','probe') {
        $cmd = if ($program -eq 'lexer') { @('build','--project','lite.toml','--target','lexer','--no-gc') }
               else { @('build','cycle.lite') }
        if ($mode -eq 'probe') { $cmd += '--test-runtime' }
        Invoke-CheckedTool $ref "$program-$mode" "$Seed/lite.exe" $cmd -Reference
        Copy-Item -LiteralPath "$ref/.lite/$program/program.ll" -Destination "$work/$program-$mode.ll"
    }
}
function Add-LexerLines([string]$Path) {
    $source = Get-Content "$ref/src/cmd/lexer/main.lite"
    if ($source[195] -ne 'int Main() {' -or $source[196].IndexOf('RunLexer()') -ne 18) { throw 'Line fixture is stale' }
    $ir = [IO.File]::ReadAllText($Path)
    $ir = $ir.Replace('define internal i32 @F.Main() {','define internal i32 @F.Main() !dbg !4 {')
    $call = '  %v2 = call i32 @F.RunLexer(ptr %v1)'
    if (!$ir.Contains($call)) { throw 'Expected a call to RunLexer' }
    $ir = $ir.Replace($call, "$call, !dbg !7")
    [IO.File]::WriteAllText($Path, $ir + [IO.File]::ReadAllText("$PSScriptRoot/lexer-lines.ll.txt"))
}

function Test-LexerPdb([string]$Dir, [string]$Base, [string]$Map) {
    Invoke-CheckedTool $Dir "$Base-lines" "$tools/llvm-pdbutil.exe" @('dump','--summary','-l',"$Base.pdb")
    $lines = [IO.File]::ReadAllText("$Dir/$Base-lines.stdout")
    if ($lines -notmatch 'main\.lite[^\r\n]*\r?\n[^\r\n]*\r?\n\s*196\s+([0-9a-f]{8})\s+!\s+197\s+([0-9a-f]{8})') {
        throw "No matching source lines: $Base"
    }
    $delta = [Convert]::ToInt32($Matches[2],16) - [Convert]::ToInt32($Matches[1],16)
    if ($delta -le 0 -or $lines -notmatch 'GUID: \{([a-f0-9-]+)\}') { throw 'Bad PDB line offset or GUID' }
    $guid = [guid]$Matches[1]
    if ($lines -notmatch '\bAge: (\d+)') { throw 'Missing PDB age' }
    $age = [int]$Matches[1]
    $exe = [IO.File]::ReadAllBytes("$Dir/$Base.exe")
    $rsds = [Text.Encoding]::ASCII.GetBytes('RSDS') + $guid.ToByteArray() + [BitConverter]::GetBytes($age)
    if (![Convert]::ToHexString($exe).Contains([Convert]::ToHexString($rsds))) { throw 'PDB GUID/age mismatch' }
    if ($Map -notmatch '\sF\.Main\s+([0-9a-f]{16})') { throw 'Missing F.Main address' }
    $address = "0x$($Matches[1])"
    $call = '0x{0:x}' -f ([Convert]::ToInt64($Matches[1],16) + $delta)
    Invoke-CheckedTool $Dir "$Base-lookup" "$tools/llvm-symbolizer.exe" @("--obj=$Base.exe",$address,$call)
    if ([IO.File]::ReadAllText("$Dir/$Base-lookup.stdout") -notmatch '(?s)main\.lite:196:.*main\.lite:197:') {
        throw "Bad address lookup: $address $call"
    }
    @{ guid = $guid; age = $age; address = $address; call = $call; bytes = (Get-Item "$Dir/$Base.pdb").Length }
}

$common = '/NOLOGO','/MACHINE:X64','/SUBSYSTEM:CONSOLE','/STACK:67108864','/INCREMENTAL:NO','/OPT:REF','/OPT:ICF','/Brepro'
function Test-Program([string]$Program, [string]$Mode, [string]$Pass, [int]$Level, [switch]$Lines) {
    $case = "$Program-$Mode-$Pass-$Level"
    $dir = (New-Item -ItemType Directory -Path "$work/$case").FullName
    Copy-Item "$work/$Program-$Mode.ll" "$dir/program.ll"
    if ($Lines) { Add-LexerLines "$dir/program.ll" }
    $pipeline = if ($Pass -eq 'none') { 'verify,verify' } else { "verify,default<$Pass>,verify" }
    Invoke-CheckedTool $dir opt "$Kit/bin/opt.exe" @('-S',"-passes=$pipeline",'program.ll','-o','verified.ll')
    $verified = [IO.File]::ReadAllText("$dir/verified.ll")
    if (!$verified.Contains('target datalayout = "' + $llvm.layout + '"') -or
        !$verified.Contains('target triple = "' + $llvm.target + '"') -or
        ($Lines -and !$verified.Contains('!dbg'))) { throw 'Wrong LLVM target or stripped debug data' }
    Invoke-CheckedTool $dir llc "$Kit/bin/llc.exe" @('-filetype=obj',"-mtriple=$($llvm.target)",'-mcpu=x86-64',"-O=$Level",'verified.ll','-o','program.obj')
    Invoke-CheckedTool $dir coff "$msvc/dumpbin.exe" @('/nologo','/headers','/symbols','/relocations','program.obj')
    $obj = [IO.File]::ReadAllBytes("$dir/program.obj")
    $info = [IO.File]::ReadAllText("$dir/coff.stdout")
    if ([BitConverter]::ToUInt16($obj,0) -ne 0x8664 -or $info -notmatch 'External\s+\|\s+main\b' -or
        $info -notmatch 'REL32\s+.*lite_' -or ($Lines -and !$info.Contains('.debug$S'))) { throw 'Bad COFF or relocations' }
    $cycle = $Program -eq 'cycle'
    $probe = $Mode -eq 'probe'
    $suffix = if ($probe) { '_test' } else { '' }
    $libs = @("$Kit/lib/lite_rt$suffix.lib")
    if ($cycle) { $libs += "$Kit/lib/lite_gc$suffix.lib" }
    foreach ($name in 'msvc','lld') {
        $tool = if ($name -eq 'msvc') { "$msvc/link.exe" } else { "$Kit/bin/lld-link.exe" }
        $link = $common + "/OUT:$name.exe" + "/MAP:$name.map" + 'program.obj' + $libs + 'kernel32.lib'
        if ($Lines) { $link += '/DEBUG:FULL',"/PDB:$name.pdb","/PDBALTPATH:$name.pdb" }
        if ($name -eq 'msvc') { $link += '/VERBOSE:LIB' } else { $link += '/verbose' }
        Invoke-CheckedTool $dir "link-$name" $tool $link
        $map = [IO.File]::ReadAllText("$dir/$name.map")
        if ($map -notmatch '\smain\s' -or ($map.Contains('lite_gc_') -ne $cycle) -or
            ($map.Contains('lite_report') -ne $probe)) { throw "Unexpected symbols: $case $name" }
        $pdb = if ($Lines) { Test-LexerPdb $dir $name $map }
        Invoke-CheckedTool $dir "$name-imports" "$msvc/dumpbin.exe" @('/nologo','/dependents',"$name.exe")
        $dlls = @(Get-Content "$dir/$name-imports.stdout" | Where-Object { $_ -match '^\s+\S+\.dll\s*$' })
        if ($dlls.Count -ne 1 -or $dlls[0].Trim() -ne 'kernel32.dll') { throw "Unexpected imports: $case $name" }
        $stdin = @()
        if (!$cycle) { $stdin = @(45,62) }
        Invoke-CheckedTool $dir "run-$name" "$dir/$name.exe" @() -StdinBytes $stdin
        $expected = if ($cycle) { '' } else { '{"kind":"Symbol","start":0,"end":2}' + [char]10 + '{"kind":"Eof","start":2,"end":2}' + [char]10 }
        $stderr = [IO.File]::ReadAllText("$dir/run-$name.stderr")
        $pattern = if (!$probe) { '^\z' }
                   elseif ($cycle) { '^lite:gc live=2\r?\nlite:gc live=0\r?\nlite:alloc calls=\d+ live=0\r?\n\z' }
                   else { '^lite:alloc calls=\d+ live=0\r?\n\z' }
        if ([Convert]::ToHexString([IO.File]::ReadAllBytes("$dir/run-$name.stdout")) -cne
            [Convert]::ToHexString([Text.Encoding]::UTF8.GetBytes($expected)) -or $stderr -cnotmatch $pattern) {
            throw "Runtime mismatch: $case $name"
        }
        $results.Add([ordered]@{
            case = $case; linker = $name; coff = $obj.Length; exe = (Get-Item "$dir/$name.exe").Length
            pdb = $pdb; stderr = $stderr; sha256 = Get-LiteDigest "$dir/$name.exe"
        })
    }
}

Test-Program lexer plain none 2
Test-Program lexer plain none 0 -Lines
Test-Program lexer plain O2 2
Test-Program lexer plain Oz 2
Test-Program lexer probe O2 2
Test-Program cycle plain none 2
Test-Program cycle probe none 2

# Distinguish a parser failure, an LLVM verifier rejection and a code generator failure.
$bad = (New-Item -ItemType Directory -Path "$work/rejections").FullName
Copy-Item "$PSScriptRoot/bad-dominance.ll.txt" "$bad/bad-dominance.ll"
[IO.File]::WriteAllText("$bad/truncated.ll",'define i32 @main() {')
foreach ($name in 'bad-dominance','truncated') {
    Invoke-CheckedTool $bad $name "$Kit/bin/opt.exe" @('-S','-passes=verify,default<O2>,verify',"$name.ll",'-o',"$name.out") -Reject
    if (Test-Path "$bad/$name.out") { throw 'Invalid IR produced output' }
}
if ([IO.File]::ReadAllText("$bad/bad-dominance.stderr") -notmatch 'does not dominate') { throw 'Expected a dominance violation' }
Invoke-CheckedTool $bad target "$Kit/bin/llc.exe" @('-filetype=obj','-mtriple=invalid','../lexer-plain.ll','-o','failed.obj') -Reject
if (Test-Path "$bad/failed.obj") { throw 'Unexpected failed.obj' }
Invoke-CheckedTool $bad x86 "$Kit/bin/llc.exe" @('-filetype=obj','-mtriple=i686-pc-windows-msvc','../lexer-plain.ll','-o','x86.obj')
if ([BitConverter]::ToUInt16([IO.File]::ReadAllBytes("$bad/x86.obj"),0) -ne 0x14c) { throw 'Expected an x86 object' }
$badLink = $common + "$Kit/lib/lite_rt.lib" + 'kernel32.lib'
Invoke-CheckedTool $bad arch "$msvc/link.exe" ($badLink + 'x86.obj' + '/OUT:arch.exe') -Reject
Invoke-CheckedTool $bad missing "$msvc/link.exe" ($badLink + '../cycle-plain-none-2/program.obj' + '/OUT:missing.exe') -Reject
foreach ($name in 'arch','missing') {
    $errorText = [IO.File]::ReadAllText("$bad/$name.stdout") + [IO.File]::ReadAllText("$bad/$name.stderr")
    $expectedError = if ($name -eq 'arch') { 'LNK1112' } else { 'lite_gc_alloc' }
    if ((Test-Path "$bad/$name.exe") -or $errorText -notmatch $expectedError) { throw "Wrong rejection: $name" }
}

$inputs = @("$Seed/lite.exe","$msvc/link.exe","$msvc/dumpbin.exe","$tools/llvm-pdbutil.exe","$tools/llvm-symbolizer.exe")
foreach ($lib in 'libcmt.lib','libvcruntime.lib','libucrt.lib','oldnames.lib','kernel32.lib') {
    $match = $env:LIB.Split(';') | Where-Object { $_ -and (Test-Path -LiteralPath "$_/$lib" -PathType Leaf) } | Select-Object -First 1
    if (!$match) { throw "Missing SDK/CRT dependency: $lib" }
    $inputs += "$match/$lib"
}
$inputs += (Get-ChildItem "$work/*.ll","$Kit/lib/*.lib","$Kit/bin/*.exe","$Kit/licenses/*.txt" -File).FullName
$inputs += (Get-ChildItem "$msvc/*.dll" -File | Where-Object Name -Match '^(ms(pdb|vcp|obj)|vcruntime|tbbmalloc)').FullName
$summary = [ordered]@{
    inputs = @(foreach ($path in $inputs) {
        [ordered]@{ path = $path; bytes = (Get-Item -LiteralPath $path).Length; sha256 = Get-LiteDigest $path }
    })
    rebuilt = [bool]$RebuildRuntime
    results = $results
    rejections = 'bad-dominance','truncated','target','arch','missing'
    records = @(foreach ($file in Get-ChildItem -LiteralPath $work -Recurse -File) {
        [ordered]@{ path = [IO.Path]::GetRelativePath($work,$file.FullName); bytes = $file.Length; sha256 = Get-LiteDigest $file.FullName }
    })
}
Write-LiteManifest "$work/summary.json" ($summary | ConvertTo-Json -Depth 6)
Write-Host "$($results.Count) runs, $($summary.rejections.Count) expected failures. See $work/summary.json"
